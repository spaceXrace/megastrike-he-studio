//! Click Intent signal processing, causal 2-Regime & Speed-Only calibration optimizer.

use crate::hid::protocol::ClickIntentConfig;

/// Stock firmware LUT knots (mV -> 0.01 mm travel)
const LUT_TRV: [f32; 6] = [0.00, 0.10, 0.20, 0.30, 0.50, 0.70];
const LUT_MV_L: [f32; 6] = [0.0, 32.0, 96.0, 187.0, 385.0, 600.0];
const LUT_MV_R: [f32; 6] = [0.0, 33.0, 99.0, 189.0, 396.0, 600.0];

pub fn mv_to_travel_mm(mv: f32, rest_mv: f32, left: bool) -> f32 {
    let delta = (rest_mv - mv).max(0.0);
    let lut = if left { &LUT_MV_L } else { &LUT_MV_R };
    if delta <= lut[0] {
        return 0.0;
    }
    for i in 1..6 {
        if delta <= lut[i] {
            let t = (delta - lut[i - 1]) / (lut[i] - lut[i - 1]);
            return LUT_TRV[i - 1] + t * (LUT_TRV[i] - LUT_TRV[i - 1]);
        }
    }
    0.70
}

#[derive(Debug, Clone, Copy)]
pub struct CalTracePoint {
    pub t_ms: f64,
    pub raw_mv: u16,
    pub flt_mv: u16,
    pub travel_01: u16,
}

