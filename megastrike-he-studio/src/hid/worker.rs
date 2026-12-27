//! Non-blocking background HID worker thread.
//!
//! Keeps ALL USB/HID enumeration, polling, live tuning, RRAM dumping, and OTA flashing
//! completely off the UI thread so Wayland/Hyprland, Windows, and macOS event loops
//! stay 100% responsive even across workspace switches.

use crate::hid::patcher::{PatchOptions, build_patched_firmware, sha256_hex};
use crate::hid::protocol::{
    ClickIntentConfig, ClickIntentStatus, DeviceMode, G6HeDevice, MouseLiveInfo,
    PureVectorConfig, PureVectorStatus, discover_g6he,
};
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ClickLogEntry {
    pub id: u64,
    pub timestamp: String,
    pub button: &'static str,
    pub passed: bool,
    pub vel_mv_s: i32,
    pub reason: String,
    pub v_min: i32,
    pub shock_vel: i32,
    pub flagged: bool,
}

fn block_log_file_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("megastrike-he-studio")
        .join("hall_strike_blocks.log")
}

fn append_log_line(tag: &str, entry: &ClickLogEntry) {
    let path = block_log_file_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(
            f,
            "{} | {} | {} | vel={:+6} mV/s | {} (v_min={}, slam_limit={})",
            entry.timestamp,
            tag,
            entry.button,
            entry.vel_mv_s,
            entry.reason,
            entry.v_min,
            entry.shock_vel,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertCue {
    BlockedLmb,
    BlockedRmb,
    OpticalFallback,
}

/// Write a tiny 48 kHz 16-bit stereo PCM WAV containing a short, unmistakable alert cue.
/// Native 48 kHz stereo + wake lead-in + trailing drain silence ensures PipeWire / EasyEffects /
/// HDMI AVR pipelines never clip or drop short audio cues on stream teardown.
fn ensure_alert_wav(cue: AlertCue) -> Option<PathBuf> {
    let fname = match cue {
        AlertCue::BlockedLmb => "g6he_block_buzz_lmb_v3.wav",
        AlertCue::BlockedRmb => "g6he_block_buzz_rmb_v3.wav",
        AlertCue::OpticalFallback => "g6he_optical_fallback_v3.wav",
    };
    let path = std::env::temp_dir().join(fname);
    if path.exists() {
        return Some(path);
    }

    let sample_rate: u32 = 48_000;
    let channels: u16 = 2;
    let lead_samples = (sample_rate * 40 / 1000) as usize;
    let tone_samples = (sample_rate * 130 / 1000) as usize;
    let tail_samples = (sample_rate * 135 / 1000) as usize;
    let n_samples = lead_samples + tone_samples + tail_samples;

    let mut pcm = Vec::with_capacity(n_samples * 4);
    for _ in 0..lead_samples {
        pcm.extend_from_slice(&[0u8; 4]);
    }
    let fade_in = (sample_rate as f32 * 0.008).max(1.0);
    let fade_out = (sample_rate as f32 * 0.022).max(1.0);
    for i in 0..tone_samples {
        let t = i as f32 / sample_rate as f32;
        let env = ((i as f32 / fade_in).min(1.0)) * (((tone_samples - 1 - i) as f32 / fade_out).min(1.0));
        let sig = match cue {
            AlertCue::BlockedLmb => {
                let w = 2.0 * std::f32::consts::PI * 340.0 * t;
                (w.sin() * 0.62 + (2.0 * w).sin() * 0.28 + (3.0 * w).sin() * 0.14) * env
            }
            AlertCue::BlockedRmb => {
                let w = 2.0 * std::f32::consts::PI * 195.0 * t;
                (w.sin() * 0.62 + (2.0 * w).sin() * 0.28 + (3.0 * w).sin() * 0.14) * env
            }
            AlertCue::OpticalFallback => {
                // Crisp rising two-note chime (520 Hz -> 780 Hz) = suppressed at Hall, rescued by optical!
                let split = (sample_rate * 55 / 1000) as usize;
                let freq = if i < split { 520.0 } else { 780.0 };
                let w = 2.0 * std::f32::consts::PI * freq * t;
                (w.sin() * 0.78 + (2.0 * w).sin() * 0.22) * env
            }
        };
        let s16 = (sig * 0.45 * i16::MAX as f32).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let bytes = s16.to_le_bytes();
        pcm.extend_from_slice(&bytes);
        pcm.extend_from_slice(&bytes);
    }
    for _ in 0..tail_samples {
        pcm.extend_from_slice(&[0u8; 4]);
    }

    let data_len = pcm.len() as u32;
    let riff_len = 36 + data_len;
    let block_align: u16 = channels * 2;
    let byte_rate: u32 = sample_rate * block_align as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes()); // Stereo
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);

    std::fs::write(&path, &wav).ok()?;
    Some(path)
}

