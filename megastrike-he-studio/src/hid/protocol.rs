//! Cross-platform USB HID protocol for Keychron G6 HE 8K (Linux, Windows, macOS).
//!
//! Uses `hidapi` for portable enumeration and report I/O across:
//! - Vendor interface (`0xB3` OUT / `0xB4` IN, `0xB5`/`0xB6`): live DPI/polling/battery
//!   (`cmd 0x06`), Hall Effect telemetry (`cmd 0x65`), and custom firmware tuner & RRAM dump
//!   (`cmd 0x6B`).
//! - OTA interface (`0xB2` OUT / `0xB1` IN): firmware flashing (`0x60..0x66`, `0xFF`).

use hidapi::{HidApi, HidDevice};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::time::{Duration, Instant};

pub const VID_KEYCHRON: u16 = 0x3434;
pub const PID_G6HE_APP: u16 = 0xD09D;
pub const PID_G6HE_BOOTLOADER: u16 = 0xD002;
pub const CUSTOM_FW_MAGIC: u32 = 0x4736_4845; // "G6HE"

pub const OTA_REPORT_OUT: u8 = 0xB2;
pub const OTA_REPORT_IN: u8 = 0xB1;
pub const OTA_DATA_SIZE: usize = 32;
pub const OTA_MAX_CHUNK: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMode {
    Disconnected,
    AppWired,
    AppWireless,
    RecoveryBootloader,
}

