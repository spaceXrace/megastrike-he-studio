//! Click Intent Tab — clean Apple-inspired UI with 1-click ON/OFF,
//! segmented presets, focus-safe Hall oscilloscope, and guided visual calibrator.

use crate::hid::{
    ClickIntentConfig, DeviceMode, G6HeDevice, HidCmd, HidSnapshot, HidWorker,
    LibinputDebounceState, detect_libinput_debounce, set_libinput_debounce_disabled,
};
use crate::math::click_intent::{
    CalTracePoint, CalibrationEval, ClickEventSummary, auto_speed_window_ms, check_window_health,
    evaluate_ci_config, extract_click_events, mv_to_travel_mm, optimize_ci_from_events,
};
use crate::ui::charts::{ScopeClickMarker, draw_ci_cal_scatter, draw_hall_scope};
use crate::ui::fx::{StudioFx, burning_status_pill, draw_electric_text};
use crate::ui::theme::{
    ACCENT_AMBER, ACCENT_AMBER_TEXT, ACCENT_BLUE, ACCENT_BLUE_TEXT, ACCENT_GREEN,
    ACCENT_GREEN_TEXT, ACCENT_PURPLE, ACCENT_PURPLE_TEXT, ACCENT_RED, BG_WELL, BORDER_HAIRLINE,
    TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY, alpen_font, card, mini_toggle, primary_button,
    secondary_button, segmented_control, status_pill, toggle_switch,
};
use egui::Vec2;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiPresetChoice {
    Recommended,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    All,
    Blocked,
    Passed,
    Flagged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalStep {
    Idle,
    Baseline,
    NormalClicks,
    SilentClicks,
    HeavyRestSlam,
    Done,
}

pub struct ScopeBuffer {
    pub t0: Instant,
    pub l_travel: VecDeque<(f64, f32)>,
    pub r_travel: VecDeque<(f64, f32)>,
    pub markers: VecDeque<ScopeClickMarker>,
    pub l_rest_mv: f32,
    pub r_rest_mv: f32,
    pub latest_l_state: u8,
    pub latest_r_state: u8,
    pub recording: bool,
    pub record_left: bool,
    pub rec_start: Option<Instant>,
    pub rec_pts: Vec<CalTracePoint>,
}

impl Default for ScopeBuffer {
    fn default() -> Self {
        Self {
            t0: Instant::now(),
            l_travel: VecDeque::with_capacity(600),
            r_travel: VecDeque::with_capacity(600),
            markers: VecDeque::with_capacity(64),
            l_rest_mv: 1803.0,
            r_rest_mv: 1772.0,
            latest_l_state: 0,
            latest_r_state: 0,
            recording: false,
            record_left: true,
            rec_start: None,
            rec_pts: Vec::new(),
        }
    }
}

pub struct ClickIntentTabState {
    pub draft: ClickIntentConfig,
    pub preset: CiPresetChoice,
    pub auto_speed_window: bool,
    pub cal_left_button: bool,
    pub cal_step: CalStep,
    pub cal_step_end: Option<Instant>,
    pub cal_events: Vec<ClickEventSummary>,
    pub cal_eval: Option<CalibrationEval>,
    pub cal_speed_only_opt: bool,
    pub block_buzzer: bool,
    pub log_filter: LogFilter,
    pub log_list_rect: Option<egui::Rect>,
    pub frozen_log_ids: Option<Vec<u64>>,
    pub dirty_sync: bool,
    pub last_auto_sync: Option<Instant>,
    pub os_debounce: LibinputDebounceState,
    pub os_debounce_dismissed: bool,
    pub os_debounce_err: Option<String>,
    os_debounce_rx: Option<Receiver<Result<LibinputDebounceState, String>>>,
    pub scope_running: Arc<AtomicBool>,
    pub scope_buf: Arc<Mutex<ScopeBuffer>>,
}

impl Default for ClickIntentTabState {
    fn default() -> Self {
        Self {
            draft: ClickIntentConfig::preset_recommended(),
            preset: CiPresetChoice::Recommended,
            auto_speed_window: true,
            cal_left_button: true,
            cal_step: CalStep::Idle,
            cal_step_end: None,
            cal_events: Vec::new(),
            cal_eval: None,
            cal_speed_only_opt: false,
            block_buzzer: false,
            log_filter: LogFilter::All,
            log_list_rect: None,
            frozen_log_ids: None,
            dirty_sync: false,
            last_auto_sync: None,
            os_debounce: detect_libinput_debounce(),
            os_debounce_dismissed: false,
            os_debounce_err: None,
            os_debounce_rx: None,
            scope_running: Arc::new(AtomicBool::new(false)),
            scope_buf: Arc::new(Mutex::new(ScopeBuffer::default())),
        }
    }
}

impl ClickIntentTabState {
    fn trigger_os_debounce_change(&mut self, ctx: egui::Context, disable: bool) {
        if self.os_debounce_rx.is_some() {
            return;
        }
        self.os_debounce_err = None;
        let (tx, rx) = mpsc::channel();
        self.os_debounce_rx = Some(rx);
        std::thread::spawn(move || {
            let res = set_libinput_debounce_disabled(disable);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }
    pub fn sync_preset_from_draft(&mut self) {
        let rec = ClickIntentConfig::preset_recommended();
        let rec_snipe = ClickIntentConfig::preset_recommended_supersnipe();
        let matches = |p: ClickIntentConfig| {
            self.draft.act_override_01 == p.act_override_01
                && self.draft.vel_thresh_mv_s == p.vel_thresh_mv_s
                && self.draft.window_us == p.window_us
                && self.draft.rt_gate_repress == p.rt_gate_repress
        };
        self.preset = if matches(rec) || matches(rec_snipe) {
            CiPresetChoice::Recommended
        } else {
            CiPresetChoice::Custom
        };
        let eff_act = if self.draft.act_override_01 > 0 {
            self.draft.act_override_01 as f32 / 100.0
        } else {
            0.10
        };
        let expected_us = (auto_speed_window_ms(eff_act, self.draft.vel_thresh_mv_s) * 1000.0).round() as i32;
        self.auto_speed_window = (self.draft.window_us as i32 - expected_us).abs() <= 500;
    }

    pub fn ensure_scope_started(&self) {
        if self.scope_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = self.scope_running.clone();
        let shared = self.scope_buf.clone();
        std::thread::spawn(move || {
            let Ok(dev) = G6HeDevice::open() else {
                running.store(false, Ordering::SeqCst);
                return;
            };
            while running.load(Ordering::Relaxed) {
                let tick_start = Instant::now();
                let mut is_recording = false;
                let mut edges: Vec<(f64, bool, u8)> = Vec::new(); // (t_s, is_right, prev_state)
                if let Ok(s) = dev.poll_hall() {
                    if let Ok(mut b) = shared.lock() {
                        let now_s = b.t0.elapsed().as_secs_f64();
                        if s.l_travel_01 == 0 && s.l_flt_mv > 1200 {
                            b.l_rest_mv = b.l_rest_mv * 0.98 + s.l_flt_mv as f32 * 0.02;
                        }
                        if s.r_travel_01 == 0 && s.r_flt_mv > 1200 {
                            b.r_rest_mv = b.r_rest_mv * 0.98 + s.r_flt_mv as f32 * 0.02;
                        }
                        let lm = mv_to_travel_mm(s.l_flt_mv as f32, b.l_rest_mv, true);
                        let rm = mv_to_travel_mm(s.r_flt_mv as f32, b.r_rest_mv, false);
                        b.l_travel.push_back((now_s, lm));
                        b.r_travel.push_back((now_s, rm));
                        // Prune points older than 3.0 s so the 2.5 s real-time scope stays crisp & bounded
                        let cutoff = now_s - 3.0;
                        while b.l_travel.front().map(|&(t, _)| t < cutoff).unwrap_or(false) {
                            b.l_travel.pop_front();
                        }
                        while b.r_travel.front().map(|&(t, _)| t < cutoff).unwrap_or(false) {
                            b.r_travel.pop_front();
                        }
                        while b.markers.front().map(|m| m.t_s < cutoff).unwrap_or(false) {
                            b.markers.pop_front();
                        }
                        if b.latest_l_state != 2 && s.l_ci_state == 2 {
                            edges.push((now_s, false, b.latest_l_state));
                        }
                        if b.latest_r_state != 2 && s.r_ci_state == 2 {
                            edges.push((now_s, true, b.latest_r_state));
                        }
                        b.latest_l_state = s.l_ci_state;
                        b.latest_r_state = s.r_ci_state;
                        is_recording = b.recording;

                        if b.recording {
                            if let Some(t0) = b.rec_start {
                                let t_ms = t0.elapsed().as_secs_f64() * 1000.0;
                                let pt = if b.record_left {
                                    CalTracePoint { t_ms, raw_mv: s.l_raw_mv, flt_mv: s.l_flt_mv, travel_01: s.l_travel_01 }
                                } else {
                                    CalTracePoint { t_ms, raw_mv: s.r_raw_mv, flt_mv: s.r_flt_mv, travel_01: s.r_travel_01 }
                                };
                                b.rec_pts.push(pt);
                            }
                        }
                    }
                }
                // Classify any accepted-click rising edge as Hall Trigger (green) vs Optical Fallback (white)
                if !edges.is_empty() {
                    let ci_opt = if edges.iter().any(|&(_, _, prev)| prev != 3) {
                        dev.get_ci_status().ok()
                    } else {
                        None
                    };
                    if let Ok(mut b) = shared.lock() {
                        for (t_s, is_right, prev) in edges {
                            let ch = if is_right { 1 } else { 0 };
                            let is_optical = if prev == 3 {
                                true
                            } else if let Some(ci) = ci_opt {
                                if ci.layout_ver >= 16 {
                                    ci.last_lead_us[ch] == 0xFFFF
                                } else {
                                    let v = ci.last_vel_mv_s[ch];
                                    v < ci.config.vel_thresh_mv_s
                                        || (ci.config.shock_vel_mv_s > 0 && v >= ci.config.shock_vel_mv_s)
                                }
                            } else {
                                false
                            };
                            b.markers.push_back(ScopeClickMarker {
                                t_s,
                                is_optical,
                                is_right,
                            });
                        }
                    }
                }
                // Pace steady ~250 Hz (4 ms) for crisp live scope triggers on a fixed wall-clock X-axis;
                // switch to 1 ms burst only while actively recording guided calibration.
                let target = std::time::Duration::from_millis(if is_recording { 1 } else { 4 });
                if let Some(rem) = target.checked_sub(tick_start.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
        });
    }

    pub fn stop_scope(&self) {
        self.scope_running.store(false, Ordering::SeqCst);
    }
}

fn state_label(s: u8) -> (&'static str, egui::Color32, egui::Color32) {
    match s {
        0 => ("Idle", TEXT_SECONDARY, TEXT_SECONDARY),
        1 => ("Grace", ACCENT_AMBER, ACCENT_AMBER_TEXT),
        2 => ("Passed", ACCENT_GREEN, ACCENT_GREEN_TEXT),
        3 => ("Blocked", ACCENT_RED, ACCENT_RED),
        4 => ("Verifying", ACCENT_AMBER, ACCENT_AMBER_TEXT),
        _ => ("—", TEXT_SECONDARY, TEXT_SECONDARY),
    }
}

pub fn show_click_intent_tab(
    ui: &mut egui::Ui,
    st: &mut ClickIntentTabState,
    snap: &HidSnapshot,
    worker: &HidWorker,
    window_focused: bool,
    fx: &mut StudioFx,
) {
    // Poll non-blocking pkexec result for Linux libinput debounce toggle
    if let Some(rx) = &st.os_debounce_rx {
        if let Ok(res) = rx.try_recv() {
            st.os_debounce_rx = None;
            match res {
                Ok(new_state) => {
                    st.os_debounce = new_state;
                    st.os_debounce_err = None;
                    st.os_debounce_dismissed = false;
                }
                Err(e) => {
                    st.os_debounce_err = Some(e);
                }
            }
        }
    }

    // Advance calibration timer cleanly
    if let Some(end_t) = st.cal_step_end {
        if Instant::now() >= end_t {
            st.cal_step_end = None;
            let (pts, rest_mv) = if let Ok(mut b) = st.scope_buf.lock() {
                b.recording = false;
                let rest = if st.cal_left_button { b.l_rest_mv } else { b.r_rest_mv };
                (std::mem::take(&mut b.rec_pts), rest)
            } else {
                (Vec::new(), 1800.0)
            };
            match st.cal_step {
                CalStep::Baseline => {
                    if !pts.is_empty() {
                        let avg = pts.iter().map(|p| p.flt_mv as f32).sum::<f32>() / pts.len() as f32;
                        if let Ok(mut b) = st.scope_buf.lock() {
                            if st.cal_left_button { b.l_rest_mv = avg; } else { b.r_rest_mv = avg; }
                        }
                    }
                    st.cal_step = CalStep::NormalClicks;
                }
                CalStep::NormalClicks => {
                    st.cal_events.extend(extract_click_events("Normal", true, rest_mv, &pts));
                    st.cal_step = CalStep::SilentClicks;
                }
                CalStep::SilentClicks => {
                    st.cal_events.extend(extract_click_events("Silent", true, rest_mv, &pts));
                    st.cal_step = CalStep::HeavyRestSlam;
                }
                CalStep::HeavyRestSlam => {
                    st.cal_events.extend(extract_click_events("Accidental", false, rest_mv, &pts));
                    st.cal_eval = Some(optimize_ci_from_events(&st.cal_events, st.cal_speed_only_opt));
                    st.cal_step = CalStep::Done;
                }
                _ => {}
            }
        } else if window_focused {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    // Header + Master Toggle
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            draw_electric_text(
                ui,
                "HALL STRIKE",
                alpen_font(26.0),
                fx.hall_flash_age(),
                TEXT_PRIMARY,
            );
            ui.label(
                egui::RichText::new("Fires deliberate clicks at 0.10 mm while slow finger rests fall back to the optical switch.")
                    .size(12.0)
                    .color(TEXT_SECONDARY),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut on = st.draft.enabled != 0;
            let resp = toggle_switch(ui, &mut on);
            if resp.changed() {
                st.draft.enabled = if on { 1 } else { 0 };
                worker.send(HidCmd::SetClickIntent(st.draft));
                if on {
                    fx.trigger_hall_strike(Some(resp.rect.center()));
                }
            }
            ui.label(
                egui::RichText::new(if on { "Active" } else { "Off" })
                    .size(13.0)
                    .strong()
                    .color(if on { ACCENT_GREEN } else { TEXT_SECONDARY }),
            );
        });
    });

    ui.add_space(14.0);

    // Warn only if the mouse itself is running a 1.0.x firmware older than v1.0.18
    let fw_parts: Option<(u32, u32, u32)> = snap.live.fw_version.split('+').next().and_then(|v| {
        let mut it = v.split('.');
        Some((
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        ))
    });
    if let Some((1, 0, patch)) = fw_parts {
        if patch < 18 {
            let ver = &snap.live.fw_version;
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(245, 158, 11, 22))
                .stroke(egui::Stroke::new(1.0_f32, ACCENT_AMBER))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        status_pill(ui, "Firmware Update Available", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                        ui.label(
                            egui::RichText::new(format!(
                                "Mouse is on v{ver}. Plug in via USB and update to v1.0.18+0 in Overview to enable SUPERSNIPE & custom actuation."
                            ))
                            .size(12.0)
                            .color(TEXT_PRIMARY),
                        );
                    });
                });
            ui.add_space(12.0);
        }
    }

    // Preset Bar (Recommended | Custom) + Live Counters
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let changed = segmented_control(
                ui,
                &mut st.preset,
                &[
                    (CiPresetChoice::Recommended, "Recommended"),
                    (CiPresetChoice::Custom, "Custom"),
                ],
            );
            if changed && st.preset == CiPresetChoice::Recommended {
                let en = st.draft.enabled;
                st.draft = if st.draft.is_supersnipe() {
                    ClickIntentConfig::preset_recommended_supersnipe()
                } else {
                    ClickIntentConfig::preset_recommended()
                };
                st.draft.enabled = en;
                worker.send(HidCmd::SetClickIntent(st.draft));
            }
            if st.draft.is_supersnipe() {
                let lbl = format!("SUPERSNIPE · {:.2} mm", st.draft.act_override_01 as f32 / 100.0);
                if st.draft.enabled != 0 {
                    fx.mark_ambient_active();
                    burning_status_pill(ui, &lbl, fx.time_s());
                } else {
                    status_pill(ui, &lbl, ACCENT_BLUE, ACCENT_BLUE_TEXT);
                }
            } else if st.draft.act_override_01 > 0 {
                status_pill(
                    ui,
                    &format!("Custom · {:.2} mm", st.draft.act_override_01 as f32 / 100.0),
                    ACCENT_PURPLE,
                    ACCENT_PURPLE_TEXT,
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(c) = &snap.ci_status {
                    if secondary_button(ui, "Reset", true).clicked() {
                        worker.send(HidCmd::ResetStats);
                    }
                    status_pill(
                        ui,
                        &format!("RMB {} / {} blk", c.pass_cnt[1], c.block_cnt[1]),
                        ACCENT_PURPLE,
                        ACCENT_PURPLE_TEXT,
                    );
                    status_pill(
                        ui,
                        &format!("LMB {} / {} blk", c.pass_cnt[0], c.block_cnt[0]),
                        ACCENT_BLUE,
                        ACCENT_BLUE_TEXT,
                    );
                }
            });
        });

        // Show Keychron Launcher setup warning only when connected and settings need adjustment
        let connected = matches!(
            snap.live.mode,
            Some(DeviceMode::AppWired | DeviceMode::AppWireless)
        );
        let act_ok = snap.live.lmb_actuation_mm > 0.01
            && snap.live.lmb_actuation_mm <= 0.12
            && snap.live.rmb_actuation_mm > 0.01
            && snap.live.rmb_actuation_mm <= 0.12;
        let rt_off = !snap.live.lmb_rt_enabled && !snap.live.rmb_rt_enabled;
        if connected && (!act_ok || !rt_off) {
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(BG_WELL)
                .stroke(egui::Stroke::new(1.0_f32, BORDER_HAIRLINE))
                .corner_radius(9.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new("Keychron Launcher Setup:")
                                .size(11.5)
                                .strong()
                                .color(TEXT_SECONDARY),
                        );
                        if !act_ok {
                            status_pill(
                                ui,
                                "Set Magnetic Trigger to 0.10 mm (Setting 1)",
                                ACCENT_AMBER,
                                ACCENT_AMBER_TEXT,
                            );
                        }
                        if !rt_off {
                            status_pill(
                                ui,
                                "Turn Rapid Trigger off",
                                ACCENT_AMBER,
                                ACCENT_AMBER_TEXT,
                            );
                        }
                    });
                });
        }
        // Linux libinput OS-level button debounce notification & 1-click override
        let os_busy = st.os_debounce_rx.is_some();
        let show_os_banner = match st.os_debounce {
            LibinputDebounceState::Active => !st.os_debounce_dismissed,
            LibinputDebounceState::DisabledPendingReplug => true,
            LibinputDebounceState::Disabled | LibinputDebounceState::NotApplicable => false,
        };
        if show_os_banner {
            ui.add_space(10.0);
            let is_pending = st.os_debounce == LibinputDebounceState::DisabledPendingReplug;
            let (fill, stroke) = if is_pending {
                (
                    egui::Color32::from_rgba_unmultiplied(48, 209, 88, 18),
                    ACCENT_GREEN,
                )
            } else {
                (
                    egui::Color32::from_rgba_unmultiplied(245, 158, 11, 20),
                    ACCENT_AMBER,
                )
            };
            egui::Frame::new()
                .fill(fill)
                .stroke(egui::Stroke::new(1.0_f32, stroke))
                .corner_radius(9.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        if is_pending {
                            status_pill(ui, "OS Debounce Disabled", ACCENT_GREEN, ACCENT_GREEN_TEXT);
                            ui.label(
                                egui::RichText::new("Saved to /etc/libinput/local-overrides.quirks — unplug & replug mouse (or restart session) to apply.")
                                    .size(11.5)
                                    .color(TEXT_PRIMARY),
                            );
                        } else {
                            status_pill(ui, "Linux libinput Debounce Active", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                            ui.label(
                                egui::RichText::new("OS software debouncing (12–25 ms) drops rapid/drag clicks (>40 CPS) before apps see them.")
                                    .size(11.5)
                                    .color(TEXT_PRIMARY),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if is_pending {
                                let lbl = if os_busy { "Authorizing…" } else { "Re-enable" };
                                if secondary_button(ui, lbl, !os_busy).clicked() {
                                    st.trigger_os_debounce_change(ui.ctx().clone(), false);
                                }
                            } else {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("Dismiss").size(11.0).color(TEXT_SECONDARY),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    st.os_debounce_dismissed = true;
                                }
                                let lbl = if os_busy { "Authorizing…" } else { "Disable OS Debounce" };
                                if primary_button(ui, lbl, !os_busy).clicked() {
                                    st.trigger_os_debounce_change(ui.ctx().clone(), true);
                                }
                            }
                        });
                    });
                    if let Some(err) = &st.os_debounce_err {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(err).size(11.0).color(ACCENT_RED));
                    }
                });
        }
    });

    ui.add_space(14.0);

    // Full-Width Live Hall Oscilloscope
    card(ui, |ui| {
        let running = st.scope_running.load(Ordering::Relaxed);
        let (l_vec, r_vec, markers_vec, now_s, ls, rs) = if let Ok(b) = st.scope_buf.lock() {
            (
                b.l_travel.iter().copied().collect::<Vec<_>>(),
                b.r_travel.iter().copied().collect::<Vec<_>>(),
                b.markers.iter().copied().collect::<Vec<_>>(),
                b.t0.elapsed().as_secs_f64(),
                b.latest_l_state,
                b.latest_r_state,
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new(), 0.0, 0, 0)
        };

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Live Sensor").size(15.0).strong().color(TEXT_PRIMARY));
            let (lt, lb, ltc) = state_label(ls);
            let (rt, rb, rtc) = state_label(rs);
            status_pill(ui, &format!("L · {lt}"), lb, ltc);
            status_pill(ui, &format!("R · {rt}"), rb, rtc);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_button(ui, if running { "Pause" } else { "Start Scope" }, true).clicked() {
                    if running {
                        st.stop_scope();
                    } else {
                        st.ensure_scope_started();
                    }
                }
                if secondary_button(ui, "Test Sounds", true)
                    .on_hover_text("Plays all 3 cues: Blocked LMB (340 Hz) → Blocked RMB (195 Hz) → Optical Fallback (rising chime).")
                    .clicked()
                {
                    worker.send(HidCmd::TestBuzzer);
                }
                if mini_toggle(ui, &mut st.block_buzzer, "Sound Alerts") {
                    worker.send(HidCmd::SetBlockBuzzer(st.block_buzzer));
                }
            });
        });
        ui.add_space(10.0);
        let w = ui.available_width().max(260.0);
        draw_hall_scope(
            ui,
            Vec2::new(w, 155.0),
            &l_vec,
            &r_vec,
            &markers_vec,
            now_s,
            2.5,
            st.draft.effective_actuation_mm(snap.live.lmb_actuation_mm),
            st.draft.effective_actuation_mm(snap.live.rmb_actuation_mm),
            snap.cps_live,
            snap.cps_peak,
        );
        // Only repaint while focused so Wayland/Hyprland hidden workspaces never stall!
        if window_focused {
            if running {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(20));
            } else if st.block_buzzer {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(180));
            }
        }
    });

    // Only reveal Calibration & Fine Tuning when Custom mode is selected (keeps Recommended ultra-clean!)
    if st.preset == CiPresetChoice::Custom {
    ui.add_space(14.0);

    // Bottom 2-Column Split: Calibrate | Customize
    ui.columns(2, |cols| {
        // Left: Visual Calibrator
        card(&mut cols[0], |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Calibrate").size(15.0).strong().color(TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    segmented_control(ui, &mut st.cal_left_button, &[(true, "Left"), (false, "Right")]);
                });
            });
            ui.add_space(8.0);

            if let Some(end_t) = st.cal_step_end {
                let rem = end_t.saturating_duration_since(Instant::now()).as_secs_f32();
                status_pill(ui, &format!("Recording {:?} · {:.1}s", st.cal_step, rem), ACCENT_RED, ACCENT_RED);
            } else {
                let (btn_txt, caption, dur_s) = match st.cal_step {
                    CalStep::Idle | CalStep::Done => ("Start Guided Test", "Step 1 of 4 · Hands off mouse (2s)", 2.0f32),
                    CalStep::Baseline => ("Record Baseline", "Hands off mouse (2s)", 2.0),
                    CalStep::NormalClicks => ("Record Normal Clicks", "Step 2 of 4 · ~8 comfortable clicks (6s)", 6.0),
                    CalStep::SilentClicks => ("Record Silent Taps", "Step 3 of 4 · Light taps, no tactile click (6s)", 6.0),
                    CalStep::HeavyRestSlam => ("Record Rest & Slam", "Step 4 of 4 · Heavy rest, shift, lift-slam (6s)", 6.0),
                };
                ui.horizontal(|ui| {
                    if primary_button(ui, btn_txt, true).clicked() {
                        st.ensure_scope_started();
                        if matches!(st.cal_step, CalStep::Idle | CalStep::Done) {
                            st.cal_events.clear();
                            st.cal_eval = None;
                            st.cal_step = CalStep::Baseline;
                        }
                        if let Ok(mut b) = st.scope_buf.lock() {
                            b.rec_pts.clear();
                            b.record_left = st.cal_left_button;
                            b.rec_start = Some(Instant::now());
                            b.recording = true;
                        }
                        st.cal_step_end = Some(Instant::now() + std::time::Duration::from_secs_f32(dur_s));
                    }
                    ui.label(egui::RichText::new(caption).size(12.0).color(TEXT_SECONDARY));
                });
            }

            if st.cal_events.is_empty() {
                ui.add_space(10.0);
                let step_idx = match st.cal_step {
                    CalStep::Idle => 0,
                    CalStep::Baseline => 1,
                    CalStep::NormalClicks => 2,
                    CalStep::SilentClicks => 3,
                    CalStep::HeavyRestSlam => 4,
                    CalStep::Done => 5,
                };
                egui::Frame::new()
                    .fill(BG_WELL)
                    .stroke(egui::Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let steps = [
                            (1, "Baseline", "2s idle rest"),
                            (2, "Normal", "Comfortable clicks"),
                            (3, "Silent", "Hair-trigger taps"),
                            (4, "Rest & Slam", "Accidental taps & lifts"),
                        ];
                        for (idx, title, hint) in steps {
                            let done = step_idx > idx;
                            let active = step_idx == idx;
                            let dot_col = if done {
                                ACCENT_GREEN
                            } else if active {
                                ACCENT_BLUE
                            } else {
                                TEXT_TERTIARY
                            };
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.2, dot_col);
                                ui.label(
                                    egui::RichText::new(title)
                                        .size(12.0)
                                        .strong()
                                        .color(if active || done { TEXT_PRIMARY } else { TEXT_SECONDARY }),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(egui::RichText::new(hint).size(11.0).color(TEXT_TERTIARY));
                                });
                            });
                        }
                    });
            } else {
                ui.add_space(10.0);
                if let Some(ev) = st.cal_eval.clone() {
                    ui.horizontal(|ui| {
                        status_pill(
                            ui,
                            &format!("Int {}/{} · Acc {}/{} blk", ev.int_passed, ev.int_total, ev.acc_blocked, ev.acc_total),
                            ACCENT_GREEN,
                            ACCENT_GREEN_TEXT,
                        );
                        if primary_button(ui, "Apply Fit", true).clicked() {
                            st.draft = ev.config;
                            st.preset = CiPresetChoice::Custom;
                            worker.send(HidCmd::SetClickIntent(st.draft));
                        }
                    });
                }
                ui.add_space(8.0);
                let w = ui.available_width().max(220.0);
                draw_ci_cal_scatter(
                    ui,
                    Vec2::new(w, 135.0),
                    &st.cal_events,
                    st.draft.vel_thresh_mv_s,
                    0.0,
                );
            }
        });

        // Right: Fine Tuning (Auto-Applies Live to RAM, Plain-English Controls)
        card(&mut cols[1], |ui| {
            let mut changed = false;
            let mut push_now = false;

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Tuning").size(15.0).strong().color(TEXT_PRIMARY));
                let synced = snap
                    .ci_status
                    .as_ref()
                    .map(|c| c.config == st.draft)
                    .unwrap_or(false);
                if snap.ci_status.is_some() && (!synced || st.dirty_sync) {
                    status_pill(ui, "Syncing…", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                }
            });
            ui.add_space(6.0);

            let mut opt_fb = st.draft.rt_gate_repress != 0;
            if mini_toggle(ui, &mut opt_fb, "Optical Fallback & Instant Release") {
                st.draft.rt_gate_repress = if opt_fb { 1 } else { 0 };
                changed = true;
                push_now = true;
            }
            ui.label(
                egui::RichText::new("Physical optical switch always fires blocked clicks and releases immediately so fingers never stick.")
                    .size(11.0)
                    .color(TEXT_TERTIARY),
            );
            ui.add_space(8.0);

            let mut use_custom_act = st.draft.act_override_01 > 0;
            if mini_toggle(ui, &mut use_custom_act, "Custom Actuation Point (SUPERSNIPE)") {
                st.draft.act_override_01 = if use_custom_act {
                    if st.draft.vel_thresh_mv_s
                        == ClickIntentConfig::preset_recommended().vel_thresh_mv_s
                    {
                        st.draft.vel_thresh_mv_s = ClickIntentConfig::SUPERSNIPE_VEL_THRESH_MV_S;
                    }
                    ClickIntentConfig::SUPERSNIPE_ACT_01
                } else {
                    if st.draft.vel_thresh_mv_s == ClickIntentConfig::SUPERSNIPE_VEL_THRESH_MV_S {
                        st.draft.vel_thresh_mv_s =
                            ClickIntentConfig::preset_recommended().vel_thresh_mv_s;
                    }
                    0
                };
                if use_custom_act {
                    let pt = ui
                        .ctx()
                        .pointer_interact_pos()
                        .unwrap_or_else(|| ui.cursor().min);
                    fx.trigger_supersnipe(pt, None);
                }
                changed = true;
                push_now = true;
            }
            if st.draft.act_override_01 > 0 {
                let mut act_mm = (st.draft.act_override_01 as f32 / 100.0).clamp(0.01, 0.10);
                let r_act = ui.add(
                    egui::Slider::new(&mut act_mm, 0.01..=0.10)
                        .step_by(0.01)
                        .fixed_decimals(2)
                        .text("Actuation Point (mm)"),
                );
                if r_act.changed() {
                    st.draft.act_override_01 = (act_mm * 100.0).round().clamp(1.0, 10.0) as u8;
                    changed = true;
                }
                if r_act.drag_stopped() || r_act.lost_focus() {
                    push_now = true;
                }
                ui.label(
                    egui::RichText::new(format!(
                        "Overrides firmware trigger depth ({:.0}% of Setting 1) — Keychron Launcher settings stay untouched.",
                        (st.draft.act_override_01 as f32 / 10.0) * 100.0,
                    ))
                    .size(11.0)
                    .color(TEXT_TERTIARY),
                );
            } else {
                ui.label(
                    egui::RichText::new(format!(
                        "Using Keychron Launcher actuation ({:.2} mm). Enable to dial 0.01–0.10 mm (default 0.02 mm = 20% of Setting 1).",
                        snap.live.lmb_actuation_mm.max(0.10),
                    ))
                    .size(11.0)
                    .color(TEXT_TERTIARY),
                );
            }
            ui.add_space(8.0);

            let mut vmin = st.draft.vel_thresh_mv_s;
            let r1 = ui.add(egui::Slider::new(&mut vmin, 0..=6000).text("Min Click Speed (mV/s)"));
            if r1.changed() {
                st.draft.vel_thresh_mv_s = vmin;
                changed = true;
            }
            if r1.drag_stopped() || r1.lost_focus() {
                push_now = true;
            }
            ui.label(
                egui::RichText::new("Slower than this = resting finger → waits for physical optical click.")
                    .size(11.0)
                    .color(TEXT_TERTIARY),
            );
            ui.add_space(8.0);

            let mut win_ms = st.draft.window_us as f32 / 1000.0;
            let eff_act_mm = if st.draft.act_override_01 > 0 {
                st.draft.act_override_01 as f32 / 100.0
            } else {
                snap.live.lmb_actuation_mm.max(0.10)
            };
            let auto_ms = auto_speed_window_ms(eff_act_mm, st.draft.vel_thresh_mv_s);

            ui.horizontal(|ui| {
                if mini_toggle(ui, &mut st.auto_speed_window, "Auto Speed Window") {
                    if st.auto_speed_window {
                        st.draft.window_us = (auto_ms * 1000.0).round() as u16;
                        changed = true;
                        push_now = true;
                    }
                }
                if st.auto_speed_window {
                    status_pill(
                        ui,
                        &format!("{auto_ms:.1} ms"),
                        ACCENT_BLUE,
                        ACCENT_BLUE_TEXT,
                    );
                }
            });

            if st.auto_speed_window {
                let target_us = (auto_ms * 1000.0).round() as u16;
                if st.draft.window_us != target_us {
                    st.draft.window_us = target_us;
                    changed = true;
                }
                let imp_mv = (st.draft.vel_thresh_mv_s.max(0) as f32) * (auto_ms / 1000.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Automatically scales window for {:.2} mm (~{imp_mv:.0} mV impulse gate to block noise & finger tremors).",
                        eff_act_mm
                    ))
                    .size(11.0)
                    .color(TEXT_TERTIARY),
                );
            } else {
                let r2 = ui.add(
                    egui::Slider::new(&mut win_ms, 2.0..=24.0)
                        .step_by(0.5)
                        .fixed_decimals(1)
                        .text("Speed Window (ms)"),
                );
                if r2.changed() {
                    st.draft.window_us = (win_ms * 1000.0).round() as u16;
                    changed = true;
                }
                if r2.drag_stopped() || r2.lost_focus() {
                    push_now = true;
                }
                ui.label(
                    egui::RichText::new("Longer windows require a bigger plunge (fewer ghost clicks); shorter windows are looser.")
                        .size(11.0)
                        .color(TEXT_TERTIARY),
                );
            }

            // Live noise & tremor health check
            let health = check_window_health(eff_act_mm, st.draft.vel_thresh_mv_s, st.draft.window_us);
            if !st.auto_speed_window && (health.ghost_risk || health.very_long) {
                ui.add_space(8.0);
                let (tint, stroke_col, pill_txt, pill_tc) = if health.ghost_risk {
                    (
                        egui::Color32::from_rgba_unmultiplied(245, 158, 11, 22),
                        ACCENT_AMBER,
                        "Ghost-Click Risk",
                        ACCENT_AMBER_TEXT,
                    )
                } else {
                    (
                        egui::Color32::from_rgba_unmultiplied(10, 132, 255, 20),
                        ACCENT_BLUE,
                        "Long Window",
                        ACCENT_BLUE_TEXT,
                    )
                };
                egui::Frame::new()
                    .fill(tint)
                    .stroke(egui::Stroke::new(1.0_f32, stroke_col))
                    .corner_radius(9.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            status_pill(ui, pill_txt, stroke_col, pill_tc);
                            if health.ghost_risk {
                                let fix_lbl = format!("Use Auto ({:.1} ms)", health.auto_window_ms);
                                if secondary_button(ui, &fix_lbl, true).clicked() {
                                    st.auto_speed_window = true;
                                    st.draft.window_us = (health.auto_window_ms * 1000.0).round() as u16;
                                    changed = true;
                                    push_now = true;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        let msg = if health.ghost_risk {
                            format!(
                                "A {:.1} ms window at {} mV/s only requires a {:.1} mV raw drop — close to raw ADC noise (~12–16 mV p-p) and resting tremors at {:.2} mm (recommended ≥ {:.0} mV / {:.1} ms).",
                                st.draft.window_us as f32 / 1000.0,
                                st.draft.vel_thresh_mv_s,
                                health.req_impulse_mv,
                                eff_act_mm,
                                health.min_safe_impulse_mv,
                                health.auto_window_ms,
                            )
                        } else {
                            format!(
                                "{:.1} ms requires a {:.0} mV plunge to fire on Hall — fast clicks will still trigger early, while softer presses will fall back to Optical.",
                                st.draft.window_us as f32 / 1000.0,
                                health.req_impulse_mv,
                            )
                        };
                        ui.label(egui::RichText::new(msg).size(11.0).color(TEXT_PRIMARY));
                    });
            }

            if changed {
                st.preset = CiPresetChoice::Custom;
                st.dirty_sync = true;
                if !st.cal_events.is_empty() {
                    st.cal_eval = Some(evaluate_ci_config(st.draft, &st.cal_events));
                }
            }

            // Auto-push immediately on toggle/release, or gently throttled (120 ms) while dragging
            let throttle_ready = st
                .last_auto_sync
                .map(|t| t.elapsed().as_millis() >= 120)
                .unwrap_or(true);
            if st.dirty_sync && (push_now || throttle_ready) {
                st.dirty_sync = false;
                st.last_auto_sync = Some(Instant::now());
                worker.send(HidCmd::SetClickIntent(st.draft));
            }

            // Linux libinput OS debounce control (always reachable in Custom Tuning to disable/restore)
            if st.os_debounce != LibinputDebounceState::NotApplicable {
                ui.add_space(10.0);
                let os_busy = st.os_debounce_rx.is_some();
                let is_disabled = matches!(
                    st.os_debounce,
                    LibinputDebounceState::Disabled | LibinputDebounceState::DisabledPendingReplug
                );
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Linux libinput Debounce")
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    if is_disabled {
                        status_pill(ui, "Off (Quirk Installed)", ACCENT_GREEN, ACCENT_GREEN_TEXT);
                    } else {
                        status_pill(ui, "Active (12–25 ms)", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if os_busy {
                            "Authorizing…"
                        } else if is_disabled {
                            "Restore"
                        } else {
                            "Disable"
                        };
                        if secondary_button(ui, lbl, !os_busy).clicked() {
                            st.trigger_os_debounce_change(ui.ctx().clone(), !is_disabled);
                        }
                    });
                });
                if let Some(err) = &st.os_debounce_err {
                    ui.label(egui::RichText::new(err).size(11.0).color(ACCENT_RED));
                }
            }
        });
    });
    } // end Custom-only Calibration & Tuning

    ui.add_space(14.0);

    // Live Click & Suppression Log Card (with persistent Flagged list + hover-freeze so rows never shift under your cursor)
    card(ui, |ui| {
        let flagged_cnt = snap.flagged_log.len();
        let mut filter_changed = false;
        let mut clear_clicked = false;
        let pointer_in_log = st
            .log_list_rect
            .zip(ui.ctx().pointer_latest_pos())
            .map(|(r, p)| r.expand(8.0).contains(p))
            .unwrap_or(false);

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Click Log").size(14.5).strong().color(TEXT_PRIMARY));
            filter_changed = segmented_control(
                ui,
                &mut st.log_filter,
                &[
                    (LogFilter::All, "All"),
                    (LogFilter::Blocked, "Blocked"),
                    (LogFilter::Passed, "Passed"),
                    (LogFilter::Flagged, "Flagged"),
                ],
            );
            if flagged_cnt > 0 {
                status_pill(
                    ui,
                    &format!("{flagged_cnt} flagged"),
                    ACCENT_RED,
                    ACCENT_RED,
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let is_flagged_tab = st.log_filter == LogFilter::Flagged;
                let clear_lbl = if is_flagged_tab { "Clear Flagged" } else { "Clear" };
                let clear_enabled = if is_flagged_tab {
                    !snap.flagged_log.is_empty()
                } else {
                    !snap.click_log.is_empty()
                };
                if secondary_button(ui, clear_lbl, clear_enabled).clicked() {
                    clear_clicked = true;
                    worker.send(if is_flagged_tab {
                        HidCmd::ClearFlaggedLog
                    } else {
                        HidCmd::ClearBlockLog
                    });
                }
            });
        });
        ui.add_space(8.0);

        if filter_changed || clear_clicked || !pointer_in_log {
            st.frozen_log_ids = None;
        }

        let live_entries: Vec<&crate::hid::worker::ClickLogEntry> = match st.log_filter {
            LogFilter::Flagged => snap.flagged_log.iter().rev().take(60).collect(),
            _ => snap
                .click_log
                .iter()
                .rev()
                .filter(|e| match st.log_filter {
                    LogFilter::All => true,
                    LogFilter::Blocked => !e.passed,
                    LogFilter::Passed => e.passed,
                    LogFilter::Flagged => unreachable!(),
                })
                .take(14)
                .collect(),
        };

        if pointer_in_log && st.frozen_log_ids.is_none() && !live_entries.is_empty() {
            st.frozen_log_ids = Some(live_entries.iter().map(|e| e.id).collect());
        }

        let filtered: Vec<&crate::hid::worker::ClickLogEntry> = if let Some(ids) = &st.frozen_log_ids {
            ids.iter()
                .filter_map(|&id| {
                    snap.click_log
                        .iter()
                        .find(|e| e.id == id)
                        .or_else(|| snap.flagged_log.iter().find(|e| e.id == id))
                })
                .collect()
        } else {
            live_entries
        };

        if filtered.is_empty() {
            st.log_list_rect = None;
            ui.label(
                egui::RichText::new(if st.log_filter == LogFilter::Flagged {
                    "No flagged clicks yet. Hover any click in All/Blocked/Passed and mark it to keep it pinned here."
                } else {
                    "No matching click events yet. Click normally or trigger a block, then use Flag to mark unintended clicks or false blocks."
                })
                .size(12.0)
                .color(TEXT_TERTIARY),
            );
        } else {
            let frame_resp = egui::Frame::new()
                .fill(BG_WELL)
                .stroke(egui::Stroke::new(1.0_f32, BORDER_HAIRLINE))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let max_h = if st.log_filter == LogFilter::Flagged { 260.0 } else { 360.0 };
                    egui::ScrollArea::vertical()
                        .id_salt("hall_strike_click_log_scroll")
                        .max_height(max_h)
                        .show(ui, |ui| {
                            for entry in filtered {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(&entry.timestamp)
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT_TERTIARY),
                                    );
                                    let btn_col = if entry.button == "LMB" {
                                        ACCENT_BLUE_TEXT
                                    } else {
                                        ACCENT_PURPLE_TEXT
                                    };
                                    ui.label(
                                        egui::RichText::new(entry.button)
                                            .monospace()
                                            .size(11.5)
                                            .strong()
                                            .color(btn_col),
                                    );
                                    if entry.passed {
                                        status_pill(ui, "PASSED", ACCENT_GREEN, ACCENT_GREEN_TEXT);
                                    } else {
                                        status_pill(ui, "BLOCKED", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                                    }
                                    let vel_txt = match entry.vel_mv_s {
                                        Some(v) => format!("{v:+6} mV/s"),
                                        None if entry.passed => format!(">={:4} mV/s", entry.v_min),
                                        None => format!(" <{:4} mV/s", entry.v_min),
                                    };
                                    ui.label(
                                        egui::RichText::new(vel_txt)
                                            .monospace()
                                            .size(11.5)
                                            .color(if entry.vel_mv_s.is_some() {
                                                TEXT_PRIMARY
                                            } else {
                                                TEXT_SECONDARY
                                            }),
                                    );
                                    ui.label(
                                        egui::RichText::new(&entry.reason)
                                            .size(11.5)
                                            .color(if entry.passed {
                                                if entry.reason.contains("faster than optical") {
                                                    ACCENT_GREEN_TEXT
                                                } else {
                                                    TEXT_SECONDARY
                                                }
                                            } else {
                                                ACCENT_AMBER_TEXT
                                            }),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let flag_lbl = if entry.flagged {
                                            "Flagged"
                                        } else if entry.passed {
                                            "Flag Unintended"
                                        } else {
                                            "Flag False Block"
                                        };
                                        let btn = egui::Button::new(
                                            egui::RichText::new(flag_lbl).size(11.0).color(if entry.flagged {
                                                egui::Color32::WHITE
                                            } else {
                                                TEXT_SECONDARY
                                            }),
                                        )
                                        .fill(if entry.flagged {
                                            ACCENT_RED
                                        } else {
                                            egui::Color32::from_rgb(28, 32, 43)
                                        })
                                        .stroke(egui::Stroke::new(1.0_f32, BORDER_HAIRLINE))
                                        .corner_radius(6.0)
                                        .min_size(Vec2::new(0.0, 22.0));
                                        if ui.add(btn).clicked() {
                                            worker.send(HidCmd::FlagLogEntry(entry.id));
                                        }
                                    });
                                });
                                ui.add_space(2.0);
                            }
                        });
                });
            st.log_list_rect = Some(frame_resp.response.rect);
        }
    });
    if window_focused {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
}