#[derive(Debug, Clone)]
pub struct ClickEventSummary {
    pub trial_name: String,
    pub is_intentional: bool,
    pub v8_mv_s: f32,
    pub v4_mv_s: f32,
    pub pre6_drop_mv: f32,
    pub peak_drop_mv: f32,
    pub peak_travel_mm: f32,
    pub dv_5ms: f32,
    /// Local trace around crossing `[-12 ms .. +25 ms]` as `(rel_t_ms, drop_mv)`
    pub waveform: Vec<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct CalibrationEval {
    pub config: ClickIntentConfig,
    pub int_passed: usize,
    pub int_total: usize,
    pub acc_blocked: usize,
    pub acc_total: usize,
    pub mean_added_lat_ms: f32,
}

/// Extract firmware actuation crossings (`travel_01 >= 10`) from a recorded trial.
pub fn extract_click_events(
    trial_name: &str,
    is_intentional: bool,
    rest_mv: f32,
    pts: &[CalTracePoint],
) -> Vec<ClickEventSummary> {
    let mut out = Vec::new();
    let mut armed = true;
    let mut i = 0usize;

    let sample_at = |t_target: f64| -> f32 {
        let idx = pts.partition_point(|p| p.t_ms < t_target).min(pts.len().saturating_sub(1));
        rest_mv - pts[idx].raw_mv as f32
    };

    while i < pts.len() {
        if armed && pts[i].travel_01 >= 10 {
            let mut j = i + 1;
            while j < pts.len() && pts[j].travel_01 >= 8 {
                j += 1;
            }
            let t0 = pts[i].t_ms;
            let drop0 = rest_mv - pts[i].raw_mv as f32;
            let v8 = (drop0 - sample_at(t0 - 8.0)) / 0.008;
            let v4 = (drop0 - sample_at(t0 - 4.0)) / 0.004;
            let pre6 = sample_at(t0 - 6.0);
            let dv5 = sample_at(t0 + 5.0) - drop0;

            let mut pk_drop = 0.0f32;
            let mut pk_trv = 0u16;
            for p in &pts[i..j] {
                pk_drop = pk_drop.max(rest_mv - p.raw_mv as f32);
                pk_trv = pk_trv.max(p.travel_01);
            }

            let mut waveform = Vec::new();
            let lo = pts.partition_point(|p| p.t_ms < t0 - 12.0);
            let hi = pts.partition_point(|p| p.t_ms <= t0 + 25.0).min(pts.len());
            for p in &pts[lo..hi] {
                waveform.push(((p.t_ms - t0) as f32, rest_mv - p.raw_mv as f32));
            }

            out.push(ClickEventSummary {
                trial_name: trial_name.to_string(),
                is_intentional,
                v8_mv_s: v8,
                v4_mv_s: v4,
                pre6_drop_mv: pre6,
                peak_drop_mv: pk_drop,
                peak_travel_mm: pk_trv as f32 / 100.0,
                dv_5ms: dv5,
                waveform,
            });
            armed = false;
            i = j;
            continue;
        } else if !armed && pts[i].travel_01 <= 8 {
            armed = true;
        }
        i += 1;
    }
    out
}

/// Evaluate a candidate `ClickIntentConfig` causally across extracted events.
pub fn evaluate_ci_config(cfg: ClickIntentConfig, events: &[ClickEventSummary]) -> CalibrationEval {
    let mut int_passed = 0usize;
    let mut int_total = 0usize;
    let mut acc_blocked = 0usize;
    let mut acc_total = 0usize;
    let mut lat_sum = 0.0f32;

    for ev in events {
        let mut passed = false;
        let mut lat = 0.0f32;

        if ev.v8_mv_s >= cfg.vel_thresh_mv_s as f32 {
            if cfg.shock_vel_mv_s > 0
                && ev.v4_mv_s >= cfg.shock_vel_mv_s as f32
                && ev.pre6_drop_mv < cfg.shock_pre_max_mv as f32
                && ev.peak_drop_mv > 0.0
            {
                // Walk causal post-crossing trace
                for &(dt, drop) in &ev.waveform {
                    if dt < 0.0 {
                        continue;
                    }
                    if drop >= cfg.shock_plunge_mv as f32 {
                        passed = true;
                        lat = dt;
                        break;
                    }
                    if dt >= 2.0 && drop < cfg.shock_rebound_mv as f32 {
                        break;
                    }
                    if dt >= cfg.shock_sustain_us as f32 / 1000.0 {
                        passed = true;
                        lat = dt;
                        break;
                    }
                }
            } else {
                passed = true;
                lat = 0.0;
            }
        } else if cfg.depth_override_01 > 0 && ev.peak_travel_mm >= cfg.depth_override_01 as f32 / 100.0 {
            passed = true;
            lat = 6.0;
        }

        if ev.is_intentional {
            int_total += 1;
            if passed {
                int_passed += 1;
                lat_sum += lat;
            }
        } else {
            acc_total += 1;
            if !passed {
                acc_blocked += 1;
            }
        }
    }

    CalibrationEval {
        config: cfg,
        int_passed,
        int_total,
        acc_blocked,
        acc_total,
        mean_added_lat_ms: if int_passed > 0 { lat_sum / int_passed as f32 } else { 0.0 },
    }
}

/// Auto-optimize a Click Intent config (either 2-Regime or Speed-Only) from recorded trials.
pub fn optimize_ci_from_events(events: &[ClickEventSummary], speed_only: bool) -> CalibrationEval {
    let mut best: Option<(f32, CalibrationEval)> = None;
    let v_mins = [200, 300, 400, 500, 700, 1000, 1500, 2000, 3000];
    let shocks: &[i32] = if speed_only { &[0] } else { &[0, 10000, 12000, 13000, 15000] };

    for &vmin in &v_mins {
        for &shock in shocks {
            let mut cfg = ClickIntentConfig::preset_recommended();
            cfg.vel_thresh_mv_s = vmin;
            cfg.shock_vel_mv_s = shock;
            let ev = evaluate_ci_config(cfg, events);
            let tpr = if ev.int_total > 0 { ev.int_passed as f32 / ev.int_total as f32 } else { 1.0 };
            let tnr = if ev.acc_total > 0 { ev.acc_blocked as f32 / ev.acc_total as f32 } else { 1.0 };
            let score = 3.5 * tpr + 2.0 * tnr - 0.05 * ev.mean_added_lat_ms;
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, ev));
            }
        }
    }
    best.map(|b| b.1).unwrap_or_else(|| evaluate_ci_config(ClickIntentConfig::preset_recommended(), events))
}