impl DeviceMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::AppWired => "Connected (USB Wired)",
            Self::AppWireless => "Connected (2.4 GHz Dongle)",
            Self::RecoveryBootloader => "Recovery Bootloader (3434:d002)",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MouseLiveInfo {
    pub mode: Option<DeviceMode>,
    pub fw_version: String,
    pub active_dpi: u16,
    pub active_dpi_stage: u8,
    pub dpi_stages: [u16; 4],
    pub polling_hz: u16,
    pub battery_pct: u8,
    pub charging: bool,
    pub debounce_ms: u8,
    pub lmb_actuation_mm: f32,
    pub rmb_actuation_mm: f32,
    pub lmb_rt_enabled: bool,
    pub rmb_rt_enabled: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HallSample {
    pub l_raw_mv: u16,
    pub l_flt_mv: u16,
    pub l_travel_01: u16,
    pub l_ci_state: u8,
    pub r_raw_mv: u16,
    pub r_flt_mv: u16,
    pub r_travel_01: u16,
    pub r_ci_state: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClickIntentConfig {
    pub enabled: u8,
    pub use_raw_mv: u8,
    /// Custom firmware actuation point in 0.01 mm (`0` = Keychron Launcher setting; e.g. `2` = 0.02 mm SUPERSNIPE).
    #[serde(alias = "depth_override_01")]
    pub act_override_01: u8,
    pub rt_gate_repress: u8,
    pub window_us: u16,
    pub grace_us: u16,
    pub vel_thresh_mv_s: i32,
    pub shock_vel_mv_s: i32,
    pub shock_plunge_mv: u16,
    pub shock_sustain_us: u16,
    pub shock_rebound_mv: u16,
    pub shock_pre_max_mv: u16,
}

impl Default for ClickIntentConfig {
    /// Real-data calibrated 2-Regime defaults:
    /// 100% normal & silent hair-trigger clicks at 0.00 ms added latency,
    /// 100% mouse-slam & grip-shift accidental triggers blocked.
    fn default() -> Self {
        Self::preset_recommended()
    }
}

impl ClickIntentConfig {
    /// SUPERSNIPE Recommended actuation: 20% of Keychron Setting 1 (0.10 mm) = 0.02 mm.
    pub const SUPERSNIPE_ACT_01: u8 = 2;
    /// SUPERSNIPE Recommended minimum click speed (mV/s).
    pub const SUPERSNIPE_VEL_THRESH_MV_S: i32 = 1500;
    /// SUPERSNIPE Recommended speed window: 19.0 ms (~28.5 mV raw impulse gate at 1500 mV/s to block tremor/noise).
    pub const SUPERSNIPE_WINDOW_US: u16 = 19000;

    pub fn preset_recommended() -> Self {
        Self {
            enabled: 1,
            use_raw_mv: 1,
            act_override_01: 0,
            rt_gate_repress: 1,   // bit 0 = optical_fallback ON
            window_us: 8000,      // 8 ms speed window
            grace_us: 0,
            vel_thresh_mv_s: 2000, // zero ghost clicks, zero false blocks thanks to Optical Fallback
            shock_vel_mv_s: 0,
            shock_plunge_mv: 0,
            shock_sustain_us: 0,
            shock_rebound_mv: 0,
            shock_pre_max_mv: 0,
        }
    }

    pub fn preset_recommended_supersnipe() -> Self {
        Self {
            act_override_01: Self::SUPERSNIPE_ACT_01,
            vel_thresh_mv_s: Self::SUPERSNIPE_VEL_THRESH_MV_S,
            window_us: Self::SUPERSNIPE_WINDOW_US,
            ..Self::preset_recommended()
        }
    }

    /// True when SUPERSNIPE (sub-0.10 mm ultra-sensitive actuation override) is enabled.
    pub fn is_supersnipe(self) -> bool {
        self.act_override_01 > 0 && self.act_override_01 < 10
    }

    /// Active effective actuation depth in mm (reflecting SUPERSNIPE / custom override when Hall Strike is ON).
    pub fn effective_actuation_mm(self, stock_mm: f32) -> f32 {
        if self.enabled != 0 && self.act_override_01 > 0 {
            self.act_override_01 as f32 / 100.0
        } else {
            stock_mm.max(0.10)
        }
    }

    pub fn preset_speed_only_hair_trigger() -> Self {
        Self {
            enabled: 1,
            use_raw_mv: 1,
            act_override_01: 0,
            rt_gate_repress: 1,
            window_us: 8000,
            grace_us: 0,
            vel_thresh_mv_s: 1000,
            shock_vel_mv_s: 0, // disabled -> pure speed-only gate
            shock_plunge_mv: 115,
            shock_sustain_us: 6500,
            shock_rebound_mv: 48,
            shock_pre_max_mv: 22,
        }
    }

    pub fn preset_speed_only_strict() -> Self {
        Self {
            enabled: 1,
            use_raw_mv: 1,
            act_override_01: 0,
            rt_gate_repress: 1,
            window_us: 8000,
            grace_us: 0,
            vel_thresh_mv_s: 2400,
            shock_vel_mv_s: 20000,
            shock_plunge_mv: 115,
            shock_sustain_us: 6500,
            shock_rebound_mv: 48,
            shock_pre_max_mv: 22,
        }
    }

    pub fn preset_fps_aggressive() -> Self {
        Self {
            enabled: 1,
            use_raw_mv: 1,
            act_override_01: 0,
            rt_gate_repress: 1,
            window_us: 6000,
            grace_us: 0,
            vel_thresh_mv_s: 1100,
            shock_vel_mv_s: 18000,
            shock_plunge_mv: 120,
            shock_sustain_us: 7000,
            shock_rebound_mv: 52,
            shock_pre_max_mv: 25,
        }
    }

    pub fn to_bytes(self) -> [u8; 24] {
        let mut b = [0u8; 24];
        b[0] = self.enabled;
        b[1] = self.use_raw_mv;
        b[2] = self.act_override_01;
        b[3] = self.rt_gate_repress;
        b[4..6].copy_from_slice(&self.window_us.to_le_bytes());
        b[6..8].copy_from_slice(&self.grace_us.to_le_bytes());
        b[8..12].copy_from_slice(&self.vel_thresh_mv_s.to_le_bytes());
        b[12..16].copy_from_slice(&self.shock_vel_mv_s.to_le_bytes());
        b[16..18].copy_from_slice(&self.shock_plunge_mv.to_le_bytes());
        b[18..20].copy_from_slice(&self.shock_sustain_us.to_le_bytes());
        b[20..22].copy_from_slice(&self.shock_rebound_mv.to_le_bytes());
        b[22..24].copy_from_slice(&self.shock_pre_max_mv.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 24 {
            return None;
        }
        Some(Self {
            enabled: b[0],
            use_raw_mv: b[1],
            act_override_01: b[2],
            rt_gate_repress: b[3],
            window_us: u16::from_le_bytes([b[4], b[5]]),
            grace_us: u16::from_le_bytes([b[6], b[7]]),
            vel_thresh_mv_s: i32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            shock_vel_mv_s: i32::from_le_bytes([b[12], b[13], b[14], b[15]]),
            shock_plunge_mv: u16::from_le_bytes([b[16], b[17]]),
            shock_sustain_us: u16::from_le_bytes([b[18], b[19]]),
            shock_rebound_mv: u16::from_le_bytes([b[20], b[21]]),
            shock_pre_max_mv: u16::from_le_bytes([b[22], b[23]]),
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ClickIntentStatus {
    pub config: ClickIntentConfig,
    pub pass_cnt: [u32; 2],
    pub block_cnt: [u32; 2],
    pub last_vel_mv_s: [i32; 2],
    /// Exact GRTC microsecond lead by which Hall Trigger beat the optical switch
    /// (`0` = silent tap / optical not yet hit, `1..65000` = us faster than optical, `0xFFFF` = Optical Fallback).
    pub last_lead_us: [u16; 2],
    pub layout_ver: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PureVectorConfig {
    pub enabled: u8,
    pub ema_shift: u8,
    pub idle_reset_us: u16,
    pub rot_cos_q14: i16,
    pub rot_sin_q14: i16,
    pub gain_q15: [u16; 16],
}

impl Default for PureVectorConfig {
    fn default() -> Self {
        Self {
            enabled: 0,
            ema_shift: 4,
            idle_reset_us: 15000,
            rot_cos_q14: 16384,
            rot_sin_q14: 0,
            gain_q15: [32768; 16],
        }
    }
}

impl PureVectorConfig {
    pub fn set_rotation_deg(&mut self, deg: f64) {
        let r = deg.to_radians();
        self.rot_cos_q14 = (r.cos() * 16384.0).round() as i16;
        self.rot_sin_q14 = (r.sin() * 16384.0).round() as i16;
    }

    pub fn rotation_deg(&self) -> f64 {
        if self.rot_cos_q14 == 0 && self.rot_sin_q14 == 0 {
            0.0
        } else {
            (self.rot_sin_q14 as f64).atan2(self.rot_cos_q14 as f64).to_degrees()
        }
    }

    pub fn to_bytes(self) -> [u8; 40] {
        let mut b = [0u8; 40];
        b[0] = self.enabled;
        b[1] = self.ema_shift;
        b[2..4].copy_from_slice(&self.idle_reset_us.to_le_bytes());
        b[4..6].copy_from_slice(&self.rot_cos_q14.to_le_bytes());
        b[6..8].copy_from_slice(&self.rot_sin_q14.to_le_bytes());
        for (i, g) in self.gain_q15.iter().enumerate() {
            b[8 + i * 2..10 + i * 2].copy_from_slice(&g.to_le_bytes());
        }
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 40 {
            return None;
        }
        let mut gain_q15 = [32768u16; 16];
        for i in 0..16 {
            gain_q15[i] = u16::from_le_bytes([b[8 + i * 2], b[9 + i * 2]]);
        }
        Some(Self {
            enabled: b[0],
            ema_shift: b[1],
            idle_reset_us: u16::from_le_bytes([b[2], b[3]]),
            rot_cos_q14: i16::from_le_bytes([b[4], b[5]]),
            rot_sin_q14: i16::from_le_bytes([b[6], b[7]]),
            gain_q15,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PureVectorStatus {
    pub config: PureVectorConfig,
    pub calls: u32,
}

#[derive(Debug, Clone)]
pub struct DiscoveredInterfaces {
    pub mode: DeviceMode,
    pub vendor_path: Option<CString>,
    pub ota_path: Option<CString>,
}

/// Cross-platform discovery of Keychron G6 HE 8K vendor (0xB3/0xB4) and OTA (0xB1/0xB2) HID nodes.
pub fn discover_g6he() -> Result<DiscoveredInterfaces, String> {
    let api = HidApi::new().map_err(|e| format!("hidapi init failed: {e}"))?;
    let mut mode = DeviceMode::Disconnected;
    let mut vendor_path: Option<CString> = None;
    let mut ota_path: Option<CString> = None;

    // Pass 1: Wired G6 HE 8K (3434:d09d) or Recovery Bootloader (3434:d002)
    for info in api.device_list() {
        if info.vendor_id() != VID_KEYCHRON {
            continue;
        }
        let pid = info.product_id();
        let is_app = pid == PID_G6HE_APP;
        let is_bl = pid == PID_G6HE_BOOTLOADER;
        if !is_app && !is_bl {
            continue;
        }

        let up = info.usage_page();
        let ifnum = info.interface_number();
        // On G6 HE 8K:
        //   if02 = Vendor HID (0xB3/0xB4/0xB5/0xB6), Usage Page 0xFF00.. or 0xFF60 / 0x008C
        //   if03 = OTA HID (0xB1/0xB2), Usage Page 0x008C (or if00 in bootloader mode 3434:d002)
        if is_bl {
            if up == 0x008C || ifnum == 0 || ota_path.is_none() {
                ota_path = Some(info.path().to_owned());
                mode = DeviceMode::RecoveryBootloader;
            }
            continue;
        }

        // App wired mode
        mode = DeviceMode::AppWired;
        if ifnum == 3 || (up == 0x008C && ota_path.is_none() && ifnum != 2) {
            ota_path = Some(info.path().to_owned());
        } else if ifnum == 2 || (up >= 0xFF00 && vendor_path.is_none()) {
            vendor_path = Some(info.path().to_owned());
        }
    }

    // Pass 2: If wired mouse not found, check any Keychron 2.4G Turbolink dongle exposing vendor HID (if02 / usage_page >= 0xFF00)
    if mode == DeviceMode::Disconnected {
        for info in api.device_list() {
            if info.vendor_id() != VID_KEYCHRON {
                continue;
            }
            let prod = info.product_string().unwrap_or("").to_uppercase();
            if prod.contains("LINK") || prod.contains("G6") || prod.contains("MOUSE") {
                if info.interface_number() == 2 || info.usage_page() >= 0xFF00 {
                    vendor_path = Some(info.path().to_owned());
                    mode = DeviceMode::AppWireless;
                    break;
                }
            }
        }
    }

    Ok(DiscoveredInterfaces {
        mode,
        vendor_path,
        ota_path,
    })
}

pub struct G6HeDevice {
    pub mode: DeviceMode,
    vendor: Option<HidDevice>,
    ota: Option<HidDevice>,
}

impl G6HeDevice {
    pub fn open() -> Result<Self, String> {
        let disc = discover_g6he()?;
        if disc.mode == DeviceMode::Disconnected {
            return Err("Keychron G6 HE 8K not found. Plug in via USB cable (or 2.4 GHz dongle).".into());
        }
        let api = HidApi::new().map_err(|e| format!("hidapi init failed: {e}"))?;
        let vendor = match disc.vendor_path {
            Some(p) => Some(api.open_path(&p).map_err(|e| format!("open vendor HID: {e}"))?),
            None => None,
        };
        let ota = match disc.ota_path {
            Some(p) => Some(api.open_path(&p).map_err(|e| format!("open OTA HID: {e}"))?),
            None => None,
        };
        Ok(Self {
            mode: disc.mode,
            vendor,
            ota,
        })
    }

    pub fn has_vendor(&self) -> bool {
        self.vendor.is_some()
    }

    pub fn has_ota(&self) -> bool {
        self.ota.is_some()
    }

    fn drain(dev: &HidDevice) {
        let mut buf = [0u8; 65];
        while let Ok(n) = dev.read_timeout(&mut buf, 0) {
            if n == 0 {
                break;
            }
        }
    }

    /// Low-level vendor 0xB3 -> 0xB4/0xB6 exchange.
    pub fn vendor_xfer(&self, cmd: u8, payload: &[u8], timeout_ms: i32) -> Result<Vec<u8>, String> {
        let dev = self.vendor.as_ref().ok_or("Vendor HID interface not open (are you in bootloader mode?)")?;
        Self::drain(dev);
        let mut req = [0u8; 64];
        req[0] = 0xB3;
        req[1] = cmd;
        let n = payload.len().min(62);
        req[2..2 + n].copy_from_slice(&payload[..n]);
        dev.write(&req).map_err(|e| format!("vendor write 0x{cmd:02x}: {e}"))?;

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(20) as u64);
        let mut buf = [0u8; 128];
        let expect_sub = if cmd == 0x6B && !payload.is_empty() {
            Some(payload[0])
        } else {
            None
        };
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now()).as_millis() as i32;
            match dev.read_timeout(&mut buf, rem.clamp(1, 50)) {
                Ok(len) if len >= 3 && (buf[0] == 0xB4 || buf[0] == 0xB6) && buf[1] == cmd => {
                    if let Some(sub) = expect_sub {
                        if buf[2] != sub {
                            continue;
                        }
                    }
                    return Ok(buf[..len].to_vec());
                }
                Ok(_) => continue,
                Err(e) => return Err(format!("vendor read 0x{cmd:02x}: {e}")),
            }
        }
        Err(format!("Timeout waiting for vendor cmd 0x{cmd:02x}"))
    }

    /// Read live mouse DPI, polling rate, battery, debounce, firmware version, and Hall actuation!
    pub fn read_live_info(&self) -> Result<MouseLiveInfo, String> {
        let mut info = MouseLiveInfo {
            mode: Some(self.mode),
            ..Default::default()
        };

        if let Ok(r04) = self.vendor_xfer(0x04, &[], 200) {
            if r04.len() >= 12 {
                let slen = (r04[2] as usize).min(r04.len().saturating_sub(3));
                info.fw_version = String::from_utf8_lossy(&r04[3..3 + slen])
                    .trim_matches('\0')
                    .to_string();
            }
        }

        // Over 2.4 GHz wireless, cmd 0x04 returns the TurboLink dongle's version (e.g. "1.2.9+0")
        // instead of the mouse's own firmware! Read the mouse's actual app version string directly
        // from mouse RAM (0x200553b6) via custom cmd 0x6B sub=0x05 when available.
        if self.mode == DeviceMode::AppWireless || !info.fw_version.starts_with("1.0.") {
            if let Ok(raw) = self.read_mem_fast(0x2005_53B6, 10) {
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                if let Ok(s) = std::str::from_utf8(&raw[..end]) {
                    if s.starts_with("1.0.") {
                        info.fw_version = s.to_string();
                    }
                }
            }
        }

        // cmd 0x06: decoded from 0x2001f88e..0x2001f936
        if let Ok(r06) = self.vendor_xfer(0x06, &[], 200) {
            if r06.len() >= 22 {
                let poll_idx = (r06[3] >> 4) & 0x0F;
                info.polling_hz = match poll_idx {
                    0 => 125,
                    1 => 250,
                    2 => 500,
                    3 => 1000,
                    4 => 4000,
                    5 => 8000,
                    _ => 1000,
                };
                info.active_dpi_stage = r06[3] & 0x0F;
                for i in 0..4 {
                    info.dpi_stages[i] = u16::from_le_bytes([r06[6 + i * 2], r06[7 + i * 2]]);
                }
                let idx = (info.active_dpi_stage as usize).min(3);
                info.active_dpi = if info.dpi_stages[idx] >= 50 {
                    info.dpi_stages[idx]
                } else {
                    info.dpi_stages[0]
                };
                info.debounce_ms = r06[18];
                info.battery_pct = r06[20] & 0x7F;
                info.charging = (r06[20] & 0x80) != 0;
            }
        }

        if let Ok(r65) = self.vendor_xfer(0x65, &[], 150) {
            if r65.len() >= 47 {
                let e0 = &r65[3..25];
                let e1 = &r65[25..47];
                info.lmb_actuation_mm = u16::from_le_bytes([e0[5], e0[6]]) as f32 / 100.0;
                info.rmb_actuation_mm = u16::from_le_bytes([e1[5], e1[6]]) as f32 / 100.0;
                info.lmb_rt_enabled = ((e0[12] >> 4) & 1) != 0;
                info.rmb_rt_enabled = ((e1[12] >> 4) & 1) != 0;
            }
        }

        Ok(info)
    }

    /// Fast single-sample Hall Effect telemetry poll (`cmd 0x65`, ~2–4 kHz capable).
    pub fn poll_hall(&self) -> Result<HallSample, String> {
        let r = self.vendor_xfer(0x65, &[], 30)?;
        if r.len() < 47 {
            return Err("Short 0x65 Hall report".into());
        }
        let e0 = &r[3..25];
        let e1 = &r[25..47];
        Ok(HallSample {
            l_ci_state: e0[9],
            l_travel_01: u16::from_le_bytes([e0[10], e0[11]]),
            l_raw_mv: u16::from_le_bytes([e0[18], e0[19]]),
            l_flt_mv: u16::from_le_bytes([e0[20], e0[21]]),
            r_ci_state: e1[9],
            r_travel_01: u16::from_le_bytes([e1[10], e1[11]]),
            r_raw_mv: u16::from_le_bytes([e1[18], e1[19]]),
            r_flt_mv: u16::from_le_bytes([e1[20], e1[21]]),
        })
    }

    // -----------------------------------------------------------------------
    // Custom Firmware Live Tuner (cmd 0x6B)
    // -----------------------------------------------------------------------

    pub fn get_ci_status(&self) -> Result<ClickIntentStatus, String> {
        let r = self.vendor_xfer(0x6B, &[0x00], 150)?;
        if r.len() < 56 {
            return Err("Short cmd 0x6B status reply".into());
        }
        let magic = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
        if magic != CUSTOM_FW_MAGIC {
            return Err("Custom firmware not installed (bad magic)".into());
        }
        let cfg = ClickIntentConfig::from_bytes(&r[8..32]).ok_or("Invalid CI config")?;
        Ok(ClickIntentStatus {
            config: cfg,
            pass_cnt: [
                u32::from_le_bytes([r[32], r[33], r[34], r[35]]),
                u32::from_le_bytes([r[36], r[37], r[38], r[39]]),
            ],
            block_cnt: [
                u32::from_le_bytes([r[40], r[41], r[42], r[43]]),
                u32::from_le_bytes([r[44], r[45], r[46], r[47]]),
            ],
            last_vel_mv_s: [
                i32::from_le_bytes([r[48], r[49], r[50], r[51]]),
                i32::from_le_bytes([r[52], r[53], r[54], r[55]]),
            ],
            last_lead_us: if r.len() >= 60 {
                [
                    u16::from_le_bytes([r[56], r[57]]),
                    u16::from_le_bytes([r[58], r[59]]),
                ]
            } else {
                [0, 0]
            },
            layout_ver: if r.len() >= 64 {
                u32::from_le_bytes([r[60], r[61], r[62], r[63]])
            } else {
                0
            },
        })
    }

    pub fn set_ci_config(&self, cfg: ClickIntentConfig) -> Result<(), String> {
        let mut payload = [0u8; 25];
        payload[0] = 0x01;
        payload[1..25].copy_from_slice(&cfg.to_bytes());
        let r = self.vendor_xfer(0x6B, &payload, 150)?;
        if r.get(3).copied().unwrap_or(0xFF) != 0 {
            return Err(format!("SET_CI_CONFIG rejected (status {})", r[3]));
        }
        Ok(())
    }

    pub fn get_pv_status(&self) -> Result<PureVectorStatus, String> {
        let r = self.vendor_xfer(0x6B, &[0x02], 150)?;
        if r.len() < 52 {
            return Err("Short cmd 0x6B PV reply".into());
        }
        let magic = u32::from_le_bytes([r[4], r[5], r[6], r[7]]);
        if magic != CUSTOM_FW_MAGIC {
            return Err("Custom firmware not installed".into());
        }
        let cfg = PureVectorConfig::from_bytes(&r[8..48]).ok_or("Invalid PV config")?;
        let calls = u32::from_le_bytes([r[48], r[49], r[50], r[51]]);
        Ok(PureVectorStatus { config: cfg, calls })
    }

    pub fn set_pv_config(&self, cfg: PureVectorConfig) -> Result<(), String> {
        let mut payload = [0u8; 41];
        payload[0] = 0x03;
        payload[1..41].copy_from_slice(&cfg.to_bytes());
        let r = self.vendor_xfer(0x6B, &payload, 150)?;
        if r.get(3).copied().unwrap_or(0xFF) != 0 {
            return Err(format!("SET_PV_CONFIG rejected (status {})", r[3]));
        }
        Ok(())
    }

    pub fn reset_custom_stats(&self) -> Result<(), String> {
        let _ = self.vendor_xfer(0x6B, &[0x04], 150)?;
        Ok(())
    }

    /// Persist current Hall Strike + Polar Aim settings to mouse RRAM (`cmd 0x6B sub=0x06`, v1.0.17+).
    /// Works over both USB wired and 2.4 GHz wireless in < 1 ms — no re-flashing required!
    pub fn save_to_rram(&self) -> Result<(), String> {
        let r = self.vendor_xfer(0x6B, &[0x06], 300)?;
        let st = r.get(3).copied().unwrap_or(0xFF);
        if st != 0 {
            return Err(if st == 0xFF {
                "Persistent RRAM save requires firmware v1.0.17+0 — flash once over USB to enable.".into()
            } else {
                format!("RRAM save failed (status {st})")
            });
        }
        Ok(())
    }

    /// Fast memory/RRAM read via custom firmware `cmd 0x6B sub=0x05` (up to 56 bytes/packet).
    pub fn read_mem_fast(&self, addr: u32, len: u8) -> Result<Vec<u8>, String> {
        let n = len.min(56);
        let mut payload = [0u8; 6];
        payload[0] = 0x05;
        payload[1..5].copy_from_slice(&addr.to_le_bytes());
        payload[5] = n;
        let r = self.vendor_xfer(0x6B, &payload, 250)?;
        if r.len() < 4 + n as usize || r[3] != 0 {
            return Err("READ_MEM subcmd 0x05 unavailable (requires custom FW v1.0.13+)".into());
        }
        Ok(r[4..4 + n as usize].to_vec())
    }

    /// Dump a pristine MCUboot image directly from RRAM slot0 (0x20000) or slot1 (0x102000)
    /// using `cmd 0x6B sub=0x05` (~2 seconds for 370 KB). Picks whichever slot contains stock `1.0.11+0`.
    pub fn dump_stock_slot_fast<F>(&self, mut on_progress: F) -> Result<(Vec<u8>, u32), String>
    where
        F: FnMut(f32, &str),
    {
        const SLOTS: [u32; 2] = [0x0002_0000, 0x0010_2000];
        let mut chosen: Option<(u32, usize)> = None;

        for slot_addr in SLOTS {
            let hdr = self.read_mem_fast(slot_addr, 32)?;
            let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
            if magic != 0x96F3_B83D {
                continue;
            }
            let hdr_size = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;
            let img_size = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
            let maj = hdr[20];
            let min = hdr[21];
            let rev = u16::from_le_bytes([hdr[22], hdr[23]]);
            let tlv_hdr = self.read_mem_fast(slot_addr + (hdr_size + img_size) as u32, 4)?;
            let tlv_magic = u16::from_le_bytes([tlv_hdr[0], tlv_hdr[1]]);
            let tlv_tot = u16::from_le_bytes([tlv_hdr[2], tlv_hdr[3]]) as usize;
            if tlv_magic != 0x6907 && tlv_magic != 0x6908 {
                continue;
            }
            let total = hdr_size + img_size + tlv_tot;
            // Prefer stock 1.0.11+0 if present in either slot!
            if (maj, min, rev) == (1, 0, 11) {
                chosen = Some((slot_addr, total));
                break;
            }
            if chosen.is_none() {
                chosen = Some((slot_addr, total));
            }
        }

        let (base_addr, total_len) = chosen.ok_or("No valid MCUboot image found in slot0/slot1")?;
        let mut out = Vec::with_capacity(total_len);
        let mut off = 0usize;
        while off < total_len {
            let chunk = (total_len - off).min(56) as u8;
            let data = self.read_mem_fast(base_addr + off as u32, chunk)?;
            out.extend_from_slice(&data);
            off += data.len();
            if off % 4096 < 56 || off == total_len {
                on_progress(
                    off as f32 / total_len as f32,
                    &format!("Backing up firmware: {}/{} KB", off / 1024, total_len / 1024),
                );
            }
        }
        Ok((out, base_addr))
    }

    // -----------------------------------------------------------------------
    // USB HID OTA Flasher (0xB2 OUT / 0xB1 IN) — Exact port of flash_g6he.py
    // -----------------------------------------------------------------------

    fn make_ota_pkt(cmd: u8, args: &[u8], seq: u8, magic: [u8; 2]) -> [u8; 1 + OTA_DATA_SIZE] {
        let len = (args.len() + 3) as u8;
        let mut csum: u16 = cmd as u16;
        for &b in args {
            csum = csum.wrapping_add(b as u16);
        }
        let mut pkt = [0u8; 1 + OTA_DATA_SIZE];
        pkt[0] = OTA_REPORT_OUT;
        pkt[1] = magic[0];
        pkt[2] = magic[1];
        pkt[3] = len;
        pkt[4] = !len;
        pkt[5] = seq;
        pkt[6] = cmd;
        pkt[7..7 + args.len()].copy_from_slice(args);
        let cs = csum.to_le_bytes();
        pkt[7 + args.len()] = cs[0];
        pkt[8 + args.len()] = cs[1];
        pkt
    }

    fn ota_xfer(&self, cmd: u8, args: &[u8], seq: u8, magic: [u8; 2], timeout_ms: u64, allow_disc: bool) -> Result<Option<Vec<u8>>, String> {
        let dev = self.ota.as_ref().ok_or("OTA HID interface not open (connect via USB cable)")?;
        Self::drain(dev);
        let pkt = Self::make_ota_pkt(cmd, args, seq, magic);
        if let Err(e) = dev.write(&pkt) {
            if allow_disc {
                return Ok(None);
            }
            return Err(format!("OTA write 0x{cmd:02x}: {e}"));
        }

        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut raw = Vec::with_capacity(64);
        let mut buf = [0u8; 65];
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now()).as_millis() as i32;
            match dev.read_timeout(&mut buf, rem.clamp(1, 50)) {
                Ok(n) if n > 1 && buf[0] == OTA_REPORT_IN => {
                    raw.extend_from_slice(&buf[1..n]);
                    if raw.len() >= 3 {
                        let need = raw[2] as usize + 5;
                        if raw.len() >= need && raw[0] == 0xAA && raw[1] == 0x55 && (!raw[2]) == raw[3] {
                            let body_end = 3 + raw[2] as usize;
                            if body_end >= 5 && body_end <= raw.len() {
                                return Ok(Some(raw[5..body_end].to_vec()));
                            }
                        }
                    }
                }
                Ok(_) => continue,
                Err(_) if allow_disc => return Ok(None),
                Err(e) => return Err(format!("OTA read 0x{cmd:02x}: {e}")),
            }
        }
        Ok(None)
    }

    /// Flash a firmware image over USB HID OTA (~6 seconds).
    pub fn flash_firmware<F>(&self, data: &[u8], reboot: bool, mut on_progress: F) -> Result<(), String>
    where
        F: FnMut(f32, &str),
    {
        if data.is_empty() {
            return Err("Empty firmware image".into());
        }
        let crc = crc32fast::hash(data) ^ 0xFFFF_FFFF;

        on_progress(0.0, "Setting OTA CRC mode (0x62)...");
        let r62 = self
            .ota_xfer(0x62, &[0x00], 2, [0xAA, 0x55], 1000, false)?
            .ok_or("0x62 set-mode timeout")?;
        if r62.len() < 4 || r62[3] != 0 {
            return Err(format!("0x62 set-mode rejected: {r62:02x?}"));
        }

        on_progress(0.02, "Starting OTA session (0x63)...");
        let r63 = self
            .ota_xfer(0x63, &[], 3, [0xAA, 0x56], 3000, false)?
            .ok_or("0x63 start-OTA timeout")?;
        if r63.len() < 3 || r63[0] != 0xA1 || r63[2] != 0x63 {
            return Err(format!("0x63 start-OTA rejected: {r63:02x?}"));
        }

        let total = data.len();
        let mut seq: u8 = 1;
        let mut off = 0usize;
        let mut pkts = 0usize;
        while off < total {
            let end = (off + OTA_MAX_CHUNK).min(total);
            let chunk = &data[off..end];
            let mut ok = false;
            let mut last_err = String::new();
            for attempt in 0..5 {
                match self.ota_xfer(0x64, chunk, seq, [0xAA, 0x55], 1000, false)? {
                    Some(body) if body.len() >= 3 && body[0] == 0xA1 && body[2] == 0x64 => {
                        seq = (seq % 255) + 1;
                        ok = true;
                        break;
                    }
                    Some(body) => last_err = format!("unexpected 0x64 reply at {off}: {body:02x?}"),
                    None => last_err = format!("timeout at offset {off}"),
                }
                std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
            }
            if !ok {
                return Err(last_err);
            }
            off = end;
            pkts += 1;
            if off % 512 < OTA_MAX_CHUNK {
                std::thread::sleep(Duration::from_millis(2));
            }
            if pkts % 150 == 0 || off == total {
                on_progress(
                    0.03 + 0.90 * (off as f32 / total as f32),
                    &format!("Flashing {off}/{total} bytes..."),
                );
            }
        }

        std::thread::sleep(Duration::from_millis(50));
        on_progress(0.95, "Verifying CRC-32 on mouse (0x65)...");
        let mut args65 = [0u8; 8];
        args65[0..4].copy_from_slice(&crc.to_le_bytes());
        args65[4..8].copy_from_slice(&crc.to_le_bytes());
        let r65 = self
            .ota_xfer(0x65, &args65, seq, [0xAA, 0x55], 8000, false)?
            .ok_or("0x65 CRC verify timeout")?;
        if r65.len() < 5 || r65[4] != 0 {
            return Err(format!("0x65 CRC verify failed: {r65:02x?}"));
        }

        if reboot {
            on_progress(0.98, "Rebooting mouse (0x66)...");
            let _ = self.ota_xfer(0x66, &[], (seq % 255) + 1, [0xAA, 0x55], 1000, true);
        }
        on_progress(1.0, "Flash complete!");
        Ok(())
    }

    pub fn enter_bootloader(&self) -> Result<(), String> {
        let _ = self.ota_xfer(0xFF, &[], 1, [0xAA, 0x55], 500, true)?;
        Ok(())
    }
}
