//! PureVector biomechanical flick/tracking analyzer, regularized 16-knot polar fitter,
//! Global Sensitivity Adjustment, and Before-vs-After comparison engine.

use crate::hid::protocol::PureVectorConfig;
use serde::{Deserialize, Serialize};

pub const DIR8_NAMES: [&str; 8] = ["E", "NE", "N", "NW", "W", "SW", "S", "SE"];
pub const DIR8_DEGS: [f64; 8] = [0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];

pub const DIR16_NAMES: [&str; 16] = [
    "E", "ENE", "NE", "NNE", "N", "NNW", "NW", "WNW",
    "W", "WSW", "SW", "SSW", "S", "SSE", "SE", "ESE",
];
pub const DIR16_DEGS: [f64; 16] = [
    0.0, 22.5, 45.0, 67.5, 90.0, 112.5, 135.0, 157.5,
    180.0, 202.5, 225.0, 247.5, 270.0, 292.5, 315.0, 337.5,
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlickTrial {
    pub dir_idx: usize,
    pub angle_deg: f64,
    pub dist_deg: f64,
    pub misses: u32,
    /// `[t_ms, cam_yaw_deg, cam_pitch_deg]`
    pub samples: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackTrial {
    pub dir_idx: usize,
    pub angle_deg: f64,
    pub speed_deg_s: f64,
    /// `[t_ms, cross_yaw, cross_pitch, tgt_yaw, tgt_pitch]`
    pub samples: Vec<[f64; 5]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AimSession {
    pub label: String,
    pub dpi: u16,
    pub cm360: f64,
    pub purevector_was_on: bool,
    pub flick_trials: Vec<FlickTrial>,
    pub track_trials: Vec<TrackTrial>,
}

#[derive(Debug, Clone)]
pub struct FlickMetrics {
    pub dir_idx: usize,
    pub ratio: f64,
    pub lat_deg: f64,
    pub ballistic_ms: f64,
    pub micro_ms: f64,
    pub ttk_ms: f64,
    pub misses: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dir8Stat {
    pub dir_idx: usize,
    pub name: String,
    pub angle_deg: f64,
    pub n_flicks: usize,
    pub flick_ratio: f64,
    pub overshoot_pct: f64,
    pub raw_ideal_gain: f64,
    pub fitted_gain: f64,
    pub mean_lat_deg: f64,
    pub med_ttk_ms: f64,
    pub med_micro_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PureVectorFit {
    pub n_flicks_valid: usize,
    pub n_flicks_total: usize,
    pub n_tracks_valid: usize,
    pub dir16: Vec<Dir8Stat>,
    pub gains16: [f64; 16],
    pub firmware_q15: [u16; 16],
    pub sensor_rotation_deg: f64,
    pub anisotropy_pct: f64,
    pub dir_ratio_spread_pct: f64,
    pub mean_abs_overshoot_pct: f64,
    /// Overall systematic bias across all 360°: <0 = undershooting globally, >0 = overshooting globally.
    pub global_bias_pct: f64,
    /// Recommended global multiplier (1 / geo_mean(ratios)) if sensitivity feels globally too low or high.
    pub recommended_global_scale: f64,
    pub med_ttk_ms: f64,
    pub med_micro_ms: f64,
    pub one_motion_pct: f64,
    pub first_shot_hit_pct: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct FitOptions {
    pub strength: f64,          // 0.0..1.2 (default 0.85)
    pub smooth_lambda: f64,     // 0.05..1.2 (default 0.35)
    pub adjust_global_sens: bool, // if true, also apply global sensitivity correction (not just anisotropy!)
    pub global_scale_override: f64, // manual global multiplier (default 1.0)
    pub min_gain: f64,
    pub max_gain: f64,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self {
            strength: 0.65,
            smooth_lambda: 0.50,
            adjust_global_sens: false,
            global_scale_override: 1.0,
            min_gain: 0.88,
            max_gain: 1.14,
        }
    }
}

fn median(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    }
}

pub fn huber_location(xs: &[f64], delta: f64) -> f64 {
    if xs.is_empty() {
        return 1.0;
    }
    let mut tmp = xs.to_vec();
    let mut mu = median(&mut tmp);
    if xs.len() <= 2 {
        return mu;
    }
    let mut abs_dev: Vec<f64> = xs.iter().map(|&x| (x - mu).abs()).collect();
    let mad = median(&mut abs_dev) * 1.4826;
    let scale = mad.max(delta);
    for _ in 0..25 {
        let mut wsum = 0.0;
        let mut wx = 0.0;
        for &x in xs {
            let r = (x - mu).abs();
            let w = if r <= scale { 1.0 } else { scale / r.max(1e-12) };
            wsum += w;
            wx += w * x;
        }
        let mu_new = wx / wsum.max(1e-12);
        if (mu_new - mu).abs() < 1e-7 {
            mu = mu_new;
            break;
        }
        mu = mu_new;
    }
    mu
}

/// Meyer primary-submovement decomposition of a single ballistic flick.
/// Resamples irregular UI-frame timestamps onto a uniform 5 ms (200 Hz) grid with
/// Gaussian velocity smoothing so frame-rate jitter NEVER chops a smooth one-motion
/// flick into a fake undershoot!
pub fn analyze_flick(trial: &FlickTrial) -> Option<FlickMetrics> {
    let pts = &trial.samples;
    if pts.len() < 4 || trial.dist_deg < 2.0 {
        return None;
    }
    let t_start = pts[0][0];
    let t_end = pts[pts.len() - 1][0];
    let total_ms = t_end - t_start;
    if total_ms < 40.0 || total_ms > 3500.0 {
        return None;
    }

    let rad = trial.angle_deg.to_radians();
    let (ux, uy) = (rad.cos(), rad.sin());
    let (px, py) = (-uy, ux);

    let y0 = pts[0][1];
    let p0 = pts[0][2];

    // Project raw samples onto (along-target s, lateral p)
    let raw_n = pts.len();
    let mut raw_t = Vec::with_capacity(raw_n);
    let mut raw_s = Vec::with_capacity(raw_n);
    let mut raw_p = Vec::with_capacity(raw_n);
    for pt in pts {
        let dx = pt[1] - y0;
        let dy = pt[2] - p0;
        raw_t.push(pt[0] - t_start);
        raw_s.push(dx * ux + dy * uy);
        raw_p.push(dx * px + dy * py);
    }

    // Resample onto uniform 5 ms (200 Hz) grid to eliminate frame-dt velocity spikes
    let dt_ms = 5.0;
    let m = ((total_ms / dt_ms).ceil() as usize + 1).clamp(6, 800);
    let mut s = Vec::with_capacity(m);
    let mut p = Vec::with_capacity(m);
    let mut r_idx = 0usize;
    for k in 0..m {
        let tk = (k as f64 * dt_ms).min(total_ms);
        while r_idx + 1 < raw_n && raw_t[r_idx + 1] < tk {
            r_idx += 1;
        }
        if r_idx + 1 >= raw_n {
            s.push(raw_s[raw_n - 1]);
            p.push(raw_p[raw_n - 1]);
        } else {
            let span = (raw_t[r_idx + 1] - raw_t[r_idx]).max(1e-6);
            let alpha = ((tk - raw_t[r_idx]) / span).clamp(0.0, 1.0);
            s.push(raw_s[r_idx] + alpha * (raw_s[r_idx + 1] - raw_s[r_idx]));
            p.push(raw_p[r_idx] + alpha * (raw_p[r_idx + 1] - raw_p[r_idx]));
        }
    }

    // Central-difference velocity (deg/s) + 5-tap Gaussian smoothing [1, 4, 6, 4, 1]/16
    let dt_s = dt_ms / 1000.0;
    let mut v_raw = vec![0.0; m];
    let mut sp_raw = vec![0.0; m];
    for i in 1..m - 1 {
        let ds = (s[i + 1] - s[i - 1]) / (2.0 * dt_s);
        let dp = (p[i + 1] - p[i - 1]) / (2.0 * dt_s);
        v_raw[i] = ds;
        sp_raw[i] = ds.hypot(dp);
    }
    v_raw[0] = (s[1] - s[0]) / dt_s;
    v_raw[m - 1] = (s[m - 1] - s[m - 2]) / dt_s;
    sp_raw[0] = v_raw[0].abs();
    sp_raw[m - 1] = v_raw[m - 1].abs();

    let mut v_sm = v_raw.clone();
    if m >= 5 {
        for i in 2..m - 2 {
            v_sm[i] = (v_raw[i - 2] + 4.0 * v_raw[i - 1] + 6.0 * v_raw[i] + 4.0 * v_raw[i + 1] + v_raw[i + 2]) / 16.0;
        }
    }

    // 1. Reaction / movement onset
    let mut move_idx = 0usize;
    for i in 0..m {
        if sp_raw[i] > 14.0 && s[i] > 0.30 {
            move_idx = i;
            break;
        }
    }

    // 2. Primary ballistic velocity peak
    let mut peak_idx = move_idx;
    let mut v_peak = f64::NEG_INFINITY;
    for i in move_idx..m {
        if v_sm[i] > v_peak {
            v_peak = v_sm[i];
            peak_idx = i;
        }
    }
    if v_peak < 18.0 {
        return None;
    }

    // 3. Find true end of primary ballistic submovement:
    //    - Overshoot reversal: v_sm crosses <= 0 after passing target (captures peak overshoot!)
    //    - True stop / re-acceleration: v_sm drops <= 12% of v_peak with >= 45 ms remaining before click
    //    - If neither happens (smooth single deceleration onto target), it's a true ONE-MOTION flick!
    let mut ball_idx = m - 1;
    let min_tail_steps = (45.0 / dt_ms).round() as usize;
    for i in (peak_idx + 2)..m.saturating_sub(1) {
        if s[i] < 0.45 * trial.dist_deg {
            continue;
        }
        // Overshoot reversal (moved past target and reversed back)
        if v_sm[i] <= 0.0 && s[i] > trial.dist_deg * 1.02 {
            ball_idx = i;
            break;
        }
        // True pause / secondary micro-correction (must have meaningful >=45 ms corrective tail!)
        if i + min_tail_steps < m && v_sm[i] <= 0.12 * v_peak {
            ball_idx = i;
            break;
        }
        // Genuine re-acceleration valley (speed dipped below 28% then climbed back >40% of v_peak)
        if i + min_tail_steps < m && v_sm[i] < 0.28 * v_peak {
            let future_max = v_sm[i + 1..m].iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if future_max > (v_sm[i] + 0.18 * v_peak) {
                ball_idx = i;
                break;
            }
        }
    }

    let mut s_ball = s[ball_idx];
    let p_ball = p[ball_idx];
    let micro_ms = ((m - 1 - ball_idx) as f64 * dt_ms).max(0.0);

    // If it was a true one-motion hit (no corrective submovement, clicked right inside target orb),
    // don't falsely treat clicking the near edge of the target orb as a huge "-15% undershoot"!
    // Only count deviation beyond half the target radius (~0.5 deg) on clean one-motion hits.
    if micro_ms < 5.0 && trial.misses == 0 {
        let err = s_ball - trial.dist_deg;
        if err.abs() <= 0.75 {
            s_ball = trial.dist_deg;
        } else {
            s_ball = trial.dist_deg + err.signum() * (err.abs() - 0.55);
        }
    }

    let ratio = s_ball / trial.dist_deg;
    if !(0.55..=1.55).contains(&ratio) {
        return None;
    }
    let lat_deg = p_ball.atan2(s_ball.max(0.5)).to_degrees();
    if lat_deg.abs() > 25.0 {
        return None;
    }

    let dir16_idx = ((trial.angle_deg.rem_euclid(360.0) / 22.5).round() as usize) % 16;
    Some(FlickMetrics {
        dir_idx: dir16_idx,
        ratio,
        lat_deg,
        ballistic_ms: ((ball_idx.saturating_sub(move_idx)) as f64 * dt_ms).max(0.0),
        micro_ms,
        ttk_ms: total_ms,
        misses: trial.misses,
    })
}

/// Analyze constant-velocity directional tracking with automatic mouse-lift rejection.
pub fn analyze_track(trial: &TrackTrial) -> Option<(usize, f64)> {
    let pts = &trial.samples;
    if pts.len() < 15 || trial.speed_deg_s < 1.0 {
        return None;
    }
    let t0 = pts[0][0];
    let steady: Vec<&[f64; 5]> = pts.iter().filter(|p| p[0] >= t0 + 300.0).collect();
    if steady.len() < 10 {
        return None;
    }
    let rad = trial.angle_deg.to_radians();
    let (ux, uy) = (rad.cos(), rad.sin());

    let mut leads = Vec::with_capacity(steady.len());
    let mut frozen_ms = 0.0;
    for i in 0..steady.len() {
        if i > 0 {
            let dt = (steady[i][0] - steady[i - 1][0]).max(0.1);
            let sp = (steady[i][1] - steady[i - 1][1]).hypot(steady[i][2] - steady[i - 1][2]) / (dt / 1000.0);
            if sp < 0.8 {
                frozen_ms += dt;
            } else {
                frozen_ms = 0.0;
            }
            if frozen_ms > 100.0 {
                continue; // skip lifted mouse
            }
        }
        let ex = steady[i][1] - steady[i][3];
        let ey = steady[i][2] - steady[i][4];
        leads.push(ex * ux + ey * uy);
    }
    if leads.len() < 8 {
        return None;
    }
    let med_lead = median(&mut leads);
    let implied_ratio = (1.0 + med_lead / (trial.speed_deg_s * 0.45).max(5.0)).clamp(0.75, 1.35);
    let dir16_idx = ((trial.angle_deg.rem_euclid(360.0) / 22.5).round() as usize) % 16;
    Some((dir16_idx, implied_ratio))
}

/// Signed Gaussian elimination with partial pivoting (NEVER clamps negative pivots to +1e-12!).
fn solve_linear<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> [f64; N] {
    for col in 0..N {
        let mut piv = col;
        for r in col + 1..N {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let diag = a[col][col];
        if diag.abs() < 1e-12 {
            continue;
        }
        for r in col + 1..N {
            let f = a[r][col] / diag;
            for c in col..N {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0; N];
    for r in (0..N).rev() {
        let mut sum = b[r];
        for c in r + 1..N {
            sum -= a[r][c] * x[c];
        }
        let diag = a[r][r];
        x[r] = if diag.abs() < 1e-12 { 0.0 } else { sum / diag };
    }
    x
}

/// Fit a smooth biomechanical low-order circular Fourier harmonic model (DC + 1st + 2nd + damped 3rd harmonic)
/// evaluated at all 16 hardware knots (every 22.5 deg). Guarantees silky-smooth transitions with zero
/// jagged per-bin overfitting even from compact 16–32 flick calibrations!
fn fit_harmonic_16(y_obs: &[f64; 16], weights: &[f64; 16], smooth_lambda: f64) -> [f64; 16] {
    // Basis: [1, cos(t), sin(t), cos(2t), sin(2t), cos(3t), sin(3t)] (7 parameters)
    let mut ata = [[0.0f64; 7]; 7];
    let mut atb = [0.0f64; 7];

    for d in 0..16 {
        let w = weights[d];
        if w <= 0.0 {
            continue;
        }
        let th = (DIR16_DEGS[d]).to_radians();
        let phi = [
            1.0,
            th.cos(),
            th.sin(),
            (2.0 * th).cos(),
            (2.0 * th).sin(),
            (3.0 * th).cos(),
            (3.0 * th).sin(),
        ];
        for r in 0..7 {
            atb[r] += w * phi[r] * y_obs[d];
            for c in 0..7 {
                ata[r][c] += w * phi[r] * phi[c];
            }
        }
    }

    // Frequency-weighted ridge penalty: k^2 * smooth_lambda (strongly damps noisy 3rd harmonic,
    // keeps DC free, gently regularizes 1st & 2nd biomechanical harmonics)
    let lam = smooth_lambda.max(0.05);
    let penalties = [
        0.05,            // DC (global sensitivity)
        1.5 * lam,       // 1st harmonic cos(theta) (L vs R / U vs D asymmetry)
        1.5 * lam,       // 1st harmonic sin(theta)
        4.5 * lam,       // 2nd harmonic cos(2*theta) (horizontal vs vertical oval)
        4.5 * lam,       // 2nd harmonic sin(2*theta) (diagonal oval)
        14.0 * lam,      // 3rd harmonic (heavily damped to prevent sharp bumps)
        14.0 * lam,
    ];
    for i in 0..7 {
        ata[i][i] += penalties[i];
    }

    let coef = solve_linear::<7>(ata, atb);
    let mut out = [0.0f64; 16];
    for d in 0..16 {
        let th = (DIR16_DEGS[d]).to_radians();
        out[d] = coef[0]
            + coef[1] * th.cos()
            + coef[2] * th.sin()
            + coef[3] * (2.0 * th).cos()
            + coef[4] * (2.0 * th).sin()
            + coef[5] * (3.0 * th).cos()
            + coef[6] * (3.0 * th).sin();
    }
    out
}

pub fn fit_purevector(session: &AimSession, opts: FitOptions) -> PureVectorFit {
    let flicks: Vec<FlickMetrics> = session.flick_trials.iter().filter_map(analyze_flick).collect();
    let tracks: Vec<(usize, f64)> = session.track_trials.iter().filter_map(analyze_track).collect();

    let mut y_obs = [0.0f64; 16];
    let mut weights = [0.0f64; 16];
    let mut dir16 = Vec::with_capacity(16);
    let mut all_lat = Vec::new();
    let mut all_ratios = Vec::new();

    for d in 0..16 {
        let df: Vec<&FlickMetrics> = flicks.iter().filter(|f| f.dir_idx == d).collect();
        let dt_r: Vec<f64> = tracks.iter().filter(|t| t.0 == d).map(|t| t.1).collect();

        let f_ratios: Vec<f64> = df.iter().map(|f| f.ratio).collect();
        let (r_flick, log_f, w_f) = if !f_ratios.is_empty() {
            let rf = huber_location(&f_ratios, 0.08);
            let mean = f_ratios.iter().sum::<f64>() / f_ratios.len() as f64;
            let var = f_ratios.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / f_ratios.len() as f64;
            let lf = -(rf.max(0.5)).ln();
            (rf, lf, f_ratios.len() as f64 / var.max(0.004))
        } else {
            (1.0, 0.0, 0.0)
        };

        let (log_t, w_t) = if !dt_r.is_empty() {
            let rt = huber_location(&dt_r, 0.08);
            (-(rt.max(0.5)).ln(), 0.25 * dt_r.len() as f64 / 0.01)
        } else {
            (0.0, 0.0)
        };

        if w_f + w_t > 0.0 {
            y_obs[d] = (w_f * log_f + w_t * log_t) / (w_f + w_t);
            weights[d] = ((f_ratios.len() as f64 + 0.25 * dt_r.len() as f64) / 2.0).min(5.0);
        }

        let lats: Vec<f64> = df.iter().map(|f| f.lat_deg).collect();
        all_lat.extend_from_slice(&lats);
        if !f_ratios.is_empty() {
            all_ratios.push(r_flick);
        }

        let mut ttks: Vec<f64> = df.iter().map(|f| f.ttk_ms).collect();
        let mut mics: Vec<f64> = df.iter().map(|f| f.micro_ms).collect();

        dir16.push(Dir8Stat {
            dir_idx: d,
            name: DIR16_NAMES[d].to_string(),
            angle_deg: DIR16_DEGS[d],
            n_flicks: df.len(),
            flick_ratio: r_flick,
            overshoot_pct: (r_flick - 1.0) * 100.0,
            raw_ideal_gain: y_obs[d].exp(),
            fitted_gain: 1.0,
            mean_lat_deg: if lats.is_empty() { 0.0 } else { huber_location(&lats, 1.0) },
            med_ttk_ms: median(&mut ttks),
            med_micro_ms: median(&mut mics),
        });
    }

    // Smooth low-order circular harmonic fit evaluated across all 16 hardware knots
    let g_log16_raw = fit_harmonic_16(&y_obs, &weights, opts.smooth_lambda);
    let mean_log = g_log16_raw.iter().sum::<f64>() / 16.0;

    // Global sensitivity diagnostic (before removing DC offset)
    let geo_ratio = (-mean_log).exp();
    let global_bias_pct = (geo_ratio - 1.0) * 100.0;
    let recommended_global_scale = mean_log.exp().clamp(opts.min_gain, opts.max_gain);

    // Separate directional anisotropy (zero-mean) from global DC sensitivity shift
    let strength = opts.strength.clamp(0.0, 1.5);
    let dc_shift = if opts.adjust_global_sens {
        mean_log * strength
    } else {
        0.0
    } + opts.global_scale_override.clamp(0.5, 2.0).ln();

    let mut gains16 = [1.0f64; 16];
    let mut firmware_q15 = [32768u16; 16];
    for i in 0..16 {
        let g_log = (g_log16_raw[i] - mean_log) * strength + dc_shift;
        let g = g_log.exp().clamp(opts.min_gain, opts.max_gain);
        gains16[i] = g;
        firmware_q15[i] = (g * 32768.0).round().clamp(16384.0, 65535.0) as u16;
        dir16[i].fitted_gain = g;
    }

    let min_g = gains16.iter().copied().fold(f64::INFINITY, f64::min);
    let max_g = gains16.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_r = all_ratios.iter().copied().fold(f64::INFINITY, f64::min);
    let max_r = all_ratios.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let spread_pct = if all_ratios.is_empty() {
        0.0
    } else {
        (max_r / min_r.max(1e-6) - 1.0) * 100.0
    };

    let mean_lat = if all_lat.is_empty() { 0.0 } else { huber_location(&all_lat, 1.0) };
    let sensor_rotation_deg = (-mean_lat).clamp(-12.0, 12.0);

    let mut all_ttk: Vec<f64> = flicks.iter().map(|f| f.ttk_ms).collect();
    let mut all_mic: Vec<f64> = flicks.iter().map(|f| f.micro_ms).collect();
    let one_motion = flicks.iter().filter(|f| f.micro_ms <= 1.0).count();
    let first_hits = session.flick_trials.iter().filter(|t| t.misses == 0).count();

    PureVectorFit {
        n_flicks_valid: flicks.len(),
        n_flicks_total: session.flick_trials.len(),
        n_tracks_valid: tracks.len(),
        dir16: dir16.clone(),
        gains16,
        firmware_q15,
        sensor_rotation_deg,
        anisotropy_pct: (max_g / min_g.max(1e-6) - 1.0) * 100.0,
        dir_ratio_spread_pct: spread_pct,
        mean_abs_overshoot_pct: dir16.iter().map(|d| d.overshoot_pct.abs()).sum::<f64>() / 16.0,
        global_bias_pct,
        recommended_global_scale,
        med_ttk_ms: median(&mut all_ttk),
        med_micro_ms: median(&mut all_mic),
        one_motion_pct: if flicks.is_empty() { 0.0 } else { 100.0 * one_motion as f64 / flicks.len() as f64 },
        first_shot_hit_pct: if session.flick_trials.is_empty() {
            0.0
        } else {
            100.0 * first_hits as f64 / session.flick_trials.len() as f64
        },
    }
}

/// Convert a PureVectorFit directly into a firmware `PureVectorConfig`.
pub fn fit_to_fw_config(fit: &PureVectorFit, include_rotation: bool) -> PureVectorConfig {
    let mut cfg = PureVectorConfig {
        enabled: 1,
        ema_shift: 4,
        idle_reset_us: 15000,
        rot_cos_q14: 16384,
        rot_sin_q14: 0,
        gain_q15: fit.firmware_q15,
    };
    if include_rotation {
        cfg.set_rotation_deg(fit.sensor_rotation_deg);
    }
    cfg
}

/// Compose an existing active firmware curve with a damped residual fit (Round-2 refinement!).
pub fn compose_iterative_refinement(base_q15: [u16; 16], residual_fit: &PureVectorFit, damping: f64) -> [u16; 16] {
    let mut out = [32768u16; 16];
    for i in 0..16 {
        let base_g = base_q15[i] as f64 / 32768.0;
        let res_g = residual_fit.gains16[i].powf(damping.clamp(0.0, 1.0));
        let g = (base_g * res_g).clamp(0.88, 1.14);
        out[i] = (g * 32768.0).round() as u16;
    }
    out
}

/// Interleaved split-half Pearson correlation (r in [-1, 1]) of the zero-mean 16-direction
/// directional log-gain curves across multiple runs. Measures whether directional bias is
/// genuinely repeatable across sessions rather than single-session noise.
pub fn split_half_repeatability(runs: &[AimSession], opts: FitOptions) -> Option<f64> {
    if runs.len() < 2 {
        return None;
    }
    let mut even_sess = AimSession {
        label: "even".into(),
        dpi: runs[0].dpi,
        cm360: runs[0].cm360,
        purevector_was_on: false,
        flick_trials: Vec::new(),
        track_trials: Vec::new(),
    };
    let mut odd_sess = AimSession {
        label: "odd".into(),
        dpi: runs[0].dpi,
        cm360: runs[0].cm360,
        purevector_was_on: false,
        flick_trials: Vec::new(),
        track_trials: Vec::new(),
    };
    for (idx, run) in runs.iter().enumerate() {
        let target = if idx % 2 == 0 { &mut even_sess } else { &mut odd_sess };
        target.flick_trials.extend(run.flick_trials.iter().cloned());
        target.track_trials.extend(run.track_trials.iter().cloned());
    }
    let mut dir_opts = opts;
    dir_opts.adjust_global_sens = false;
    dir_opts.global_scale_override = 1.0;
    let fit_a = fit_purevector(&even_sess, dir_opts);
    let fit_b = fit_purevector(&odd_sess, dir_opts);
    if fit_a.n_flicks_valid < 4 || fit_b.n_flicks_valid < 4 {
        return None;
    }

    let la: Vec<f64> = fit_a.gains16.iter().map(|g| g.ln()).collect();
    let lb: Vec<f64> = fit_b.gains16.iter().map(|g| g.ln()).collect();
    let ma = la.iter().sum::<f64>() / 16.0;
    let mb = lb.iter().sum::<f64>() / 16.0;

    let mut num = 0.0;
    let mut da = 0.0;
    let mut db = 0.0;
    for i in 0..16 {
        let xa = la[i] - ma;
        let xb = lb[i] - mb;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    let denom = (da * db).sqrt();
    if denom < 1e-12 {
        return Some(0.0);
    }
    Some((num / denom).clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_flick(dir_idx: usize, dist_deg: f64, ratio: f64) -> FlickTrial {
        let angle_deg = DIR16_DEGS[dir_idx];
        let rad = angle_deg.to_radians();
        let (ux, uy) = (rad.cos(), rad.sin());
        let s_ball = dist_deg * ratio;
        let mut samples = Vec::new();
        for k in 0..=20 {
            let u = k as f64 / 20.0;
            let s = s_ball * (10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5));
            samples.push([k as f64 * 10.0, s * ux, s * uy]);
        }
        if (ratio - 1.0).abs() > 0.03 {
            for k in 1..=10 {
                samples.push([200.0 + k as f64 * 10.0, s_ball * ux, s_ball * uy]);
            }
            for k in 1..=12 {
                let u = k as f64 / 12.0;
                let s = s_ball + (dist_deg - s_ball) * u;
                samples.push([300.0 + k as f64 * 10.0, s * ux, s * uy]);
            }
        }
        FlickTrial {
            dir_idx,
            angle_deg,
            dist_deg,
            misses: 0,
            samples,
        }
    }

    #[test]
    fn split_half_repeatability_distinguishes_consistent_vs_inverted_runs() {
        let make_run = |sign: f64| -> AimSession {
            let mut flick_trials = Vec::new();
            for d in (0..16).step_by(2) {
                let th = DIR16_DEGS[d].to_radians();
                let ratio = 1.0 + sign * 0.14 * th.sin();
                flick_trials.push(synthetic_flick(d, 12.0, ratio));
            }
            AimSession {
                label: "syn".into(),
                dpi: 1600,
                cm360: 32.0,
                purevector_was_on: false,
                flick_trials,
                track_trials: Vec::new(),
            }
        };

        assert!(split_half_repeatability(&[make_run(1.0)], FitOptions::default()).is_none());

        let r_same = split_half_repeatability(&[make_run(1.0), make_run(1.0)], FitOptions::default()).unwrap();
        assert!(r_same > 0.90, "Expected high repeatability for matching runs, got {r_same}");

        let r_opp = split_half_repeatability(&[make_run(1.0), make_run(-1.0)], FitOptions::default()).unwrap();
        assert!(r_opp < -0.90, "Expected negative repeatability for inverted runs, got {r_opp}");
    }

    #[test]
    fn harmonic_fitter_handles_missing_bins_without_explosion() {
        let mut y_obs = [0.0; 16];
        let mut w = [0.0; 16];
        // Populate only 8 cardinal+diagonal directions (odd bins = 0 weight, simulating 8-dir bursts!)
        for d in (0..16).step_by(2) {
            let th = DIR16_DEGS[d].to_radians();
            y_obs[d] = 0.08 * th.sin(); // +8% at N, -8% at S
            w[d] = 3.0;
        }
        let fitted = fit_harmonic_16(&y_obs, &w, 0.50);
        for &v in &fitted {
            assert!(v.is_finite() && v.abs() < 0.15, "Unexpected fitted log-gain {v}");
        }
        assert!(fitted[4] > 0.04, "North should be boosted: {}", fitted[4]);
        assert!(fitted[12] < -0.04, "South should be reduced: {}", fitted[12]);
        // Smooth interpolation across empty odd bins
        assert!(fitted[2] > 0.0 && fitted[3] > fitted[2] && fitted[4] >= fitted[3] - 0.01);
    }

    #[test]
    fn analyze_flick_recognizes_jittery_one_motion_vs_undershoot_vs_overshoot() {
        // 1. Clean one-motion 12 deg flick sampled with noisy 60-144Hz frame jitter (6..16 ms)
        let mut samples = Vec::new();
        let mut t = 0.0;
        let dts = [8.0, 15.0, 7.0, 14.0, 9.0, 16.0, 6.0, 13.0, 10.0, 12.0, 8.0, 11.0, 9.0, 14.0, 8.0, 10.0, 12.0, 10.0];
        let total_t: f64 = dts.iter().sum();
        for &dt in &dts {
            let u = (t / total_t).clamp(0.0, 1.0);
            // Smooth minimum-jerk S-curve reaching 11.5 deg (near edge of 12 deg target)
            let s = 11.5 * (10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5));
            samples.push([t, s, 0.0]);
            t += dt;
        }
        samples.push([t, 11.5, 0.0]);
        let m1 = analyze_flick(&FlickTrial { dir_idx: 0, angle_deg: 0.0, dist_deg: 12.0, misses: 0, samples }).unwrap();
        assert!(m1.micro_ms < 5.0, "One-motion flick falsely split: micro_ms={}", m1.micro_ms);
        assert!((m1.ratio - 1.0).abs() < 0.05, "Expected ~1.00 ratio, got {}", m1.ratio);

        // 2. Genuine 2-step undershoot: ballistic stops at 9.2 deg (76.7%) for 110ms, then micro-corrects to 12.0
        let mut s2 = Vec::new();
        for k in 0..=20 {
            let u = k as f64 / 20.0;
            let pos = 9.2 * (10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5));
            s2.push([k as f64 * 10.0, pos, 0.0]);
        }
        for k in 1..=10 {
            s2.push([200.0 + k as f64 * 10.0, 9.2, 0.0]); // 100ms pause
        }
        for k in 1..=12 {
            let u = k as f64 / 12.0;
            s2.push([300.0 + k as f64 * 10.0, 9.2 + 2.8 * u, 0.0]);
        }
        let m2 = analyze_flick(&FlickTrial { dir_idx: 0, angle_deg: 0.0, dist_deg: 12.0, misses: 0, samples: s2 }).unwrap();
        assert!(m2.ratio < 0.84, "Should detect undershoot (~0.77), got {}", m2.ratio);
        assert!(m2.micro_ms > 80.0, "Should detect corrective micro phase, got {}", m2.micro_ms);

        // 3. Genuine overshoot: flies to 14.2 deg (118.3%), reverses back to 12.0
        let mut s3 = Vec::new();
        for k in 0..=20 {
            let u = k as f64 / 20.0;
            let pos = 14.2 * (10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5));
            s3.push([k as f64 * 10.0, pos, 0.0]);
        }
        for k in 1..=12 {
            let u = k as f64 / 12.0;
            s3.push([200.0 + k as f64 * 10.0, 14.2 - 2.2 * u, 0.0]);
        }
        let m3 = analyze_flick(&FlickTrial { dir_idx: 0, angle_deg: 0.0, dist_deg: 12.0, misses: 0, samples: s3 }).unwrap();
        assert!(m3.ratio > 1.12, "Should detect overshoot (~1.18), got {}", m3.ratio);
    }
}
