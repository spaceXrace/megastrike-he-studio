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

/// Exact inverse of the stock LUT: nominal Hall voltage drop (mV) from rest to `travel_mm`.
pub fn travel_mm_to_mv(travel_mm: f32, left: bool) -> f32 {
    let mm = travel_mm.max(0.0);
    let lut = if left { &LUT_MV_L } else { &LUT_MV_R };
    if mm <= LUT_TRV[0] {
        return 0.0;
    }
    for i in 1..6 {
        if mm <= LUT_TRV[i] {
            let t = (mm - LUT_TRV[i - 1]) / (LUT_TRV[i] - LUT_TRV[i - 1]);
            return lut[i - 1] + t * (lut[i] - lut[i - 1]);
        }
    }
    lut[5]
}

/// Recommended speed window (ms) for a given actuation point and minimum click speed,
/// calibrated from real Keychron G6 HE 8K Hall traces (`raw_mv` rest noise ~3.25 mV std / ~12-16 mV p-p):
/// - Shallower actuation (< 0.10 mm) crosses far more frequently on resting tremors and light brushes,
///   so it needs a *larger* raw-voltage impulse gate (`req_impulse_mv = v_min * window`) to stay ghost-free.
/// - Fast clicks still easily clear 2000+ mV/s because unfiltered `raw_mv` leads `flt_mv` and overshoots
///   well past the static actuation voltage during a snap.
///
/// Examples at `vel_thresh = 2000 mV/s`:
/// - `0.10 mm` -> `16.0 mV` impulse gate -> `8.0 ms`
/// - `0.05 mm` -> `23.8 mV` impulse gate -> `12.0 ms`
/// - `0.02 mm` -> `28.4 mV` impulse gate -> `14.0 ms` (or `19.0 ms` at `1500 mV/s` SUPERSNIPE Recommended)
/// - `0.01 mm` -> `30.0 mV` impulse gate -> `15.0 ms`
pub fn auto_speed_window_ms(act_mm: f32, vel_thresh_mv_s: i32) -> f32 {
    let depth_frac = ((0.10 - act_mm.clamp(0.01, 0.10)) / 0.09).clamp(0.0, 1.0);
    let req_impulse_mv = 16.0 + depth_frac * 14.0;
    let v_eff = (vel_thresh_mv_s.max(500)) as f32;
    let raw_ms = (req_impulse_mv / v_eff) * 1000.0;
    ((raw_ms * 2.0).round() / 2.0).clamp(6.0, 22.0)
}

/// Real-world ghost-click / fallback health check for `(act_mm, vel_thresh_mv_s, window_us)`.
#[derive(Debug, Clone, Copy)]
pub struct WindowAssessment {
    /// Raw voltage plunge (mV) required across `window_us` to reach `vel_thresh_mv_s`.
    pub req_impulse_mv: f32,
    /// Minimum noise-safe impulse (mV) for this actuation depth.
    pub min_safe_impulse_mv: f32,
    /// Recommended Auto Speed Window (ms).
    pub auto_window_ms: f32,
    /// True when the window is short enough that ADC noise (~12-16 mV p-p) or resting tremors can cause ghost clicks.
    pub ghost_risk: bool,
    /// True when the window is very long (> 18 ms or > 42 mV impulse): fast clicks still fire, gentle clicks defer to Optical.
    pub very_long: bool,
}

pub fn check_window_health(
    act_mm: f32,
    vel_thresh_mv_s: i32,
    window_us: u16,
) -> WindowAssessment {
    let win_ms = (window_us as f32) / 1000.0;
    let auto_window_ms = auto_speed_window_ms(act_mm, vel_thresh_mv_s);
    let depth_frac = ((0.10 - act_mm.clamp(0.01, 0.10)) / 0.09).clamp(0.0, 1.0);
    let min_safe_impulse_mv = 12.0 + depth_frac * 9.0; // 12 mV @ 0.10 mm .. 21 mV @ 0.01 mm
    let req_impulse_mv = (vel_thresh_mv_s.max(0) as f32) * (win_ms / 1000.0);

    let ghost_risk = vel_thresh_mv_s > 0
        && (win_ms < 5.0 || req_impulse_mv < min_safe_impulse_mv);
    let very_long = vel_thresh_mv_s > 0 && !ghost_risk && (win_ms > 20.0 || req_impulse_mv > 42.0);

    WindowAssessment {
        req_impulse_mv,
        min_safe_impulse_mv,
        auto_window_ms,
        ghost_risk,
        very_long,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_speed_window_scales_up_for_shallow_actuation_and_flags_low_window_ghost_risk() {
        assert!((auto_speed_window_ms(0.10, 2000) - 8.0).abs() < 0.01);
        assert!((auto_speed_window_ms(0.05, 2000) - 12.0).abs() < 0.01);
        assert!((auto_speed_window_ms(0.02, 2000) - 14.0).abs() < 0.01);
        assert!((auto_speed_window_ms(0.02, 1500) - 19.0).abs() < 0.01);

        let low = check_window_health(0.02, 2000, 2000);
        assert!(low.ghost_risk);
        assert!(!low.very_long);

        let rec_snipe = ClickIntentConfig::preset_recommended_supersnipe();
        assert_eq!(rec_snipe.vel_thresh_mv_s, 1500);
        assert_eq!(rec_snipe.window_us, 19000);
        let auto_snipe = check_window_health(0.02, rec_snipe.vel_thresh_mv_s, rec_snipe.window_us);
        assert!(!auto_snipe.ghost_risk);
        assert!(!auto_snipe.very_long);

        let std = check_window_health(0.10, 2000, 8000);
        assert!(!std.ghost_risk);
        assert!(!std.very_long);
    }
}
