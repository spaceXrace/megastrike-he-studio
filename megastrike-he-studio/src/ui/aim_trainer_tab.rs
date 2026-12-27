//! Polar Aim Directional Sensitivity & Native 3D FPS Aim Trainer Tab.

use crate::config::AppConfig;
use crate::hid::{HidCmd, HidSnapshot, HidWorker, PureVectorConfig};
use crate::math::games::GamePreset;
use crate::math::purevector::{
    AimSession, DIR16_NAMES, FitOptions, FlickTrial, PureVectorFit, TrackTrial,
    compose_iterative_refinement, fit_purevector, fit_to_fw_config, split_half_repeatability,
};
use crate::ui::charts::{draw_bias_bar_chart, draw_live_pv_polar, draw_polar_chart};
use crate::ui::theme::{
    ACCENT_AMBER, ACCENT_AMBER_TEXT, ACCENT_BLUE, ACCENT_BLUE_TEXT, ACCENT_GREEN,
    ACCENT_GREEN_TEXT, ACCENT_RED, BG_WELL, BORDER_HAIRLINE, TEXT_PRIMARY, TEXT_SECONDARY,
    TEXT_TERTIARY, alpen_font, card, metric_tile, mini_toggle, primary_button, secondary_button,
    segmented_control, status_pill, toggle_switch,
};
use egui::{Align2, Color32, CursorGrab, FontId, Pos2, Rect, Sense, Stroke, Vec2, ViewportCommand};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolarMode {
    LongTermBenchmark,
    QuickCalibration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongTermView {
    Baseline,
    BlindAB,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareView {
    Round2,
    Final,
    BlindAB,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LongTermRun {
    pub id: u64,
    pub timestamp: String,
    pub day: String,
    pub dpi: u16,
    pub cm360: f64,
    pub flick_trials: Vec<FlickTrial>,
    #[serde(default)]
    pub track_trials: Vec<TrackTrial>,
    pub med_ttk_ms: f64,
    pub angle_spread_pct: f64,
    pub one_motion_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LongTermStore {
    pub runs: Vec<LongTermRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedPolarSession {
    saved_at: String,
    baseline_fit: Option<PureVectorFit>,
    round2_fit: Option<PureVectorFit>,
    final_fit: Option<PureVectorFit>,
    #[serde(default)]
    ab_off_fit: Option<PureVectorFit>,
    #[serde(default)]
    ab_on_fit: Option<PureVectorFit>,
    #[serde(default)]
    ab_order_text: String,
    draft_pv: PureVectorConfig,
}

#[derive(Debug, Clone, Serialize)]
struct HistoryRecord<'a> {
    saved_at: String,
    kind: &'a str,
    dpi: u16,
    cm360: f64,
    ab_order: Option<&'a str>,
    fit: Option<&'a PureVectorFit>,
    ab_off: Option<&'a PureVectorFit>,
    ab_on: Option<&'a PureVectorFit>,
    gain_q15: [u16; 16],
}

fn polar_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("megastrike-he-studio")
}

fn polar_session_path() -> PathBuf {
    polar_data_dir().join("polar_aim_latest.json")
}

fn polar_long_term_path() -> PathBuf {
    polar_data_dir().join("polar_long_term.json")
}

fn polar_history_path() -> PathBuf {
    polar_data_dir().join("polar_aim_history.jsonl")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainerMode {
    Dashboard,
    Playing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPurpose {
    LongTermBaseline,
    BaselineCal,
    Warmup1,
    Round2Residual,
    Warmup2,
    FinalCompare,
    BlindAB,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayStage {
    RecenterPause,
    FlickAnchor,
    FlickTarget,
    TrackAnchor,
    TrackActive,
}

#[derive(Debug, Clone)]
struct FlickSpec {
    dir_idx: usize,
    angle_deg: f64,
    dist_deg: f64,
    radius_deg: f64,
}

#[derive(Debug, Clone)]
struct TrackSpec {
    dir_idx: usize,
    angle_deg: f64,
    speed_deg_s: f64,
    dur_ms: f64,
    radius_deg: f64,
    require_anchor: bool,
}

pub struct AimTrainerState {
    pub polar_mode: PolarMode,
    pub dpi: u16,
    pub game: GamePreset,
    pub in_game_sens: f64,
    pub fov_deg: f64,
    pub reps_per_amp: usize,
    pub include_tracking: bool,
    pub selected_step: RunPurpose,

    pub fit_opts: FitOptions,
    pub include_rotation: bool,
    pub round2_damping: f64,
    pub draft_pv: PureVectorConfig,

    // Long-Term Benchmark (multi-day pooled baseline, Polar Aim OFF)
    pub long_term_store: LongTermStore,
    pub long_term_fit: Option<PureVectorFit>,
    pub long_term_repeatability: Option<f64>,
    pub lt_view: LongTermView,
    pub lt_confirm_clear: bool,

    // Quick Calibration (single-session pipeline)
    pub baseline_session: Option<AimSession>,
    pub baseline_fit: Option<PureVectorFit>,
    pub round1_q15: Option<[u16; 16]>,
    pub round2_fit: Option<PureVectorFit>,
    pub final_fit: Option<PureVectorFit>,
    pub ab_off_fit: Option<PureVectorFit>,
    pub ab_on_fit: Option<PureVectorFit>,
    pub ab_order_text: String,
    pub compare_view: CompareView,
    pub show_gain_overlay: bool,

    pub mode: TrainerMode,
    pub run_purpose: RunPurpose,
    pub run_has_custom_fw: bool,
    pub pointer_locked: bool,
    pub cam_yaw: f64,
    pub cam_pitch: f64,
    stage: PlayStage,
    anchor_dwell_start: Option<Instant>,
    set_size: usize,
    flicks_in_set: usize,
    ab_schedule: [bool; 4],
    ab_burst_idx: usize,
    ab_on_flicks: Vec<FlickTrial>,
    ab_off_flicks: Vec<FlickTrial>,
    flick_queue: Vec<FlickSpec>,
    track_queue: Vec<TrackSpec>,
    cur_flick: Option<(FlickSpec, f64, f64, Instant, Vec<[f64; 3]>, u32)>,
    cur_track: Option<(TrackSpec, f64, f64, Instant, Vec<[f64; 5]>)>,
    rec_flicks: Vec<FlickTrial>,
    rec_tracks: Vec<TrackTrial>,
    rng_state: u64,
    last_click_flash: Option<Instant>,
    pub last_ttk_text: String,
    pub status_msg: String,
}

impl Default for AimTrainerState {
    fn default() -> Self {
        let cfg = AppConfig::load();
        let game = GamePreset::ALL
            .iter()
            .copied()
            .find(|g| g.name() == cfg.game_name)
            .unwrap_or(GamePreset::Valorant);
        let mut st = Self {
            polar_mode: PolarMode::LongTermBenchmark,
            dpi: if cfg.manual_dpi >= 50 { cfg.manual_dpi } else { 1600 },
            game,
            in_game_sens: if cfg.in_game_sens > 0.001 { cfg.in_game_sens } else { game.default_sens() },
            fov_deg: if (60.0..=130.0).contains(&cfg.fov_deg) { cfg.fov_deg } else { game.default_fov() },
            reps_per_amp: 3,
            include_tracking: false,
            selected_step: RunPurpose::BaselineCal,
            fit_opts: FitOptions::default(),
            include_rotation: false,
            round2_damping: 0.65,
            draft_pv: PureVectorConfig::default(),
            long_term_store: LongTermStore::default(),
            long_term_fit: None,
            long_term_repeatability: None,
            lt_view: LongTermView::Baseline,
            lt_confirm_clear: false,
            baseline_session: None,
            baseline_fit: None,
            round1_q15: None,
            round2_fit: None,
            final_fit: None,
            ab_off_fit: None,
            ab_on_fit: None,
            ab_order_text: String::new(),
            compare_view: CompareView::Final,
            show_gain_overlay: true,
            mode: TrainerMode::Dashboard,
            run_purpose: RunPurpose::LongTermBaseline,
            run_has_custom_fw: false,
            pointer_locked: false,
            cam_yaw: 0.0,
            cam_pitch: 0.0,
            stage: PlayStage::FlickAnchor,
            anchor_dwell_start: None,
            set_size: 8,
            flicks_in_set: 0,
            ab_schedule: [false, true, true, false],
            ab_burst_idx: 0,
            ab_on_flicks: Vec::new(),
            ab_off_flicks: Vec::new(),
            flick_queue: Vec::new(),
            track_queue: Vec::new(),
            cur_flick: None,
            cur_track: None,
            rec_flicks: Vec::new(),
            rec_tracks: Vec::new(),
            rng_state: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64 ^ 0x9E37_79B9_7F4A_7C15)
                .unwrap_or(0x9E37_79B9_7F4A_7C15),
            last_click_flash: None,
            last_ttk_text: String::new(),
            status_msg: String::new(),
        };
        if let Ok(raw) = std::fs::read_to_string(polar_session_path()) {
            if let Ok(saved) = serde_json::from_str::<SavedPolarSession>(&raw) {
                st.baseline_fit = saved.baseline_fit;
                st.round2_fit = saved.round2_fit;
                st.final_fit = saved.final_fit;
                st.ab_off_fit = saved.ab_off_fit;
                st.ab_on_fit = saved.ab_on_fit;
                st.ab_order_text = saved.ab_order_text;
                st.draft_pv = saved.draft_pv;
                if st.ab_on_fit.is_some() && st.ab_off_fit.is_some() {
                    st.compare_view = CompareView::BlindAB;
                } else if st.final_fit.is_some() {
                    st.compare_view = CompareView::Final;
                } else if st.round2_fit.is_some() {
                    st.compare_view = CompareView::Round2;
                }
            }
        }
        if let Ok(raw) = std::fs::read_to_string(polar_long_term_path()) {
            if let Ok(store) = serde_json::from_str::<LongTermStore>(&raw) {
                st.long_term_store = store;
                st.recompute_long_term(false);
            }
        }
        st
    }
}

impl AimTrainerState {
    fn save_long_term_to_disk(&self) {
        let path = polar_long_term_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.long_term_store) {
            let _ = std::fs::write(&path, json);
        }
    }

    pub fn long_term_distinct_days(&self) -> usize {
        let days: HashSet<&str> = self.long_term_store.runs.iter().map(|r| r.day.as_str()).collect();
        days.len()
    }

    pub fn recompute_long_term(&mut self, update_draft_curve: bool) {
        if self.long_term_store.runs.is_empty() {
            self.long_term_fit = None;
            self.long_term_repeatability = None;
            return;
        }
        let mut pooled = AimSession {
            label: "LongTermBaseline".into(),
            dpi: self.dpi,
            cm360: self.current_cm360(),
            purevector_was_on: false,
            flick_trials: Vec::new(),
            track_trials: Vec::new(),
        };
        let mut per_run_sessions = Vec::with_capacity(self.long_term_store.runs.len());
        for r in &self.long_term_store.runs {
            pooled.flick_trials.extend(r.flick_trials.iter().cloned());
            pooled.track_trials.extend(r.track_trials.iter().cloned());
            per_run_sessions.push(AimSession {
                label: r.timestamp.clone(),
                dpi: r.dpi,
                cm360: r.cm360,
                purevector_was_on: false,
                flick_trials: r.flick_trials.clone(),
                track_trials: r.track_trials.clone(),
            });
        }
        let fit = fit_purevector(&pooled, self.fit_opts);
        self.long_term_repeatability = split_half_repeatability(&per_run_sessions, self.fit_opts);
        if update_draft_curve {
            let was_en = self.draft_pv.enabled;
            let mut fw_cfg = fit_to_fw_config(&fit, self.include_rotation);
            fw_cfg.enabled = was_en;
            self.draft_pv = fw_cfg;
        }
        self.long_term_fit = Some(fit);
    }
    fn save_session_to_disk(&self) {
        let path = polar_session_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let saved = SavedPolarSession {
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            baseline_fit: self.baseline_fit.clone(),
            round2_fit: self.round2_fit.clone(),
            final_fit: self.final_fit.clone(),
            ab_off_fit: self.ab_off_fit.clone(),
            ab_on_fit: self.ab_on_fit.clone(),
            ab_order_text: self.ab_order_text.clone(),
            draft_pv: self.draft_pv,
        };
        if let Ok(json) = serde_json::to_string_pretty(&saved) {
            let _ = std::fs::write(&path, json);
        }
    }

    fn append_history(
        &self,
        kind: &str,
        fit: Option<&PureVectorFit>,
        ab_off: Option<&PureVectorFit>,
        ab_on: Option<&PureVectorFit>,
        ab_order: Option<&str>,
    ) {
        let path = polar_history_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let rec = HistoryRecord {
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind,
            dpi: self.dpi,
            cm360: self.current_cm360(),
            ab_order,
            fit,
            ab_off,
            ab_on,
            gain_q15: self.draft_pv.gain_q15,
        };
        if let Ok(line) = serde_json::to_string(&rec) {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    fn build_ab_flick_queue(&mut self) -> Vec<FlickSpec> {
        // 4 matched 8-target bursts (32 targets total = 16 ON + 16 OFF in counterbalanced ABBA order).
        // Burst 0 & 1 use identical (dir, dist) pairs; Burst 2 & 3 use identical (dir, dist) pairs
        // so ON and OFF face 100% matched targets with warmup & fatigue canceled out!
        let make_pair_bursts = |st: &mut Self, amp: f64, dir_offset: usize| -> (Vec<FlickSpec>, Vec<FlickSpec>) {
            let mut b1 = Vec::with_capacity(8);
            for k in 0..8 {
                let d = (k * 2 + dir_offset) % 16;
                let jitter = (st.next_rand_f64() - 0.5) * 1.2;
                b1.push(FlickSpec {
                    dir_idx: d,
                    angle_deg: d as f64 * 22.5,
                    dist_deg: amp + jitter,
                    radius_deg: 1.05,
                });
            }
            let mut b2 = b1.clone();
            st.shuffle(&mut b1);
            st.shuffle(&mut b2);
            (b1, b2)
        };
        let (b0, b1) = make_pair_bursts(self, 10.5, 0);
        let (b2, b3) = make_pair_bursts(self, 14.0, 0);
        let mut out = Vec::with_capacity(32);
        out.extend(b0);
        out.extend(b1);
        out.extend(b2);
        out.extend(b3);
        out
    }
    fn next_rand_f64(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = (self.next_rand_f64() * (i + 1) as f64) as usize;
            slice.swap(i, j.min(i));
        }
    }

    pub fn current_cm360(&self) -> f64 {
        self.game.cm_per_360(self.dpi as f64, self.in_game_sens)
    }

    pub fn current_deg_per_count(&self) -> f64 {
        self.game.deg_per_count(self.dpi as f64, self.in_game_sens)
    }

    fn build_flick_queue(&mut self, reps: usize, start_offset: usize) -> Vec<FlickSpec> {
        // Short, realistic 8-direction bursts (E, NE, N, NW, W, SW, S, SE) with automatic
        // mouse re-center pauses between every set of 8 targets!
        // reps=1 -> 8 flicks (1 quick Warmup burst), reps=2 -> 16 (2x8), reps=3 -> 24 (3x8), reps=4 -> 32 (4x8).
        let amp_sets: &[f64] = match reps {
            1 => &[12.0],
            2 => &[9.5, 14.5],
            3 => &[9.0, 12.5, 16.0],
            _ => &[8.5, 11.5, 14.0, 16.5],
        };
        let mut out = Vec::with_capacity(8 * amp_sets.len());
        for (set_idx, &amp) in amp_sets.iter().enumerate() {
            let mut batch = Vec::with_capacity(8);
            // Alternate between primary 8 (0,2,4..14) and intermediate 8 (1,3,5..15) across sets
            // (and across consecutive long-term runs via start_offset) for even 16-direction coverage.
            let offset = if reps >= 3 {
                (set_idx + start_offset) % 2
            } else {
                start_offset % 2
            };
            for k in 0..8 {
                let d = (k * 2 + offset) % 16;
                let jitter = (self.next_rand_f64() - 0.5) * 1.2;
                batch.push(FlickSpec {
                    dir_idx: d,
                    angle_deg: d as f64 * 22.5,
                    dist_deg: amp + jitter,
                    radius_deg: 1.05,
                });
            }
            self.shuffle(&mut batch);
            out.extend(batch);
        }
        out
    }

    fn build_track_queue(&mut self) -> Vec<TrackSpec> {
        // 4 zero-net-displacement out-and-back axes at 16.5 deg/s (~8 s total, zero desk drift)
        let mut out = Vec::new();
        let sp = 16.5;
        let mut axes = [0usize, 2, 4, 6]; // E<->W, NE<->SW, N<->S, NW<->SE in 16-dir indexing
        self.shuffle(&mut axes);
        for ax in axes {
            let flip = if self.next_rand_f64() < 0.5 { 0 } else { 8 };
            let d1 = (ax + flip) % 16;
            let d2 = (d1 + 8) % 16;
            out.push(TrackSpec {
                dir_idx: d1,
                angle_deg: d1 as f64 * 22.5,
                speed_deg_s: sp,
                dur_ms: 1000.0,
                radius_deg: 2.0,
                require_anchor: true,
            });
            out.push(TrackSpec {
                dir_idx: d2,
                angle_deg: d2 as f64 * 22.5,
                speed_deg_s: sp,
                dur_ms: 1000.0,
                radius_deg: 2.0,
                require_anchor: false,
            });
        }
        out
    }

    fn start_step(&mut self, ctx: &egui::Context, step: RunPurpose, worker: &HidWorker, has_custom_fw: bool) {
        self.run_purpose = step;
        self.run_has_custom_fw = has_custom_fw;
        self.set_size = 8;
        self.flicks_in_set = 0;
        self.anchor_dwell_start = None;
        self.rec_flicks.clear();
        self.rec_tracks.clear();
        self.ab_on_flicks.clear();
        self.ab_off_flicks.clear();
        self.ab_burst_idx = 0;
        self.cur_flick = None;
        self.cur_track = None;
        self.cam_yaw = 0.0;
        self.cam_pitch = 0.0;
        self.lt_confirm_clear = false;

        if step == RunPurpose::BlindAB {
            let start_on = self.next_rand_f64() < 0.5;
            self.ab_schedule = if start_on {
                [true, false, false, true]
            } else {
                [false, true, true, false]
            };
            if has_custom_fw {
                let mut cfg = self.draft_pv;
                cfg.enabled = if self.ab_schedule[0] { 1 } else { 0 };
                worker.send(HidCmd::SetPureVectorTemp(cfg));
            }
            self.flick_queue = self.build_ab_flick_queue();
            self.track_queue = Vec::new();
        } else {
            let (reps, with_track, hw_pv_on, start_offset) = match step {
                RunPurpose::LongTermBaseline => (3, false, false, self.long_term_store.runs.len() % 2),
                RunPurpose::BaselineCal => (self.reps_per_amp, self.include_tracking, false, 0),
                RunPurpose::Warmup1 | RunPurpose::Warmup2 => (1, false, true, 0),
                RunPurpose::Round2Residual => (self.reps_per_amp, self.include_tracking, true, 0),
                RunPurpose::FinalCompare => (self.reps_per_amp, self.include_tracking, true, 0),
                RunPurpose::BlindAB => unreachable!(),
            };
            if has_custom_fw {
                let mut cfg = self.draft_pv;
                cfg.enabled = if hw_pv_on { 1 } else { 0 };
                self.draft_pv.enabled = cfg.enabled;
                worker.send(HidCmd::SetPureVectorTemp(cfg));
            }
            self.flick_queue = self.build_flick_queue(reps, start_offset);
            self.track_queue = if with_track { self.build_track_queue() } else { Vec::new() };
        }

        self.stage = PlayStage::RecenterPause;
        self.mode = TrainerMode::Playing;
        self.lock_cursor(ctx, true);
    }

    fn lock_cursor(&mut self, ctx: &egui::Context, lock: bool) {
        self.pointer_locked = lock;
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(if lock {
            CursorGrab::Locked
        } else {
            CursorGrab::None
        }));
        ctx.send_viewport_cmd(ViewportCommand::CursorVisible(!lock));
    }

    fn spawn_next_flick(&mut self, ctx: &egui::Context, worker: &HidWorker) {
        if self.flick_queue.is_empty() {
            if !self.track_queue.is_empty() {
                self.spawn_next_track(ctx, worker);
                return;
            }
            self.finish_run(ctx, worker);
            return;
        }
        let spec = self.flick_queue.remove(0);
        let rad = spec.angle_deg.to_radians();
        let ty = self.cam_yaw + rad.cos() * spec.dist_deg;
        let tp = self.cam_pitch + rad.sin() * spec.dist_deg;
        self.cur_flick = Some((spec, ty, tp, Instant::now(), vec![[0.0, self.cam_yaw, self.cam_pitch]], 0));
        self.stage = PlayStage::FlickTarget;
    }

    fn spawn_next_track(&mut self, ctx: &egui::Context, worker: &HidWorker) {
        if self.track_queue.is_empty() {
            self.finish_run(ctx, worker);
            return;
        }
        let spec = self.track_queue.remove(0);
        if spec.require_anchor {
            self.cam_yaw = 0.0;
            self.cam_pitch = 0.0;
            self.cur_track = Some((spec, 0.0, 0.0, Instant::now(), Vec::new()));
            self.stage = PlayStage::TrackAnchor;
        } else {
            self.cur_track = Some((spec, self.cam_yaw, self.cam_pitch, Instant::now(), Vec::new()));
            self.stage = PlayStage::TrackActive;
        }
    }

    fn finish_run(&mut self, ctx: &egui::Context, worker: &HidWorker) {
        self.lock_cursor(ctx, false);
        self.mode = TrainerMode::Dashboard;

        let sess = AimSession {
            label: format!("{:?}", self.run_purpose),
            dpi: self.dpi,
            cm360: self.current_cm360(),
            purevector_was_on: self.draft_pv.enabled != 0,
            flick_trials: std::mem::take(&mut self.rec_flicks),
            track_trials: std::mem::take(&mut self.rec_tracks),
        };

        match self.run_purpose {
            RunPurpose::LongTermBaseline => {
                let run_fit = fit_purevector(&sess, self.fit_opts);
                let now_local = chrono::Local::now();
                let id = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                self.long_term_store.runs.push(LongTermRun {
                    id,
                    timestamp: now_local.format("%Y-%m-%d %H:%M").to_string(),
                    day: now_local.format("%Y-%m-%d").to_string(),
                    dpi: sess.dpi,
                    cm360: sess.cm360,
                    flick_trials: sess.flick_trials,
                    track_trials: sess.track_trials,
                    med_ttk_ms: run_fit.med_ttk_ms,
                    angle_spread_pct: run_fit.dir_ratio_spread_pct,
                    one_motion_pct: run_fit.one_motion_pct,
                });
                self.save_long_term_to_disk();
                self.recompute_long_term(true);
                // Always keep Polar Aim OFF during long-term baseline collection
                self.draft_pv.enabled = 0;
                if self.run_has_custom_fw {
                    worker.send(HidCmd::SetPureVectorTemp(self.draft_pv));
                }
                self.lt_view = LongTermView::Baseline;
                self.show_gain_overlay = true;
                self.append_history("long_term_run", self.long_term_fit.as_ref(), None, None, None);

                let n_runs = self.long_term_store.runs.len();
                let n_days = self.long_term_distinct_days();
                let n_flicks = self.long_term_fit.as_ref().map(|f| f.n_flicks_valid).unwrap_or(0);
                self.status_msg = format!(
                    "Saved run #{n_runs} ({n_days} {}, {n_flicks} total flicks). Polar Aim stays off while you build your multi-day baseline.",
                    if n_days == 1 { "day" } else { "days" }
                );
            }
            RunPurpose::BaselineCal => {
                let fit = fit_purevector(&sess, self.fit_opts);
                let fw_cfg = fit_to_fw_config(&fit, self.include_rotation);
                self.round1_q15 = Some(fw_cfg.gain_q15);
                self.draft_pv = fw_cfg;
                self.baseline_fit = Some(fit);
                self.baseline_session = Some(sess);
                self.round2_fit = None;
                self.final_fit = None;
                self.show_gain_overlay = true;
                self.selected_step = RunPurpose::Warmup1;
                if self.run_has_custom_fw {
                    worker.send(HidCmd::SetPureVector(self.draft_pv));
                    self.status_msg = "Baseline saved and Round-1 curve pushed live. Try Step 2 Warmup (8 shots) or jump to Refine / Compare.".into();
                } else {
                    self.draft_pv.enabled = 0;
                    self.status_msg = "Baseline saved locally. Custom firmware is required to apply the curve to the mouse.".into();
                }
                self.save_session_to_disk();
                self.append_history("baseline", self.baseline_fit.as_ref(), None, None, None);
            }
            RunPurpose::Warmup1 => {
                self.selected_step = RunPurpose::Round2Residual;
                self.status_msg = "Warmup done. Ready for Step 3 Refine.".into();
            }
            RunPurpose::Round2Residual => {
                let res_fit = fit_purevector(&sess, self.fit_opts);
                let base_q15 = self.round1_q15.unwrap_or(self.draft_pv.gain_q15);
                self.draft_pv.gain_q15 = compose_iterative_refinement(base_q15, &res_fit, self.round2_damping);
                self.draft_pv.enabled = 1;
                self.round2_fit = Some(res_fit);
                self.compare_view = CompareView::Round2;
                self.show_gain_overlay = false;
                self.selected_step = RunPurpose::Warmup2;
                if self.run_has_custom_fw {
                    worker.send(HidCmd::SetPureVector(self.draft_pv));
                }
                self.save_session_to_disk();
                self.append_history("refine", self.round2_fit.as_ref(), None, None, None);
                self.status_msg = "Refined curve saved and active. Try Step 4 Warmup or go to Step 5 Compare.".into();
            }
            RunPurpose::Warmup2 => {
                self.selected_step = RunPurpose::FinalCompare;
                self.status_msg = "Warmup done. Ready for Step 5 Final Compare.".into();
            }
            RunPurpose::FinalCompare => {
                self.final_fit = Some(fit_purevector(&sess, self.fit_opts));
                self.compare_view = CompareView::Final;
                self.selected_step = RunPurpose::BlindAB;
                self.show_gain_overlay = false;
                self.save_session_to_disk();
                self.append_history("final_compare", self.final_fit.as_ref(), None, None, None);
                self.status_msg = "Final benchmark saved. Run Blind A/B next to verify whether Polar Aim beats raw aim.".into();
            }
            RunPurpose::BlindAB => {
                // Restore user's active curve cleanly after blind test
                self.draft_pv.enabled = 1;
                if self.run_has_custom_fw {
                    worker.send(HidCmd::SetPureVector(self.draft_pv));
                }

                let off_sess = AimSession {
                    label: "BlindAB_OFF".into(),
                    dpi: self.dpi,
                    cm360: self.current_cm360(),
                    purevector_was_on: false,
                    flick_trials: std::mem::take(&mut self.ab_off_flicks),
                    track_trials: Vec::new(),
                };
                let on_sess = AimSession {
                    label: "BlindAB_ON".into(),
                    dpi: self.dpi,
                    cm360: self.current_cm360(),
                    purevector_was_on: true,
                    flick_trials: std::mem::take(&mut self.ab_on_flicks),
                    track_trials: Vec::new(),
                };
                let off_fit = fit_purevector(&off_sess, self.fit_opts);
                let on_fit = fit_purevector(&on_sess, self.fit_opts);
                let order = self
                    .ab_schedule
                    .iter()
                    .map(|&on| if on { "ON" } else { "OFF" })
                    .collect::<Vec<_>>()
                    .join(" -> ");
                self.ab_order_text = order.clone();
                self.ab_off_fit = Some(off_fit);
                self.ab_on_fit = Some(on_fit);
                self.compare_view = CompareView::BlindAB;
                self.lt_view = LongTermView::BlindAB;
                self.show_gain_overlay = false;
                self.save_session_to_disk();
                self.append_history(
                    "blind_ab",
                    None,
                    self.ab_off_fit.as_ref(),
                    self.ab_on_fit.as_ref(),
                    Some(&order),
                );
                self.status_msg = format!(
                    "Blind A/B unblinded ({order}). Saved to polar_aim_history.jsonl."
                );
            }
        }
    }

    pub fn refit_baseline(&mut self) {
        if self.polar_mode == PolarMode::LongTermBenchmark && !self.long_term_store.runs.is_empty() {
            self.recompute_long_term(true);
        } else if let Some(sess) = &self.baseline_session {
            let fit = fit_purevector(sess, self.fit_opts);
            let fw_cfg = fit_to_fw_config(&fit, self.include_rotation);
            self.round1_q15 = Some(fw_cfg.gain_q15);
            let was_en = self.draft_pv.enabled;
            self.draft_pv = fw_cfg;
            self.draft_pv.enabled = was_en;
            self.baseline_fit = Some(fit);
        }
    }

    fn project(&self, rect: Rect, yaw_deg: f64, pitch_deg: f64) -> Option<(Pos2, f32, f32)> {
        let w = rect.width() as f64;
        let h = rect.height() as f64;
        let f = (w * 0.5) / (self.fov_deg.to_radians() * 0.5).tan();
        let (yr, pr) = (yaw_deg.to_radians(), pitch_deg.to_radians());
        let (cyr, cpr) = (self.cam_yaw.to_radians(), self.cam_pitch.to_radians());

        let (wx, wy, wz) = (pr.cos() * yr.sin(), pr.sin(), pr.cos() * yr.cos());
        let (cos_y, sin_y) = ((-cyr).cos(), (-cyr).sin());
        let rx = wx * cos_y + wz * sin_y;
        let rz0 = -wx * sin_y + wz * cos_y;

        let (cos_p, sin_p) = (cpr.cos(), cpr.sin());
        let ry = wy * cos_p - rz0 * sin_p;
        let rz = wy * sin_p + rz0 * cos_p;
        if rz <= 0.05 {
            return None;
        }
        Some((
            Pos2::new(
                (rect.left() as f64 + w * 0.5 + (rx / rz) * f) as f32,
                (rect.top() as f64 + h * 0.5 - (ry / rz) * f) as f32,
            ),
            f as f32,
            rz as f32,
        ))
    }
}

pub fn show_aim_trainer_tab(
    ui: &mut egui::Ui,
    st: &mut AimTrainerState,
    snap: &HidSnapshot,
    worker: &HidWorker,
    window_focused: bool,
) {
    let has_live_dpi = snap.live.active_dpi >= 50;
    let has_custom_fw = snap.pv_status.is_some();
    if has_live_dpi {
        st.dpi = snap.live.active_dpi;
    }

    if st.mode == TrainerMode::Playing {
        show_3d_viewport(ui, st, worker, window_focused);
        return;
    }

    // Header + Hardware Polar Aim Master Switch
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("POLAR AIM")
                    .font(alpen_font(26.0))
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                egui::RichText::new("Experimental directional sensitivity curve running on the mouse sensor.")
                    .size(12.0)
                    .color(TEXT_SECONDARY),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if has_custom_fw {
                let mut hw_on = snap
                    .pv_status
                    .as_ref()
                    .map(|p| p.config.enabled != 0)
                    .unwrap_or(st.draft_pv.enabled != 0);
                if toggle_switch(ui, &mut hw_on).changed() {
                    st.draft_pv.enabled = if hw_on { 1 } else { 0 };
                    worker.send(HidCmd::SetPureVector(st.draft_pv));
                }
                ui.label(
                    egui::RichText::new(if hw_on { "Active" } else { "Off" })
                        .size(13.0)
                        .strong()
                        .color(if hw_on { ACCENT_GREEN } else { TEXT_SECONDARY }),
                );
            } else {
                status_pill(
                    ui,
                    "Baseline Ready · Custom FW Not Active",
                    ACCENT_BLUE,
                    ACCENT_BLUE_TEXT,
                );
            }
        });
    });

    ui.add_space(12.0);

    // Info Banner
    egui::Frame::new()
        .fill(egui::Color32::from_rgba_unmultiplied(10, 132, 255, 18))
        .stroke(Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(56, 152, 255, 120)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                status_pill(ui, "Experimental", ACCENT_BLUE, ACCENT_BLUE_TEXT);
                ui.label(
                    egui::RichText::new("Directional sensitivity scaling is unproven. Short single-session runs are noisy, so start with Long-Term Benchmark (Polar Aim off, 3x8 runs over several days) before applying a curve, then verify with Blind A/B.")
                        .size(11.8)
                        .color(TEXT_PRIMARY),
                );
            });
        });

    ui.add_space(14.0);

    // Compact Setup Strip (Live Auto-DPI when mouse connected, editable manual DPI otherwise)
    card(ui, |ui| {
        let mut cfg_changed = false;
        ui.horizontal_wrapped(|ui| {
            if has_live_dpi {
                status_pill(
                    ui,
                    &format!("{} DPI · Live", st.dpi),
                    ACCENT_GREEN,
                    ACCENT_GREEN_TEXT,
                );
            } else {
                let mut dpi_u32 = st.dpi as u32;
                if ui
                    .add(
                        egui::DragValue::new(&mut dpi_u32)
                            .range(100..=32000)
                            .speed(50.0)
                            .suffix(" DPI"),
                    )
                    .changed()
                {
                    st.dpi = dpi_u32 as u16;
                    cfg_changed = true;
                }
            }
            ui.add_space(8.0);

            egui::ComboBox::from_id_salt("game_preset_combo")
                .selected_text(st.game.name())
                .show_ui(ui, |ui| {
                    for g in GamePreset::ALL {
                        if ui.selectable_value(&mut st.game, g, g.name()).clicked() {
                            st.in_game_sens = g.default_sens();
                            st.fov_deg = g.default_fov();
                            cfg_changed = true;
                        }
                    }
                });

            ui.add_space(6.0);
            if ui
                .add(
                    egui::DragValue::new(&mut st.in_game_sens)
                        .range(0.01..=200.0)
                        .speed(0.02)
                        .max_decimals(3)
                        .prefix(if st.game == GamePreset::CustomCm360 { "" } else { "Sens " })
                        .suffix(if st.game == GamePreset::CustomCm360 { " cm" } else { "" }),
                )
                .changed()
            {
                cfg_changed = true;
            }
            if ui
                .add(egui::DragValue::new(&mut st.fov_deg).range(60.0..=130.0).prefix("FOV ").suffix("°"))
                .changed()
            {
                cfg_changed = true;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                status_pill(
                    ui,
                    &format!("{:.1} cm / 360°", st.current_cm360()),
                    ACCENT_BLUE,
                    ACCENT_BLUE_TEXT,
                );
            });
        });
        if cfg_changed {
            let mut app_cfg = AppConfig::load();
            app_cfg.game_name = st.game.name().to_string();
            app_cfg.in_game_sens = st.in_game_sens;
            app_cfg.fov_deg = st.fov_deg;
            app_cfg.manual_dpi = st.dpi;
            app_cfg.save();
        }
    });

    ui.add_space(14.0);

    let avail_w = ui.available_width();
    let ctx = ui.ctx().clone();

    // Mode Switcher + Controls Card
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            segmented_control(
                ui,
                &mut st.polar_mode,
                &[
                    (PolarMode::LongTermBenchmark, "Long-Term Benchmark"),
                    (PolarMode::QuickCalibration, "Quick Calibration"),
                ],
            );
            ui.add_space(8.0);
            if st.polar_mode == PolarMode::LongTermBenchmark {
                let n_runs = st.long_term_store.runs.len();
                let n_days = st.long_term_distinct_days();
                let n_flicks = st.long_term_fit.as_ref().map(|f| f.n_flicks_valid).unwrap_or(0);
                let (run_col, run_txt) = if n_runs >= 6 {
                    (ACCENT_GREEN, ACCENT_GREEN_TEXT)
                } else if n_runs >= 3 {
                    (ACCENT_BLUE, ACCENT_BLUE_TEXT)
                } else {
                    (ACCENT_AMBER, ACCENT_AMBER_TEXT)
                };
                status_pill(
                    ui,
                    &format!("{n_runs} {} · {n_days} {} · {n_flicks} flicks",
                        if n_runs == 1 { "run" } else { "runs" },
                        if n_days == 1 { "day" } else { "days" }
                    ),
                    run_col,
                    run_txt,
                );
                if let Some(r) = st.long_term_repeatability {
                    let (rc, rt, lbl) = if r >= 0.55 {
                        (ACCENT_GREEN, ACCENT_GREEN_TEXT, format!("Consistency r={r:.2} (Strong)"))
                    } else if r >= 0.25 {
                        (ACCENT_AMBER, ACCENT_AMBER_TEXT, format!("Consistency r={r:.2} (Moderate)"))
                    } else {
                        (ACCENT_RED, ACCENT_RED, format!("Consistency r={r:.2} (Noisy)"))
                    };
                    status_pill(ui, &lbl, rc, rt);
                }
            }
        });

        ui.add_space(10.0);

        match st.polar_mode {
            PolarMode::LongTermBenchmark => {
                ui.label(
                    egui::RichText::new("Keep Polar Aim completely off and log short 3x8 runs (24 targets) spread over several days. Works without custom firmware so you can build your baseline now and apply it later.")
                        .size(12.0)
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(10.0);

                let has_lt = st.long_term_fit.is_some();
                let has_curve = has_lt || st.draft_pv.gain_q15.iter().any(|&q| q != 32768);
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, "Start 3x8 Run (Polar Aim Off)", true).clicked() {
                        st.start_step(&ctx, RunPurpose::LongTermBaseline, worker, has_custom_fw);
                    }
                    ui.add_space(4.0);
                    let apply_resp = secondary_button(ui, "Apply Multi-Day Curve", has_lt && has_custom_fw);
                    if apply_resp.clicked() {
                        if let Some(fit) = &st.long_term_fit {
                            let mut fw_cfg = fit_to_fw_config(fit, st.include_rotation);
                            fw_cfg.enabled = 1;
                            st.draft_pv = fw_cfg;
                            worker.send(HidCmd::SetPureVector(st.draft_pv));
                            st.save_session_to_disk();
                            st.status_msg = format!(
                                "Multi-day curve ({} runs) applied live. Run Blind A/B to verify whether it improves your aim.",
                                st.long_term_store.runs.len()
                            );
                        }
                    } else if !has_custom_fw {
                        apply_resp.on_disabled_hover_text(
                            "Requires custom firmware on the G6 HE 8K. Your multi-day runs are saved locally and ready whenever you flash.",
                        );
                    }
                    ui.add_space(4.0);
                    let ab_resp = secondary_button(ui, "Run Blind A/B", has_curve && has_custom_fw);
                    if ab_resp.clicked() {
                        if let Some(fit) = &st.long_term_fit {
                            let fw_cfg = fit_to_fw_config(fit, st.include_rotation);
                            st.draft_pv = fw_cfg;
                        }
                        st.start_step(&ctx, RunPurpose::BlindAB, worker, has_custom_fw);
                    } else if !has_custom_fw {
                        ab_resp.on_disabled_hover_text(
                            "Blind A/B requires custom firmware so the mouse can silently switch Polar Aim ON and OFF between bursts.",
                        );
                    }
                });
            }
            PolarMode::QuickCalibration => {
                ui.horizontal_wrapped(|ui| {
                    segmented_control(
                        ui,
                        &mut st.selected_step,
                        &[
                            (RunPurpose::BaselineCal, "1 · Baseline"),
                            (RunPurpose::Warmup1, "2 · Warmup"),
                            (RunPurpose::Round2Residual, "3 · Refine"),
                            (RunPurpose::Warmup2, "4 · Warmup"),
                            (RunPurpose::FinalCompare, "5 · Compare"),
                            (RunPurpose::BlindAB, "Blind A/B"),
                        ],
                    );
                    ui.add_space(6.0);
                    let has_curve = st.baseline_fit.is_some()
                        || st.draft_pv.gain_q15.iter().any(|&q| q != 32768);
                    let can_run = match st.selected_step {
                        RunPurpose::BaselineCal => true,
                        RunPurpose::Warmup1 | RunPurpose::Round2Residual | RunPurpose::FinalCompare => {
                            st.baseline_fit.is_some() && has_custom_fw
                        }
                        RunPurpose::Warmup2 => st.round2_fit.is_some() && has_custom_fw,
                        RunPurpose::BlindAB => has_curve && has_custom_fw,
                        RunPurpose::LongTermBaseline => true,
                    };
                    if primary_button(ui, "Start", can_run).clicked() {
                        st.start_step(&ctx, st.selected_step, worker, has_custom_fw);
                    }
                });

                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    let desc = match st.selected_step {
                        RunPurpose::BaselineCal => "Single-session baseline with Polar Aim off, then builds a curve immediately.",
                        RunPurpose::Warmup1 => "Quick 8-target warmup with your new curve active before refining.",
                        RunPurpose::Round2Residual => "Repeats the test with your curve active to smooth out remaining bias.",
                        RunPurpose::Warmup2 => "Quick 8-target warmup with your refined curve active.",
                        RunPurpose::FinalCompare => "Repeats the test with your final curve active to check before vs after.",
                        RunPurpose::BlindAB => "Single-blind counterbalanced ABBA test (4x8 matched targets) to check if Polar Aim beats raw aim.",
                        RunPurpose::LongTermBaseline => "3x8 baseline run with Polar Aim off.",
                    };
                    ui.label(egui::RichText::new(desc).size(12.0).color(TEXT_SECONDARY));
                    if st.selected_step != RunPurpose::BlindAB {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Targets").size(11.5).color(TEXT_TERTIARY))
                            .on_hover_text("Targets per calibration run, split into 8-target bursts with mouse re-center breaks.");
                        segmented_control(ui, &mut st.reps_per_amp, &[(2, "16"), (3, "24"), (4, "32")]);
                        ui.add_space(4.0);
                        mini_toggle(ui, &mut st.include_tracking, "+ Tracking");
                    }
                });
            }
        }

        if !st.status_msg.is_empty() {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(&st.status_msg).size(12.0).color(ACCENT_GREEN));
        }
    });

    ui.add_space(14.0);

    // Analytics & Charts (mode-aware)
    let has_ab = st.ab_off_fit.is_some() && st.ab_on_fit.is_some();
    let (bef, aft, before_label, after_label, has_any_fit): (
        Option<&PureVectorFit>,
        Option<&PureVectorFit>,
        String,
        String,
        bool,
    ) = match st.polar_mode {
        PolarMode::LongTermBenchmark => {
            let n_runs = st.long_term_store.runs.len();
            let n_days = st.long_term_distinct_days();
            let lt_lbl = format!(
                "Long-Term Baseline ({n_runs} {} · {n_days} {})",
                if n_runs == 1 { "run" } else { "runs" },
                if n_days == 1 { "day" } else { "days" }
            );
            if st.lt_view == LongTermView::BlindAB && has_ab {
                (
                    st.ab_off_fit.as_ref(),
                    st.ab_on_fit.as_ref(),
                    "Blind A/B · OFF".into(),
                    "Blind A/B · ON".into(),
                    true,
                )
            } else if st.long_term_fit.is_some() {
                (st.long_term_fit.as_ref(), None, lt_lbl, String::new(), true)
            } else if has_ab {
                (
                    st.ab_off_fit.as_ref(),
                    st.ab_on_fit.as_ref(),
                    "Blind A/B · OFF".into(),
                    "Blind A/B · ON".into(),
                    true,
                )
            } else {
                (None, None, String::new(), String::new(), false)
            }
        }
        PolarMode::QuickCalibration => {
            let has_any = st.baseline_fit.is_some()
                || st.round2_fit.is_some()
                || st.final_fit.is_some()
                || has_ab;
            if !has_any {
                (None, None, String::new(), String::new(), false)
            } else {
                let (b, a, bl, al) = match st.compare_view {
                    CompareView::BlindAB if has_ab => (
                        st.ab_off_fit.as_ref(),
                        st.ab_on_fit.as_ref(),
                        "Blind A/B · OFF",
                        "Blind A/B · ON",
                    ),
                    CompareView::Final if st.final_fit.is_some() => (
                        st.baseline_fit.as_ref(),
                        st.final_fit.as_ref(),
                        "Baseline (Off)",
                        "Final (Polar Aim On)",
                    ),
                    CompareView::Round2 if st.round2_fit.is_some() => (
                        st.baseline_fit.as_ref(),
                        st.round2_fit.as_ref(),
                        "Baseline (Off)",
                        "Round 2 · Refine",
                    ),
                    _ if has_ab => (
                        st.ab_off_fit.as_ref(),
                        st.ab_on_fit.as_ref(),
                        "Blind A/B · OFF",
                        "Blind A/B · ON",
                    ),
                    _ if st.final_fit.is_some() => (
                        st.baseline_fit.as_ref(),
                        st.final_fit.as_ref(),
                        "Baseline (Off)",
                        "Final (Polar Aim On)",
                    ),
                    _ if st.round2_fit.is_some() => (
                        st.baseline_fit.as_ref(),
                        st.round2_fit.as_ref(),
                        "Baseline (Off)",
                        "Round 2 · Refine",
                    ),
                    _ => (st.baseline_fit.as_ref(), None, "Baseline (Off)", ""),
                };
                (b, a, bl.into(), al.into(), true)
            }
        }
    };

    if has_any_fit {
        let vs_ref = if before_label.starts_with("Blind") { "vs OFF" } else { "vs Baseline" };

        // Explicit Comparison Context Bar
        ui.horizontal_wrapped(|ui| {
            if bef.is_some() && aft.is_some() {
                ui.label(egui::RichText::new("Comparing:").size(12.0).color(TEXT_SECONDARY));
                status_pill(ui, &before_label, ACCENT_RED, ACCENT_RED);
                ui.label(egui::RichText::new("->").size(12.5).color(TEXT_TERTIARY));
                status_pill(ui, &after_label, ACCENT_GREEN, ACCENT_GREEN_TEXT);
                if before_label.starts_with("Blind") && !st.ab_order_text.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("({})", st.ab_order_text))
                            .monospace()
                            .size(11.0)
                            .color(TEXT_TERTIARY),
                    );
                }
            } else {
                status_pill(ui, &before_label, ACCENT_RED, ACCENT_RED);
                if st.polar_mode == PolarMode::QuickCalibration {
                    ui.label(
                        egui::RichText::new("Run Step 3 Refine, Step 5 Compare, or Blind A/B to measure before vs after.")
                            .size(11.5)
                            .color(TEXT_TERTIARY),
                    );
                }
            }

            if st.polar_mode == PolarMode::LongTermBenchmark {
                if st.long_term_fit.is_some() && has_ab {
                    ui.add_space(6.0);
                    segmented_control(
                        ui,
                        &mut st.lt_view,
                        &[
                            (LongTermView::Baseline, "Long-Term Baseline"),
                            (LongTermView::BlindAB, "Blind A/B"),
                        ],
                    );
                }
            } else if bef.is_some() && aft.is_some() {
                let mut views: Vec<(CompareView, &str)> = Vec::new();
                if st.round2_fit.is_some() {
                    views.push((CompareView::Round2, "Refine"));
                }
                if st.final_fit.is_some() {
                    views.push((CompareView::Final, "Final"));
                }
                if has_ab {
                    views.push((CompareView::BlindAB, "Blind A/B"));
                }
                if views.len() >= 2 {
                    ui.add_space(6.0);
                    segmented_control(ui, &mut st.compare_view, &views);
                }
            }

            ui.add_space(6.0);
            mini_toggle(ui, &mut st.show_gain_overlay, "Show Gain Curve");
        });
        ui.add_space(10.0);

        // Responsive KPI grid
        let kpi_items: Vec<(&str, String, String, Color32)> = match (bef, aft) {
            (Some(b), Some(a)) => {
                let dsp = a.dir_ratio_spread_pct - b.dir_ratio_spread_pct;
                let dttk = a.med_ttk_ms - b.med_ttk_ms;
                let dom = a.one_motion_pct - b.one_motion_pct;
                let dhit = a.first_shot_hit_pct - b.first_shot_hit_pct;
                vec![
                    (
                        "Angle Spread",
                        format!("{:.1}% -> {:.1}%", b.dir_ratio_spread_pct, a.dir_ratio_spread_pct),
                        format!(
                            "{dsp:+.1}% {} {vs_ref}",
                            if dsp <= 0.0 { "tighter" } else { "wider" }
                        ),
                        if dsp <= 0.0 { ACCENT_GREEN } else { ACCENT_AMBER },
                    ),
                    (
                        "Median TTK",
                        format!("{:.0} -> {:.0} ms", b.med_ttk_ms, a.med_ttk_ms),
                        format!(
                            "{dttk:+.0} ms {} {vs_ref}",
                            if dttk <= 0.0 { "faster" } else { "slower" }
                        ),
                        if dttk <= 0.0 { ACCENT_GREEN } else { ACCENT_AMBER },
                    ),
                    (
                        "One-Motion Flicks",
                        format!("{:.0}% -> {:.0}%", b.one_motion_pct, a.one_motion_pct),
                        format!(
                            "{dom:+.0}% {} {vs_ref}",
                            if dom >= 0.0 { "better" } else { "worse" }
                        ),
                        if dom >= 0.0 { ACCENT_GREEN } else { ACCENT_AMBER },
                    ),
                    (
                        "1st-Shot Accuracy",
                        format!("{:.1}% -> {:.1}%", b.first_shot_hit_pct, a.first_shot_hit_pct),
                        format!(
                            "{dhit:+.1}% {} {vs_ref}",
                            if dhit >= 0.0 { "better" } else { "worse" }
                        ),
                        if dhit >= 0.0 { ACCENT_GREEN } else { ACCENT_AMBER },
                    ),
                ]
            }
            (Some(b), None) => {
                let fourth = if st.polar_mode == PolarMode::LongTermBenchmark {
                    if let Some(r) = st.long_term_repeatability {
                        let (sub, col) = if r >= 0.55 {
                            ("Repeatable directional bias".to_string(), ACCENT_GREEN)
                        } else if r >= 0.25 {
                            ("Keep adding runs over more days".to_string(), ACCENT_AMBER)
                        } else {
                            ("Mostly session noise so far".to_string(), ACCENT_RED)
                        };
                        ("Cross-Run Consistency", format!("r = {r:+.2}"), sub, col)
                    } else {
                        (
                            "Cross-Run Consistency",
                            "Need 2+ runs".to_string(),
                            "Log runs across multiple days".to_string(),
                            ACCENT_BLUE,
                        )
                    }
                } else {
                    (
                        "Global Bias",
                        format!("{:+.1}%", b.global_bias_pct),
                        format!("Suggested {:.2}x sens", b.recommended_global_scale),
                        if b.global_bias_pct.abs() > 3.0 { ACCENT_AMBER } else { ACCENT_GREEN },
                    )
                };
                vec![
                    (
                        "Angle Spread",
                        format!("{:.1}%", b.dir_ratio_spread_pct),
                        format!("Anisotropy {:.1}% (lower = even)", b.anisotropy_pct),
                        ACCENT_AMBER,
                    ),
                    (
                        "Median TTK",
                        format!("{:.0} ms", b.med_ttk_ms),
                        format!("Micro-adjust {:.0} ms", b.med_micro_ms),
                        ACCENT_BLUE,
                    ),
                    (
                        "One-Motion Flicks",
                        format!("{:.0}%", b.one_motion_pct),
                        format!("{}/{} valid flicks", b.n_flicks_valid, b.n_flicks_total),
                        ACCENT_GREEN,
                    ),
                    fourth,
                ]
            }
            _ => Vec::new(),
        };

        if !kpi_items.is_empty() {
            if avail_w >= 760.0 {
                ui.columns(4, |cols| {
                    for (i, (title, val, sub, col)) in kpi_items.iter().enumerate() {
                        metric_tile(&mut cols[i], title, val, sub, *col);
                    }
                });
            } else if avail_w >= 400.0 {
                for chunk in kpi_items.chunks(2) {
                    ui.columns(2, |cols| {
                        for (i, (title, val, sub, col)) in chunk.iter().enumerate() {
                            metric_tile(&mut cols[i], title, val, sub, *col);
                        }
                    });
                    ui.add_space(8.0);
                }
            } else {
                for (title, val, sub, col) in &kpi_items {
                    metric_tile(ui, title, val, sub, *col);
                    ui.add_space(6.0);
                }
            }
        }

        ui.add_space(14.0);
        if avail_w >= 880.0 {
            ui.columns(2, |cols| {
                let w0 = cols[0].available_width().max(260.0);
                draw_polar_chart(&mut cols[0], Vec2::new(w0, 390.0), bef, aft, &before_label, &after_label, st.show_gain_overlay);
                let w1 = cols[1].available_width().max(280.0);
                draw_bias_bar_chart(&mut cols[1], Vec2::new(w1, 390.0), bef, aft, &before_label, &after_label);
            });
        } else {
            let w_full = ui.available_width().max(260.0);
            draw_polar_chart(ui, Vec2::new(w_full, 360.0), bef, aft, &before_label, &after_label, st.show_gain_overlay);
            ui.add_space(12.0);
            draw_bias_bar_chart(ui, Vec2::new(w_full, 380.0), bef, aft, &before_label, &after_label);
        }

        ui.add_space(14.0);
    } else {
        // Empty-state live curve preview
        let (active_q15, active_on, hw_calls) = match &snap.pv_status {
            Some(p) => (p.config.gain_q15, p.config.enabled != 0, Some(p.calls)),
            None => (st.draft_pv.gain_q15, st.draft_pv.enabled != 0, None),
        };
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(if has_custom_fw { "Active Mouse Curve" } else { "Baseline Preview" })
                        .size(15.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                if snap.pv_status.is_some() {
                    let can_rram = snap.ci_status.as_ref().map(|c| c.layout_ver >= 17).unwrap_or(false);
                    if can_rram {
                        status_pill(ui, "Saved on mouse", ACCENT_GREEN, ACCENT_GREEN_TEXT);
                    } else {
                        status_pill(ui, "Live in RAM", ACCENT_BLUE, ACCENT_BLUE_TEXT);
                    }
                }
                if let Some(calls) = hw_calls {
                    status_pill(
                        ui,
                        &format!("{:.1}k sensor polls", calls as f64 / 1000.0),
                        ACCENT_GREEN,
                        ACCENT_GREEN_TEXT,
                    );
                } else {
                    status_pill(ui, "No runs yet", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                }
            });
            ui.add_space(12.0);

            let hint = if st.polar_mode == PolarMode::LongTermBenchmark {
                "Click Start 3x8 Run (Polar Aim Off) above to log your first baseline run."
            } else {
                "Run Step 1 Baseline above to measure all 16 directions."
            };

            let draw_gain_grid = |ui: &mut egui::Ui| {
                ui.label(
                    egui::RichText::new("All 16 Hardware Direction Gains (22.5° spacing)")
                        .size(11.5)
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                let grid_cols = if ui.available_width() >= 360.0 { 4 } else { 2 };
                let grid_rows = 16 / grid_cols;
                egui::Frame::new()
                    .fill(BG_WELL)
                    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for row in 0..grid_rows {
                            ui.columns(grid_cols, |c| {
                                for col_idx in 0..grid_cols {
                                    let dir = row + col_idx * grid_rows;
                                    let g = active_q15[dir] as f32 / 32768.0;
                                    let pct = (g - 1.0) * 100.0;
                                    let col = if pct > 1.5 {
                                        ACCENT_GREEN_TEXT
                                    } else if pct < -1.5 {
                                        ACCENT_AMBER_TEXT
                                    } else {
                                        TEXT_PRIMARY
                                    };
                                    c[col_idx].horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!("{:<3}", DIR16_NAMES[dir]))
                                                .monospace()
                                                .size(11.0)
                                                .color(if dir % 2 == 0 { TEXT_SECONDARY } else { TEXT_TERTIARY }),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("{g:.3}x"))
                                                        .monospace()
                                                        .size(11.0)
                                                        .strong()
                                                        .color(col),
                                                );
                                            },
                                        );
                                    });
                                }
                            });
                            if row + 1 < grid_rows {
                                ui.add_space(6.0);
                            }
                        }
                    });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(hint)
                        .size(11.5)
                        .color(TEXT_TERTIARY),
                );
            };

            if avail_w >= 760.0 {
                ui.columns(2, |cols| {
                    let w0 = cols[0].available_width().max(240.0);
                    draw_live_pv_polar(&mut cols[0], Vec2::new(w0, 240.0), &active_q15, active_on);
                    cols[1].vertical(draw_gain_grid);
                });
            } else {
                let w0 = ui.available_width().max(240.0);
                draw_live_pv_polar(ui, Vec2::new(w0, 230.0), &active_q15, active_on);
                ui.add_space(12.0);
                draw_gain_grid(ui);
            }
        });
        ui.add_space(14.0);
    }

    // Long-Term Benchmark Run History Card
    if st.polar_mode == PolarMode::LongTermBenchmark && !st.long_term_store.runs.is_empty() {
        let mut delete_id: Option<u64> = None;
        let mut clear_all = false;
        let n_runs = st.long_term_store.runs.len();
        let cur_cm360 = st.current_cm360();
        card(ui, |ui| {
            ui.collapsing(
                egui::RichText::new(format!("Logged Baseline Runs ({n_runs})"))
                    .size(13.5)
                    .strong(),
                |ui| {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(BG_WELL)
                        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for (idx, run) in st.long_term_store.runs.iter().enumerate().rev() {
                                let cm_mismatch = (run.cm360 - cur_cm360).abs() > 1.5;
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("#{}", idx + 1))
                                            .monospace()
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.label(
                                        egui::RichText::new(&run.timestamp)
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} flicks · {:.0} ms TTK · {:.1}% spread · {:.1} cm/360°",
                                            run.flick_trials.len(),
                                            run.med_ttk_ms,
                                            run.angle_spread_pct,
                                            run.cm360
                                        ))
                                        .size(11.2)
                                        .color(if cm_mismatch { ACCENT_AMBER_TEXT } else { TEXT_SECONDARY }),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("Remove")
                                                            .size(10.5)
                                                            .color(ACCENT_RED),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            {
                                                delete_id = Some(run.id);
                                            }
                                        },
                                    );
                                });
                                if idx > 0 {
                                    ui.add_space(3.0);
                                }
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let clear_lbl = if st.lt_confirm_clear {
                            "Click Again to Clear All Runs"
                        } else {
                            "Clear All Runs"
                        };
                        if secondary_button(ui, clear_lbl, true).clicked() {
                            if st.lt_confirm_clear {
                                clear_all = true;
                                st.lt_confirm_clear = false;
                            } else {
                                st.lt_confirm_clear = true;
                            }
                        }
                        if st.lt_confirm_clear && secondary_button(ui, "Cancel", true).clicked() {
                            st.lt_confirm_clear = false;
                        }
                    });
                },
            );
        });
        if let Some(id) = delete_id {
            st.long_term_store.runs.retain(|r| r.id != id);
            st.save_long_term_to_disk();
            st.recompute_long_term(true);
            st.status_msg = "Removed run from Long-Term Baseline.".into();
        } else if clear_all {
            st.long_term_store.runs.clear();
            st.save_long_term_to_disk();
            st.recompute_long_term(false);
            st.status_msg = "Cleared all Long-Term Baseline runs.".into();
        }
        ui.add_space(14.0);
    }

    // Collapsible Sensitivity & Global Scale Card
    card(ui, |ui| {
        let mut refit = false;
        ui.collapsing(
            egui::RichText::new("Global Sensitivity & Curve Tuning").size(13.5).strong(),
            |ui| {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if mini_toggle(ui, &mut st.fit_opts.adjust_global_sens, "Auto-adjust overall sensitivity") {
                        refit = true;
                    }
                    ui.add_space(8.0);
                    if mini_toggle(ui, &mut st.include_rotation, "Sensor Rotation") {
                        refit = true;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Slider::new(&mut st.fit_opts.global_scale_override, 0.75..=1.35).text("Global Scale x")).changed() {
                        refit = true;
                    }
                    if ui.add(egui::Slider::new(&mut st.fit_opts.strength, 0.0..=1.2).text("Strength")).changed() {
                        refit = true;
                    }
                    if ui.add(egui::Slider::new(&mut st.fit_opts.smooth_lambda, 0.05..=1.0).text("Smoothness")).changed() {
                        refit = true;
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let push_resp = primary_button(ui, "Push Curve Live", has_custom_fw);
                    if push_resp.clicked() {
                        st.draft_pv.enabled = 1;
                        worker.send(HidCmd::SetPureVector(st.draft_pv));
                    } else if !has_custom_fw {
                        push_resp.on_disabled_hover_text("Requires custom firmware on the G6 HE 8K.");
                    }
                });
            },
        );
        if refit {
            st.refit_baseline();
        }
    });
}