/// Non-blocking short audio alert cue (Blocked LMB, Blocked RMB, or Optical Fallback).
pub fn play_alert_cue(cue: AlertCue) {
    std::thread::spawn(move || {
        #[cfg(target_os = "linux")]
        if let Some(wav) = ensure_alert_wav(cue) {
            for bin in ["pw-play", "paplay", "aplay"] {
                if let Ok(mut child) = Command::new(bin)
                    .arg(&wav)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    let _ = child.wait();
                    return;
                }
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(wav) = ensure_alert_wav(cue) {
            let _ = Command::new("afplay")
                .arg(&wav)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(target_os = "windows")]
        {
            let freq = match cue {
                AlertCue::BlockedLmb => 340,
                AlertCue::BlockedRmb => 195,
                AlertCue::OpticalFallback => 680,
            };
            let _ = Command::new("powershell")
                .args(["-NoProfile", "-Command", &format!("[console]::beep({freq}, 95)")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    });
}

#[derive(Debug, Clone, Default)]
pub struct HidSnapshot {
    pub live: MouseLiveInfo,
    pub ci_status: Option<ClickIntentStatus>,
    pub pv_status: Option<PureVectorStatus>,
    pub click_log: VecDeque<ClickLogEntry>,
    pub flagged_log: Vec<ClickLogEntry>,
    pub block_log_path: String,
    pub busy: bool,
    pub progress: f32,
    pub progress_msg: String,
    pub toast: Option<(String, bool)>, // (message, is_error)
    pub synced_gen: u64,
}

pub enum HidCmd {
    Refresh,
    SetClickIntent(ClickIntentConfig),
    SetPureVector(PureVectorConfig),
    /// Temporary RAM-only Polar Aim toggle (used during Baseline / Blind A/B runs without overwriting saved RRAM).
    SetPureVectorTemp(PureVectorConfig),
    SetBlockBuzzer(bool),
    TestBuzzer,
    FlagLogEntry(u64),
    ClearBlockLog,
    ClearFlaggedLog,
    ResetStats,
    BuildAndFlash {
        stock: Vec<u8>,
        opts: PatchOptions,
    },
    RestoreStock(Vec<u8>),
    DumpStockSlot(PathBuf),
}

pub struct HidWorker {
    tx: Sender<HidCmd>,
    pub state: Arc<Mutex<HidSnapshot>>,
}

impl HidWorker {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<HidCmd>();
        let state = Arc::new(Mutex::new(HidSnapshot::default()));
        let shared = state.clone();

        std::thread::spawn(move || {
            let do_refresh = |shared: &Arc<Mutex<HidSnapshot>>| {
                match G6HeDevice::open() {
                    Ok(dev) => {
                        let live = dev.read_live_info().unwrap_or_else(|_| MouseLiveInfo {
                            mode: Some(dev.mode),
                            ..Default::default()
                        });
                        let ci = dev.get_ci_status().ok();
                        let pv = dev.get_pv_status().ok();
                        if let Ok(mut s) = shared.lock() {
                            s.live = live;
                            s.ci_status = ci;
                            s.pv_status = pv;
                            s.synced_gen = s.synced_gen.wrapping_add(1);
                        }
                    }
                    Err(_) => {
                        if let Ok(mut s) = shared.lock() {
                            s.live = MouseLiveInfo {
                                mode: Some(DeviceMode::Disconnected),
                                ..Default::default()
                            };
                            s.ci_status = None;
                            s.pv_status = None;
                            s.synced_gen = s.synced_gen.wrapping_add(1);
                        }
                    }
                }
            };

            // Initial non-blocking discovery on startup
            if let Ok(mut s) = shared.lock() {
                s.block_log_path = block_log_file_path().display().to_string();
            }
            do_refresh(&shared);

            let mut buzzer_on = false;
            let mut buzz_dev: Option<G6HeDevice> = None;
            let mut next_log_id: u64 = 1;
            let mut pending_lead: [Option<(u64, Instant)>; 2] = [None, None];
            let mut last_hotplug_check = Instant::now();
            let mut last_live_sync = Instant::now();
            let mut rram_dirty_since: Option<Instant> = None;
            let mut last_mode: DeviceMode = shared
                .lock()
                .ok()
                .and_then(|s| s.live.mode)
                .unwrap_or(DeviceMode::Disconnected);
            let mut last_blocks: Option<[u32; 2]> = shared
                .lock()
                .ok()
                .and_then(|s| s.ci_status.as_ref().map(|c| c.block_cnt));
            let mut last_passes: Option<[u32; 2]> = shared
                .lock()
                .ok()
                .and_then(|s| s.ci_status.as_ref().map(|c| c.pass_cnt));

            loop {
                // Always watch for click events (25 ms when buzzer ON, 60 ms lightweight logger otherwise)
                let poll_ms = if buzzer_on { 25 } else { 60 };
                let msg = match rx.recv_timeout(Duration::from_millis(poll_ms)) {
                    Ok(cmd) => Some(cmd),
                    Err(RecvTimeoutError::Timeout) => {
                        // Auto-detect USB cable plug/unplug & Wired <-> 2.4 GHz Wireless transitions every 1.0 s!
                        if last_hotplug_check.elapsed() >= Duration::from_millis(1000) {
                            last_hotplug_check = Instant::now();
                            if let Ok(disc) = discover_g6he() {
                                if disc.mode != last_mode {
                                    buzz_dev = None;
                                    do_refresh(&shared);
                                    if let Ok(mut s) = shared.lock() {
                                        last_mode = s.live.mode.unwrap_or(DeviceMode::Disconnected);
                                        last_blocks = s.ci_status.as_ref().map(|c| c.block_cnt);
                                        last_passes = s.ci_status.as_ref().map(|c| c.pass_cnt);
                                        // Clear stale error toast when USB cable connects
                                        if matches!(last_mode, DeviceMode::AppWired | DeviceMode::RecoveryBootloader)
                                            && s.toast.as_ref().map(|(_, err)| *err).unwrap_or(false)
                                        {
                                            s.toast = None;
                                        }
                                    }
                                    continue;
                                }
                            }
                        }

                        if buzz_dev.is_none() {
                            if let Ok(dev) = G6HeDevice::open() {
                                if dev.mode != last_mode {
                                    drop(dev);
                                    do_refresh(&shared);
                                    if let Ok(s) = shared.lock() {
                                        last_mode = s.live.mode.unwrap_or(DeviceMode::Disconnected);
                                        last_blocks = s.ci_status.as_ref().map(|c| c.block_cnt);
                                        last_passes = s.ci_status.as_ref().map(|c| c.pass_cnt);
                                    }
                                    continue;
                                }
                                buzz_dev = Some(dev);
                            }
                        }
                        if let Some(dev) = &buzz_dev {
                            match dev.get_ci_status() {
                                Ok(ci) => {
                                    let mut new_entries: Vec<ClickLogEntry> = Vec::new();
                                    let ts = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
                                    let mut optical_rescued_this_poll = [false; 2];
                                    if let Some(prev_pass) = last_passes {
                                        for ch in 0..2 {
                                            if ci.pass_cnt[ch] > prev_pass[ch] {
                                                let vel = ci.last_vel_mv_s[ch];
                                                let lead = ci.last_lead_us[ch];
                                                let (reason, is_opt_fallback) = if ci.layout_ver >= 16 {
                                                    if lead == 0xFFFF {
                                                        pending_lead[ch] = None;
                                                        ("Optical Fallback".to_string(), true)
                                                    } else if lead > 0 {
                                                        pending_lead[ch] = None;
                                                        (
                                                            format!(
                                                                "Hall Trigger · +{:.1} ms faster than optical",
                                                                lead as f32 / 1000.0
                                                            ),
                                                            false,
                                                        )
                                                    } else {
                                                        pending_lead[ch] = Some((next_log_id, Instant::now()));
                                                        ("Hall Trigger (silent tap)".to_string(), false)
                                                    }
                                                } else {
                                                    let via_optical = vel < ci.config.vel_thresh_mv_s
                                                        || (ci.config.shock_vel_mv_s > 0
                                                            && vel >= ci.config.shock_vel_mv_s);
                                                    if via_optical {
                                                        ("Optical Fallback".to_string(), true)
                                                    } else {
                                                        ("Hall Trigger".to_string(), false)
                                                    }
                                                };
                                                if is_opt_fallback {
                                                    optical_rescued_this_poll[ch] = true;
                                                    if buzzer_on {
                                                        play_alert_cue(AlertCue::OpticalFallback);
                                                    }
                                                }
                                                let entry = ClickLogEntry {
                                                    id: next_log_id,
                                                    timestamp: ts.clone(),
                                                    button: if ch == 0 { "LMB" } else { "RMB" },
                                                    passed: true,
                                                    vel_mv_s: vel,
                                                    reason,
                                                    v_min: ci.config.vel_thresh_mv_s,
                                                    shock_vel: ci.config.shock_vel_mv_s,
                                                    flagged: false,
                                                };
                                                next_log_id += 1;
                                                new_entries.push(entry);
                                            }
                                        }
                                    }
                                    if let Some(prev_blk) = last_blocks {
                                        for ch in 0..2 {
                                            if ci.block_cnt[ch] > prev_blk[ch] {
                                                // If Optical Fallback already fired in the exact same 25 ms poll,
                                                // its rising chime covers the event without overlapping a buzz.
                                                if buzzer_on && !optical_rescued_this_poll[ch] {
                                                    play_alert_cue(if ch == 1 {
                                                        AlertCue::BlockedRmb
                                                    } else {
                                                        AlertCue::BlockedLmb
                                                    });
                                                }
                                                let vel = ci.last_vel_mv_s[ch];
                                                let reason = if vel < ci.config.vel_thresh_mv_s {
                                                    "Too Slow (< Min Speed)"
                                                } else if ci.config.shock_vel_mv_s > 0
                                                    && vel >= ci.config.shock_vel_mv_s
                                                {
                                                    "Too Fast (Slam Spike)"
                                                } else {
                                                    "Suppressed"
                                                };
                                                let entry = ClickLogEntry {
                                                    id: next_log_id,
                                                    timestamp: ts.clone(),
                                                    button: if ch == 0 { "LMB" } else { "RMB" },
                                                    passed: false,
                                                    vel_mv_s: vel,
                                                    reason: reason.to_string(),
                                                    v_min: ci.config.vel_thresh_mv_s,
                                                    shock_vel: ci.config.shock_vel_mv_s,
                                                    flagged: false,
                                                };
                                                next_log_id += 1;
                                                append_log_line("BLOCKED", &entry);
                                                new_entries.push(entry);
                                            }
                                        }
                                    }
                                    // If optical broke a few ms AFTER our first HID poll of a Hall Trigger pass,
                                    // patch that exact entry's latency advantage in-place!
                                    let mut lead_updates: Vec<(u64, String)> = Vec::new();
                                    if ci.layout_ver >= 16 {
                                        for ch in 0..2 {
                                            if let Some((eid, t0)) = pending_lead[ch] {
                                                let lead = ci.last_lead_us[ch];
                                                if lead > 0 && lead < 0xFFFF {
                                                    lead_updates.push((
                                                        eid,
                                                        format!(
                                                            "Hall Trigger · +{:.1} ms faster than optical",
                                                            lead as f32 / 1000.0
                                                        ),
                                                    ));
                                                    pending_lead[ch] = None;
                                                } else if t0.elapsed() > Duration::from_millis(250) {
                                                    pending_lead[ch] = None;
                                                }
                                            }
                                        }
                                    }
                                    let changed = last_blocks != Some(ci.block_cnt)
                                        || last_passes != Some(ci.pass_cnt)
                                        || !lead_updates.is_empty();
                                    last_blocks = Some(ci.block_cnt);
                                    last_passes = Some(ci.pass_cnt);
                                    if let Ok(mut s) = shared.lock() {
                                        for e in new_entries {
                                            if s.click_log.len() >= 120 {
                                                s.click_log.pop_front();
                                            }
                                            s.click_log.push_back(e);
                                        }
                                        for (eid, new_reason) in lead_updates {
                                            if let Some(e) = s.click_log.iter_mut().find(|e| e.id == eid) {
                                                e.reason = new_reason.clone();
                                            }
                                            if let Some(e) = s.flagged_log.iter_mut().find(|e| e.id == eid) {
                                                e.reason = new_reason;
                                            }
                                        }
                                        if changed {
                                            s.ci_status = Some(ci);
                                        }
                                    }

                                    // Debounced auto-save to mouse RRAM 500 ms after the last tuning change
                                    // (writes once after dragging stops; works wired & wireless on v1.0.17+!)
                                    if let Some(t_dirty) = rram_dirty_since {
                                        if t_dirty.elapsed() >= Duration::from_millis(500) {
                                            rram_dirty_since = None;
                                            if ci.layout_ver >= 17 {
                                                let _ = dev.save_to_rram();
                                            }
                                        }
                                    }

                                    // Periodically refresh live DPI / actuation / Rapid Trigger state every 1.5 s
                                    // so mouse DPI hotkeys and Keychron Launcher edits sync automatically!
                                    if last_live_sync.elapsed() >= Duration::from_millis(1500) {
                                        last_live_sync = Instant::now();
                                        if let Ok(live) = dev.read_live_info() {
                                            if let Ok(mut s) = shared.lock() {
                                                s.live = live;
                                            }
                                        }
                                    }
                                }
                                Err(_) => {
                                    buzz_dev = None;
                                }
                            }
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };

                let Some(cmd) = msg else { continue };
                match cmd {
                    HidCmd::Refresh => {
                        buzz_dev = None;
                        do_refresh(&shared);
                        if let Ok(s) = shared.lock() {
                            last_mode = s.live.mode.unwrap_or(DeviceMode::Disconnected);
                            last_blocks = s.ci_status.as_ref().map(|c| c.block_cnt);
                            last_passes = s.ci_status.as_ref().map(|c| c.pass_cnt);
                        }
                    }

                    HidCmd::SetBlockBuzzer(en) => {
                        buzzer_on = en;
                    }

                    HidCmd::TestBuzzer => {
                        play_alert_cue(AlertCue::BlockedLmb);
                        std::thread::spawn(|| {
                            std::thread::sleep(Duration::from_millis(260));
                            play_alert_cue(AlertCue::BlockedRmb);
                            std::thread::sleep(Duration::from_millis(260));
                            play_alert_cue(AlertCue::OpticalFallback);
                        });
                    }

                    HidCmd::FlagLogEntry(target_id) => {
                        if let Ok(mut s) = shared.lock() {
                            let existing_idx = s.flagged_log.iter().position(|e| e.id == target_id);
                            if let Some(idx) = existing_idx {
                                s.flagged_log.remove(idx);
                                if let Some(entry) = s.click_log.iter_mut().find(|e| e.id == target_id) {
                                    entry.flagged = false;
                                }
                            } else if let Some(entry) = s.click_log.iter_mut().find(|e| e.id == target_id) {
                                entry.flagged = true;
                                let tag = if entry.passed {
                                    "FLAGGED_UNINTENDED_CLICK"
                                } else {
                                    "FLAGGED_FALSE_BLOCK"
                                };
                                append_log_line(tag, entry);
                                let cloned = entry.clone();
                                s.flagged_log.push(cloned);
                            }
                        }
                    }

                    HidCmd::ClearBlockLog => {
                        if let Ok(mut s) = shared.lock() {
                            s.click_log.clear();
                        }
                    }

                    HidCmd::ClearFlaggedLog => {
                        if let Ok(mut s) = shared.lock() {
                            s.flagged_log.clear();
                            for e in s.click_log.iter_mut() {
                                e.flagged = false;
                            }
                        }
                    }

                    HidCmd::SetClickIntent(cfg) => {
                        buzz_dev = None;
                        let res = G6HeDevice::open().and_then(|d| d.set_ci_config(cfg));
                        if let Ok(mut s) = shared.lock() {
                            s.toast = match &res {
                                Ok(_) => Some((
                                    if cfg.enabled != 0 {
                                        "Hall Strike updated & auto-saved".into()
                                    } else {
                                        "Hall Strike paused".into()
                                    },
                                    false,
                                )),
                                Err(e) => Some((format!("Hall Strike update failed: {e}"), true)),
                            };
                        }
                        if res.is_ok() {
                            rram_dirty_since = Some(Instant::now());
                            do_refresh(&shared);
                        }
                    }

                    HidCmd::SetPureVector(cfg) => {
                        buzz_dev = None;
                        let res = G6HeDevice::open().and_then(|d| d.set_pv_config(cfg));
                        if let Ok(mut s) = shared.lock() {
                            s.toast = match &res {
                                Ok(_) => Some((
                                    if cfg.enabled != 0 {
                                        "Polar Aim curve active & auto-saved".into()
                                    } else {
                                        "Polar Aim switched off".into()
                                    },
                                    false,
                                )),
                                Err(e) => Some((format!("Polar Aim update failed: {e}"), true)),
                            };
                        }
                        if res.is_ok() {
                            rram_dirty_since = Some(Instant::now());
                            do_refresh(&shared);
                        }
                    }

                    HidCmd::SetPureVectorTemp(cfg) => {
                        buzz_dev = None;
                        let _ = G6HeDevice::open().and_then(|d| d.set_pv_config(cfg));
                    }

                    HidCmd::ResetStats => {
                        buzz_dev = None;
                        let _ = G6HeDevice::open().and_then(|d| d.reset_custom_stats());
                        do_refresh(&shared);
                        last_blocks = Some([0, 0]);
                        last_passes = Some([0, 0]);
                    }

                    HidCmd::BuildAndFlash { stock, opts } => {
                        buzz_dev = None;
                        if let Ok(mut s) = shared.lock() {
                            s.busy = true;
                            s.progress = 0.0;
                            s.progress_msg = "Patching firmware…".into();
                        }
                        let shared_cb = shared.clone();
                        let res = (|| -> Result<String, String> {
                            let dev = G6HeDevice::open()?;
                            if dev.mode == DeviceMode::AppWireless {
                                return Err("Plug the mouse in via USB cable — flashing is not supported over 2.4 GHz wireless.".into());
                            }
                            let patched = build_patched_firmware(&stock, &opts)?;
                            dev.flash_firmware(&patched, true, |f, msg| {
                                if let Ok(mut s) = shared_cb.lock() {
                                    s.progress = f;
                                    s.progress_msg = msg.to_string();
                                }
                            })?;
                            Ok(format!("Flashed v1.0.{}+0 — mouse rebooting", opts.version_patch))
                        })();
                        if let Ok(mut s) = shared.lock() {
                            s.busy = false;
                            s.progress = 1.0;
                            s.toast = match res {
                                Ok(msg) => Some((msg, false)),
                                Err(err) => Some((err, true)),
                            };
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2200));
                        do_refresh(&shared);
                        if let Ok(s) = shared.lock() {
                            last_mode = s.live.mode.unwrap_or(DeviceMode::Disconnected);
                            last_blocks = s.ci_status.as_ref().map(|c| c.block_cnt);
                            last_passes = s.ci_status.as_ref().map(|c| c.pass_cnt);
                        }
                    }

                    HidCmd::RestoreStock(stock) => {
                        buzz_dev = None;
                        if let Ok(mut s) = shared.lock() {
                            s.busy = true;
                            s.progress = 0.0;
                            s.progress_msg = "Restoring stock firmware…".into();
                        }
                        let shared_cb = shared.clone();
                        let res = G6HeDevice::open().and_then(|dev| {
                            dev.flash_firmware(&stock, true, |f, msg| {
                                if let Ok(mut s) = shared_cb.lock() {
                                    s.progress = f;
                                    s.progress_msg = msg.to_string();
                                }
                            })
                        });
                        if let Ok(mut s) = shared.lock() {
                            s.busy = false;
                            s.progress = 1.0;
                            s.toast = match res {
                                Ok(_) => Some(("Stock firmware restored — mouse rebooting".into(), false)),
                                Err(err) => Some((err, true)),
                            };
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2200));
                        do_refresh(&shared);
                    }

                    HidCmd::DumpStockSlot(save_path) => {
                        buzz_dev = None;
                        if let Ok(mut s) = shared.lock() {
                            s.busy = true;
                            s.progress = 0.0;
                            s.progress_msg = "Reading RRAM backup slot…".into();
                        }
                        let shared_cb = shared.clone();
                        let res = (|| -> Result<String, String> {
                            let dev = G6HeDevice::open()?;
                            let (bytes, slot_addr) = dev.dump_stock_slot_fast(|f, msg| {
                                if let Ok(mut s) = shared_cb.lock() {
                                    s.progress = f;
                                    s.progress_msg = msg.to_string();
                                }
                            })?;
                            std::fs::write(&save_path, &bytes).map_err(|e| format!("Save failed: {e}"))?;
                            let sha = sha256_hex(&bytes);
                            Ok(format!(
                                "Saved {} B from 0x{slot_addr:06x} ({}…)",
                                bytes.len(),
                                &sha[..12]
                            ))
                        })();
                        if let Ok(mut s) = shared.lock() {
                            s.busy = false;
                            s.progress = 1.0;
                            s.toast = match res {
                                Ok(msg) => Some((msg, false)),
                                Err(err) => Some((err, true)),
                            };
                        }
                    }
                }
            }
        });

        Self { tx, state }
    }

    pub fn send(&self, cmd: HidCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn snapshot(&self) -> HidSnapshot {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}