fn show_3d_viewport(
    ui: &mut egui::Ui,
    st: &mut AimTrainerState,
    worker: &HidWorker,
    window_focused: bool,
) {
    let ctx = ui.ctx().clone();
    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(avail.max(Vec2::new(400.0, 320.0)), Sense::click());

    // Automatically unlock cursor if window loses focus (prevents Wayland/Hyprland stuck grabs!)
    if !window_focused && st.pointer_locked {
        st.lock_cursor(&ctx, false);
    }

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if st.run_purpose == RunPurpose::BlindAB && st.run_has_custom_fw {
            worker.send(HidCmd::SetPureVector(st.draft_pv));
        }
        st.lock_cursor(&ctx, false);
        st.mode = TrainerMode::Dashboard;
        return;
    }

    let mut raw_delta = Vec2::ZERO;
    let mut clicked_lmb = false;
    let mut clicked_rmb = false;
    let space_pressed = ctx.input(|i| i.key_pressed(egui::Key::Space));
    ctx.input(|i| {
        for ev in &i.raw.events {
            match ev {
                egui::Event::MouseMoved(d) => raw_delta += *d,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => clicked_lmb = true,
                egui::Event::PointerButton {
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    ..
                } => clicked_rmb = true,
                _ => {}
            }
        }
        if raw_delta == Vec2::ZERO && st.pointer_locked {
            raw_delta = i.pointer.delta();
        }
    });

    if resp.clicked() && !st.pointer_locked {
        st.lock_cursor(&ctx, true);
        clicked_lmb = false;
    }

    // Press Space or RMB anytime between flicks (or during a flick/track!) to pause and physically re-center your mouse on the pad!
    if st.stage != PlayStage::RecenterPause && (space_pressed || clicked_rmb) {
        if st.stage == PlayStage::FlickTarget {
            if let Some((spec, _, _, _, _, _)) = st.cur_flick.take() {
                st.flick_queue.insert(0, spec);
            }
        } else if matches!(st.stage, PlayStage::TrackAnchor | PlayStage::TrackActive) {
            if let Some((mut spec, _, _, _, _)) = st.cur_track.take() {
                spec.require_anchor = true;
                st.track_queue.insert(0, spec);
            }
        }
        st.cam_yaw = 0.0;
        st.cam_pitch = 0.0;
        st.anchor_dwell_start = None;
        st.stage = PlayStage::RecenterPause;
        clicked_lmb = false;
    }

    // Ignore mouse movement during RecenterPause so lifting/re-centering your mouse never drifts the camera!
    if st.pointer_locked && st.stage != PlayStage::RecenterPause && raw_delta != Vec2::ZERO {
        let dpc = st.current_deg_per_count();
        st.cam_yaw += raw_delta.x as f64 * dpc;
        st.cam_pitch = (st.cam_pitch - raw_delta.y as f64 * dpc).clamp(-55.0, 55.0);
        if st.stage == PlayStage::FlickTarget {
            if let Some((_, _, _, spawn, samples, _)) = &mut st.cur_flick {
                samples.push([spawn.elapsed().as_secs_f64() * 1000.0, st.cam_yaw, st.cam_pitch]);
            }
        }
    }

    // Effortless auto-spawn when resting crosshair inside center anchor for 120 ms (OR instant click!)
    if st.pointer_locked && st.stage == PlayStage::FlickAnchor {
        if st.cam_yaw.hypot(st.cam_pitch) <= 2.1 {
            let t0 = *st.anchor_dwell_start.get_or_insert_with(Instant::now);
            if t0.elapsed().as_millis() >= 120 {
                st.anchor_dwell_start = None;
                st.spawn_next_flick(&ctx, worker);
            }
        } else {
            st.anchor_dwell_start = None;
        }
    }

    if st.pointer_locked && (clicked_lmb || (st.stage == PlayStage::RecenterPause && space_pressed)) {
        if clicked_lmb {
            st.last_click_flash = Some(Instant::now());
        }
        match st.stage {
            PlayStage::RecenterPause => {
                st.cam_yaw = 0.0;
                st.cam_pitch = 0.0;
                st.anchor_dwell_start = None;
                st.spawn_next_flick(&ctx, worker);
            }
            PlayStage::FlickAnchor => {
                if st.cam_yaw.hypot(st.cam_pitch) <= 2.4 {
                    st.anchor_dwell_start = None;
                    st.spawn_next_flick(&ctx, worker);
                }
            }
            PlayStage::FlickTarget => {
                let mut hit = false;
                if let Some((spec, ty, tp, spawn, samples, misses)) = &mut st.cur_flick {
                    if (st.cam_yaw - *ty).hypot(st.cam_pitch - *tp) <= spec.radius_deg * 1.08 {
                        let ttk = spawn.elapsed().as_secs_f64() * 1000.0;
                        samples.push([ttk, st.cam_yaw, st.cam_pitch]);
                        st.last_ttk_text = format!("{ttk:.0} ms");
                        let trial = FlickTrial {
                            dir_idx: spec.dir_idx,
                            angle_deg: spec.angle_deg,
                            dist_deg: spec.dist_deg,
                            misses: *misses,
                            samples: std::mem::take(samples),
                        };
                        if st.run_purpose == RunPurpose::BlindAB {
                            let is_on = st.ab_schedule[st.ab_burst_idx.min(3)];
                            if is_on {
                                st.ab_on_flicks.push(trial.clone());
                            } else {
                                st.ab_off_flicks.push(trial.clone());
                            }
                        }
                        st.rec_flicks.push(trial);
                        hit = true;
                    } else {
                        *misses += 1;
                    }
                }
                if hit {
                    st.cur_flick = None;
                    st.flicks_in_set += 1;
                    if st.flick_queue.is_empty() {
                        if !st.track_queue.is_empty() {
                            // Brief mouse re-center pause before entering the tracking phase
                            st.cam_yaw = 0.0;
                            st.cam_pitch = 0.0;
                            st.anchor_dwell_start = None;
                            st.stage = PlayStage::RecenterPause;
                        } else {
                            st.spawn_next_flick(&ctx, worker);
                        }
                    } else if st.flicks_in_set >= st.set_size {
                        // Built-in mouse re-center break between every 8-target burst!
                        st.flicks_in_set = 0;
                        if st.run_purpose == RunPurpose::BlindAB && st.ab_burst_idx < 3 {
                            st.ab_burst_idx += 1;
                            if st.run_has_custom_fw {
                                let mut cfg = st.draft_pv;
                                cfg.enabled = if st.ab_schedule[st.ab_burst_idx] { 1 } else { 0 };
                                worker.send(HidCmd::SetPureVectorTemp(cfg));
                            }
                        }
                        st.cam_yaw = 0.0;
                        st.cam_pitch = 0.0;
                        st.anchor_dwell_start = None;
                        st.stage = PlayStage::RecenterPause;
                    } else {
                        st.anchor_dwell_start = None;
                        st.stage = PlayStage::FlickAnchor;
                    }
                }
            }
            PlayStage::TrackAnchor => {
                if st.cam_yaw.hypot(st.cam_pitch) <= 2.4 {
                    if let Some((_, sy, sp, start, _)) = &mut st.cur_track {
                        *sy = st.cam_yaw;
                        *sp = st.cam_pitch;
                        *start = Instant::now();
                        st.stage = PlayStage::TrackActive;
                    }
                }
            }
            PlayStage::TrackActive => {}
        }
    }

    let mut active_track_pos: Option<(f64, f64, f64)> = None;
    let mut track_done = false;
    if st.stage == PlayStage::TrackActive {
        if let Some((spec, sy, sp, start, samples)) = &mut st.cur_track {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            if elapsed_ms >= spec.dur_ms {
                st.rec_tracks.push(TrackTrial {
                    dir_idx: spec.dir_idx,
                    angle_deg: spec.angle_deg,
                    speed_deg_s: spec.speed_deg_s,
                    samples: std::mem::take(samples),
                });
                track_done = true;
            } else {
                let rad = spec.angle_deg.to_radians();
                let d = spec.speed_deg_s * (elapsed_ms / 1000.0);
                let ty = *sy + rad.cos() * d;
                let tp = *sp + rad.sin() * d;
                samples.push([elapsed_ms, st.cam_yaw, st.cam_pitch, ty, tp]);
                active_track_pos = Some((ty, tp, spec.radius_deg));
            }
        }
    }
    if track_done {
        st.cur_track = None;
        st.spawn_next_track(&ctx, worker);
    }

    // Minimal 3D Dome & Crisp Crosshair
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, Color32::from_rgb(10, 12, 17));

    let grid_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 24));
    for y in (-50..=50).step_by(10) {
        let pts: Vec<Pos2> = (-40..=40)
            .step_by(5)
            .filter_map(|pitch| st.project(rect, y as f64, pitch as f64).map(|x| x.0))
            .collect();
        if pts.len() >= 2 {
            p.add(egui::Shape::line(pts, grid_stroke));
        }
    }
    for pitch in (-40..=40).step_by(10) {
        let pts: Vec<Pos2> = (-50..=50)
            .step_by(5)
            .filter_map(|y| st.project(rect, y as f64, pitch as f64).map(|x| x.0))
            .collect();
        if pts.len() >= 2 {
            p.add(egui::Shape::line(pts, grid_stroke));
        }
    }

    let draw_orb = |yaw: f64, pitch: f64, rad_deg: f64, col: Color32, ring: Color32| {
        if let Some((pos, f, rz)) = st.project(rect, yaw, pitch) {
            let r_px = ((rad_deg.to_radians().tan() as f32 * f) / rz).max(6.0);
            p.circle_filled(pos, r_px, col);
            p.circle_stroke(pos, r_px, Stroke::new(1.8_f32, ring));
        }
    };

    match st.stage {
        PlayStage::RecenterPause => {
            p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(6, 8, 13, 175));
            let c = rect.center();
            let done_sets = st.rec_flicks.len() / st.set_size.max(1);
            let total_sets = (st.rec_flicks.len() + st.flick_queue.len()).div_ceil(st.set_size.max(1));
            let headline = if st.run_purpose == RunPurpose::BlindAB {
                if st.rec_flicks.is_empty() {
                    "Blind A/B · Burst 1 of 4  ·  Center Your Mouse".to_string()
                } else {
                    format!(
                        "Blind A/B · Burst {} of 4 Ready  ·  Re-Center Mouse on Pad",
                        (st.ab_burst_idx + 1).min(4)
                    )
                }
            } else if st.run_purpose == RunPurpose::LongTermBaseline {
                let run_num = st.long_term_store.runs.len() + 1;
                if st.rec_flicks.is_empty() {
                    format!("Long-Term Run #{run_num} · Set 1 of {total_sets} (Polar Aim Off)  ·  Center Your Mouse")
                } else {
                    format!("Long-Term Run #{run_num} · Set {done_sets} of {total_sets} Done  ·  Re-Center Mouse on Pad")
                }
            } else if st.flick_queue.is_empty() && !st.track_queue.is_empty() {
                "Flicks Complete  ·  Re-Center Mouse for Tracking".to_string()
            } else if st.rec_flicks.is_empty() {
                format!("Set 1 of {total_sets}  ·  Center Your Mouse")
            } else {
                format!("Set {done_sets} of {total_sets} Done  ·  Re-Center Mouse on Pad")
            };
            p.text(
                c + Vec2::new(0.0, -24.0),
                Align2::CENTER_CENTER,
                headline,
                FontId::proportional(20.0),
                TEXT_PRIMARY,
            );
            p.text(
                c + Vec2::new(0.0, 8.0),
                Align2::CENTER_CENTER,
                "Lift and re-center your mouse comfortably (motion is ignored while paused).",
                FontId::proportional(13.0),
                TEXT_SECONDARY,
            );
            p.text(
                c + Vec2::new(0.0, 34.0),
                Align2::CENTER_CENTER,
                "Click or press Space to start next 8-target burst  ·  RMB / Space anytime to pause",
                FontId::proportional(12.5),
                ACCENT_BLUE_TEXT,
            );
        }
        PlayStage::FlickAnchor | PlayStage::TrackAnchor => {
            draw_orb(0.0, 0.0, 1.35, ACCENT_BLUE, Color32::WHITE);
        }
        PlayStage::FlickTarget => {
            if let Some((spec, ty, tp, _, _, _)) = &st.cur_flick {
                draw_orb(*ty, *tp, spec.radius_deg, ACCENT_RED, Color32::from_rgba_unmultiplied(255, 255, 255, 180));
            }
        }
        PlayStage::TrackActive => {
            if let Some((ty, tp, rad)) = active_track_pos {
                let on = (st.cam_yaw - ty).hypot(st.cam_pitch - tp) <= rad;
                draw_orb(ty, tp, rad, if on { ACCENT_GREEN } else { ACCENT_AMBER }, Color32::WHITE);
            }
        }
    }

    if st.stage != PlayStage::RecenterPause {
        let c = rect.center();
        let flash = st.last_click_flash.map(|t| t.elapsed().as_millis() < 60).unwrap_or(false);
        let cs = Stroke::new(2.0_f32, if flash { ACCENT_AMBER } else { Color32::WHITE });
        p.line_segment([Pos2::new(c.x - 10.0, c.y), Pos2::new(c.x - 3.5, c.y)], cs);
        p.line_segment([Pos2::new(c.x + 3.5, c.y), Pos2::new(c.x + 10.0, c.y)], cs);
        p.line_segment([Pos2::new(c.x, c.y - 10.0), Pos2::new(c.x, c.y - 3.5)], cs);
        p.line_segment([Pos2::new(c.x, c.y + 3.5), Pos2::new(c.x, c.y + 10.0)], cs);
        p.circle_filled(c, 1.5, ACCENT_BLUE);
    }

    let done = st.rec_flicks.len();
    let tot = done + st.flick_queue.len() + if st.cur_flick.is_some() { 1 } else { 0 };
    p.text(
        rect.left_top() + Vec2::new(20.0, 18.0),
        Align2::LEFT_TOP,
        format!("{done} / {tot}  ·  Space / RMB to re-center  ·  ESC to exit"),
        FontId::proportional(13.0),
        TEXT_SECONDARY,
    );
    if !st.last_ttk_text.is_empty() {
        p.text(
            rect.right_top() + Vec2::new(-20.0, 18.0),
            Align2::RIGHT_TOP,
            &st.last_ttk_text,
            FontId::monospace(14.5),
            ACCENT_GREEN,
        );
    }

    // Only continuously repaint while window is focused (never stall hidden Wayland workspaces!)
    if window_focused {
        ctx.request_repaint();
    }
}
