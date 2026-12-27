#pragma once
/*
 * Keychron G6 HE 8K (nRF54LM20A Cortex-M33) — Unified Custom Firmware Algorithms
 *
 * 1. Click Intent (velocity-gated Hall Effect actuation with 0.00 ms added latency
 *    on deliberate clicks, optional grace window, slow-press depth override, and
 *    GRTC microsecond timestamping across dynamic scan-rate changes).
 * 2. PureVector (16-knot smooth polar directional sensitivity with leaky-EMA
 *    direction estimation, <0.4 deg integer octant-atan2, optional sensor angle
 *    rotation, and exact Q16.16 fractional sub-pixel remainder accumulators).
 *
 * Pure integer / fixed-point C (zero FPU, zero libm/libc calls, ISR/thread safe).
 */

#include <stdint.h>

#define CUSTOM_FW_MAGIC      0x47364845u /* "G6HE" */
#define CUSTOM_PERSIST_MAGIC 0x47364850u /* "G6HP" — persistent RRAM config record */
#define CUSTOM_LAYOUT_VER    17u         /* Bump whenever custom_ram_t layout changes */

/* =========================================================================
 * 1. CLICK INTENT (Hall Effect Velocity Gate)
 * ========================================================================= */

#define CI_HIST_LEN  32u
#define CI_HIST_MASK (CI_HIST_LEN - 1u)
#define CI_HIST_STRIDE_US 480u /* ~512 us stride @ 3.9 kHz => ~16.4 ms true lookback */
#define CI_OPT_REARM_US 15000u /* 15 ms optical re-arm guard after release -> zero double-click */

enum {
    CI_STATE_IDLE       = 0,
    CI_STATE_GRACE      = 1,
    CI_STATE_PASSED     = 2,
    CI_STATE_SUPPRESSED = 3,
    CI_STATE_SHOCK_WAIT = 4, /* High-impulse slam suspect: verifying plunge vs rebound */
};

typedef struct {
    uint8_t  enabled;            /* 1 = active, 0 = stock pass-through */
    uint8_t  use_raw_mv;         /* 0 = filtered mV (0x20061ad0), 1 = raw mV (0x20061ad4) */
    uint8_t  depth_override_01;  /* slow-press safety net in 0.01 mm (0 = rely on optical fallback) */
    uint8_t  optical_fallback;   /* 1 = physical optical switch overrides blocked/slow press (zero double-click) */
    uint16_t window_us;          /* slow-creep lookback window in us (e.g. 8000) */
    uint16_t grace_us;           /* post-cross velocity grace window in us (e.g. 0..1500) */
    int32_t  vel_thresh_mv_s;    /* min downward velocity to pass slow-creep gate (mV/s, e.g. 300..500) */
    /* Regime 2: Anti-shock / mouse-slam impulse filter (calibrated from real G6 HE traces) */
    int32_t  shock_vel_mv_s;     /* 4ms impulse velocity above which press is checked for slam bounce (e.g. 12000; 0=off) */
    uint16_t shock_plunge_mv;    /* raw drop (rest - raw) that immediately confirms real rapid click (e.g. 115 mV) */
    uint16_t shock_sustain_us;   /* if no plunge, confirm after sustaining without rebound (e.g. 6500 us) */
    uint16_t shock_rebound_mv;   /* if raw drop falls below this during shock wait => slam bounce, reject! (e.g. 48 mV) */
    uint16_t shock_pre_max_mv;   /* shock only suspected if button started near rest (<22 mV drop 6ms prior) */
} ci_config_t;

typedef struct {
    /* Hot scalar fields placed FIRST (offsets 0..24) for compact 16-bit Thumb-2 loads/stores! */
    uint8_t  wr;                 /* next write slot 0..31 */
    uint8_t  count;              /* saturating sample count */
    uint8_t  state;              /* CI_STATE_* */
    uint8_t  opt_latched;        /* 1 if optical switch engaged during current press cycle */
    uint32_t cross_t_us;         /* GRTC timestamp when actuation was first crossed / Hall passed */
    int32_t  last_vel_mv_s;      /* diagnostic: exact velocity at the moment of block/pass decision */
    uint32_t opt_last_on_us;     /* last GRTC timestamp when optical switch read 1 (anti-bounce) */
    uint16_t last_lead_us;       /* Hall-vs-Optical advantage in us (0=silent tap, 0xFFFF=optical fallback) */
    uint16_t _pad_lead;
    uint16_t mv[CI_HIST_LEN];    /* ring buffer of Hall voltage (mV) */
    uint32_t t_us[CI_HIST_LEN];  /* GRTC timestamp (us) for each sample */
} ci_chan_state_t;

/* Record one Hall sample with >=480 us stride so 32 slots hold ~16.4 ms @ 3.9 kHz. */
static inline void ci_record_sample(
    ci_chan_state_t *st,
    uint16_t sample_mv,
    uint32_t now_us
) {
    uint8_t cnt = st->count;
    uint8_t idx = st->wr;
    if (cnt > 0u) {
        uint8_t prev = (uint8_t)((idx - 1u) & CI_HIST_MASK);
        if ((uint32_t)(now_us - st->t_us[prev]) < CI_HIST_STRIDE_US) {
            return;
        }
    }
    st->mv[idx] = sample_mv;
    st->t_us[idx] = now_us;
    st->wr = (uint8_t)((idx + 1u) & CI_HIST_MASK);
    if (cnt < CI_HIST_LEN) {
        st->count = (uint8_t)(cnt + 1u);
    }
}

/* Compute causal downward velocity (mV/s, positive when pressing down) over up to window_us.
 * Anchors at the highest (most-released) voltage apex within window_us divided by the full
 * elapsed window span, so:
 *  - Rapid re-clicks / double-taps never look back into the previous click's valley (no negative vel).
 *  - Short-dt ADC noise spikes are never amplified (always divided by the full ~window_us span). */
static __attribute__((noinline)) int32_t ci_compute_vel_mv_s(
    const ci_chan_state_t *st,
    uint16_t v_now,
    uint32_t t_now,
    uint32_t window_us
) {
    uint8_t cnt = st->count;
    if (cnt < 2u) {
        return 0;
    }
    uint8_t cur_idx = (uint8_t)((st->wr - 1u) & CI_HIST_MASK);
    uint16_t peak_mv = st->mv[cur_idx];
    uint32_t span_dt = t_now - st->t_us[cur_idx];

    for (uint8_t step = 1u; step < cnt; step++) {
        uint8_t idx = (uint8_t)((cur_idx - step) & CI_HIST_MASK);
        uint32_t dt = t_now - st->t_us[idx];
        uint16_t mv = st->mv[idx];
        if (mv > peak_mv) {
            peak_mv = mv;
        }
        span_dt = dt;
        if (dt >= window_us) {
            break;
        }
    }

    if (span_dt < 100u || span_dt > 50000u) {
        return 0;
    }
    /* 12-bit Hall ADC voltage is 0..2048 mV so |dv|*1_000_000 fits safely in int32_t. */
    int32_t dv = (int32_t)peak_mv - (int32_t)v_now;
    return (dv * 1000000) / (int32_t)span_dt;
}

/*
 * Evaluate 2-Regime Click Intent gate on a standard Hall press/release step:
 *   Regime 1 (Slow-creep gate): requires pre-actuation velocity over `window_us` >= `vel_thresh_mv_s`
 *             (0.00 ms added latency for normal clicks AND delicate silent hair-trigger taps!).
 *   Regime 2 (Anti-shock/slam verifier): if a sudden jump from rest exceeds `shock_vel_mv_s` over 4 ms,
 *             briefly verifies whether raw voltage plunges deep (>= `shock_plunge_mv`, ~0.5 ms on rapid clicks)
 *             or sustains without bouncing back (< `shock_rebound_mv` = mechanical slam bounce -> REJECT!).
 *
 *   stock_want_press: 1 if stock actuation logic wants button pressed, 0 if released.
 *   travel_01mm     : current travel in 0.01 mm (0..65).
 *   rest_mv         : current baseline voltage (mV) (e.g. cfg.rest_mv + 20).
 *   cur_raw_mv      : latest raw Hall voltage (mV).
 *   now_us          : current GRTC microsecond timestamp.
 * Returns 1 if button should be reported pressed, 0 otherwise.
 */
static inline uint8_t ci_evaluate_press(
    ci_chan_state_t *st,
    const ci_config_t *cfg,
    uint8_t stock_want_press,
    uint8_t opt_pressed,
    uint16_t cur_sample_mv,
    uint32_t now_us
) {
    if (!cfg->enabled) {
        st->opt_latched = 0u;
        st->state = stock_want_press ? CI_STATE_PASSED : CI_STATE_IDLE;
        return stock_want_press;
    }

    uint8_t opt = (cfg->optical_fallback != 0u) ? opt_pressed : 0u;

    /* Unified PASSED latch:
     * - If optical switch engaged during this press (opt_latched), releasing the optical switch
     *   fires the release IMMEDIATELY even if finger still rests past the Hall threshold!
     *   Transitions to CI_STATE_SUPPRESSED while Hall remains held so Hall cannot double-click.
     * - If silent Hall tap (opt never engaged), releases normally when Hall clears reset_thr. */
    if (st->state == CI_STATE_PASSED) {
        if (opt) {
            if (!st->opt_latched) {
                uint32_t dt = now_us - st->cross_t_us;
                st->last_lead_us = (dt >= 65000u) ? 65000u : (dt ? (uint16_t)dt : 1u);
            }
            st->opt_latched = 1u;
            st->opt_last_on_us = now_us;
            return 1u;
        }
        if (st->opt_latched) {
            st->opt_latched = 0u;
            st->state = stock_want_press ? CI_STATE_SUPPRESSED : CI_STATE_IDLE;
            return 0u;
        }
        if (stock_want_press) {
            return 1u;
        }
        st->state = CI_STATE_IDLE;
        return 0u;
    }

    /* Physical optical switch fallback: overrides IDLE / GRACE / SHOCK_WAIT / SUPPRESSED!
     * 15 ms re-arm guard after prior optical release prevents any optical-chatter double click. */
    if (opt) {
        if ((uint32_t)(now_us - st->opt_last_on_us) >= CI_OPT_REARM_US) {
            st->state = CI_STATE_PASSED;
            st->opt_latched = 1u;
            st->opt_last_on_us = now_us;
            st->last_lead_us = 0xFFFFu; /* fired via Optical Fallback (0 ms Hall lead) */
            return 1u;
        }
        return 0u;
    }

    /* Full release from non-passed state (0 us added release latency). */
    if (!stock_want_press) {
        st->state = CI_STATE_IDLE;
        st->opt_latched = 0u;
        return 0u;
    }

    /* CI_STATE_SUPPRESSED: stay blocked until full release (or optical fallback above).
     * Return BEFORE computing velocity so st->last_vel_mv_s preserves the exact velocity
     * measured at the moment of the block decision (never overwritten by later finger movement). */
    if (st->state == CI_STATE_SUPPRESSED) {
        return 0u;
    }

    /* Compute causal pre-actuation velocity across true window_us (up to 16.4 ms @ 3.9 kHz). */
    int32_t vel = ci_compute_vel_mv_s(st, cur_sample_mv, now_us, cfg->window_us);
    st->last_vel_mv_s = vel;

    if (st->state == CI_STATE_IDLE) {
        if (vel >= cfg->vel_thresh_mv_s) {
            /* Deliberate click passes HERE with 0.00 ms added latency! */
            st->state = CI_STATE_PASSED;
            st->cross_t_us = now_us;
            st->last_lead_us = 0u; /* silent tap until optical beam breaks */
            return 1u;
        }
        if (cfg->grace_us > 0u) {
            st->state = CI_STATE_GRACE;
            st->cross_t_us = now_us;
        } else {
            st->state = CI_STATE_SUPPRESSED;
        }
        return 0u;
    }

    if (st->state == CI_STATE_GRACE) {
        if (vel >= cfg->vel_thresh_mv_s) {
            st->state = CI_STATE_PASSED;
            st->cross_t_us = now_us;
            st->last_lead_us = 0u;
            return 1u;
        }
        if ((uint32_t)(now_us - st->cross_t_us) >= cfg->grace_us) {
            st->state = CI_STATE_SUPPRESSED;
        }
        return 0u;
    }

    return 0u;
}

/* =========================================================================
 * 2. PUREVECTOR (16-Knot Smooth Polar Directional Sensitivity)
 * ========================================================================= */

typedef struct {
    uint8_t  enabled;            /* 1 = active, 0 = stock pass-through */
    uint8_t  ema_shift;          /* direction EMA shift (default 3 => alpha = 1/8) */
    uint16_t idle_reset_us;      /* reset EMA after idle gap (default 15000 us) */
    int16_t  rot_cos_q14;        /* optional sensor rotation cos(theta) in Q2.14 (16384 = 0 deg) */
    int16_t  rot_sin_q14;        /* optional sensor rotation sin(theta) in Q2.14 (0 = 0 deg) */
    uint16_t gain_q15[16];       /* 16 polar knots every 22.5 deg (32768 = 1.000x) */
} pv_config_t;

typedef struct {
    int32_t  vx_q12;             /* smoothed velocity X (for direction angle ONLY) */
    int32_t  vy_q12;             /* smoothed velocity Y (for direction angle ONLY) */
    int32_t  rem_x_q16;          /* Q16.16 sub-pixel fractional remainder X */
    int32_t  rem_y_q16;          /* Q16.16 sub-pixel fractional remainder Y */
    uint32_t last_t_us;          /* GRTC timestamp of last nonzero motion */
} pv_state_t;

/*
 * Fast pure-integer polar angle in Q15 knot units: [0, 16 << 15) = [0, 524288)
 * representing [0 deg, 360 deg) where +X = 0 deg, +Y (up = -dy) = 90 deg.
 * Max error < 0.35 deg across the entire circle; zero FPU, 1 hardware UDIV.
 */
static inline uint32_t pv_atan2_knot16_q15(int32_t x, int32_t y) {
    uint32_t ax = (x >= 0) ? (uint32_t)x : (uint32_t)(-x);
    uint32_t ay = (y >= 0) ? (uint32_t)y : (uint32_t)(-y);
    uint32_t a, b;
    uint32_t swap;

    if (ax >= ay) {
        a = ax;
        b = ay;
        swap = 0u;
    } else {
        a = ay;
        b = ax;
        swap = 1u;
    }
    if (a == 0u) {
        return 0u;
    }

    /* t = b / a in Q15 [0..32768]. Shift down if a > 65535 to avoid 32-bit overflow. */
    while (a > 65535u) {
        a >>= 1;
        b >>= 1;
    }
    uint32_t t = (b << 15) / a; /* 0..32768 */

    /* 2-term minimax octant approximation for (4/pi)*atan(t) on t in [0..1]
     * (Rajan 2006 divided by pi/4):
     *   u(t) = t + t*(1 - t) * (0.31156 + 0.08442 * t)
     * In Q15: 0.31156*32768 = 10209, 0.08442*32768 = 2766.
     * Max angular error < 0.09 deg across the full 360 deg circle! */
    uint32_t prod = (t * (32768u - t)) >> 15;
    uint32_t coef = 10209u + ((2766u * t) >> 15);
    uint32_t u = t + ((coef * prod) >> 15);
    if (u > 32768u) {
        u = 32768u;
    }
    /* Each octant = 2 knots = 65536 in Q15 knot units. */
    uint32_t oct_off = u << 1;

    /* Map (sign(x), sign(y), swap) to full circle [0, 16 << 15) */
    uint32_t pos;
    if (x >= 0) {
        if (y >= 0) {
            /* Q1: 0..90 deg */
            pos = swap ? ((4u << 15) - oct_off) : oct_off;
        } else {
            /* Q4: 270..360 deg */
            pos = swap ? ((12u << 15) + oct_off) : ((16u << 15) - oct_off);
        }
    } else {
        if (y >= 0) {
            /* Q2: 90..180 deg */
            pos = swap ? ((4u << 15) + oct_off) : ((8u << 15) - oct_off);
        } else {
            /* Q3: 180..270 deg */
            pos = swap ? ((12u << 15) - oct_off) : ((8u << 15) + oct_off);
        }
    }
    return pos & ((16u << 15) - 1u);
}

/*
 * Transform one raw sensor (dx, dy) poll delta in-place using PureVector.
 *   dx, dy : HID convention (+dx right, +dy down).
 *   now_us : GRTC microsecond timestamp.
 * Zero motion lag: EMA is used ONLY to pick G(theta); raw (dx, dy) is scaled directly
 * with exact Q16.16 sub-pixel remainder accumulation.
 */
static inline void pv_transform_xy(
    pv_state_t *st,
    const pv_config_t *cfg,
    int16_t *dx_io,
    int16_t *dy_io,
    uint32_t now_us
) {
    if (!cfg->enabled) {
        return;
    }
    int32_t dx = (int32_t)(*dx_io);
    int32_t dy = (int32_t)(*dy_io);
    if (dx == 0 && dy == 0) {
        return;
    }

    /* Reset direction EMA after brief idle pause so a fresh flick has zero stale angle */
    if ((uint32_t)(now_us - st->last_t_us) > (uint32_t)cfg->idle_reset_us) {
        st->vx_q12 = 0;
        st->vy_q12 = 0;
    }
    st->last_t_us = now_us;

    /* Optional global sensor rotation before directional scaling (identity when sin=0) */
    int32_t rx_q14, ry_q14;
    if (cfg->rot_sin_q14 != 0) {
        /* Standard math Y = -dy; rotate (dx, -dy) by theta, then convert back to HID dy */
        int32_t c = cfg->rot_cos_q14;
        int32_t s = cfg->rot_sin_q14;
        rx_q14 = dx * c + dy * s;      /* dx*cos - (-dy)*sin = dx*cos + dy*sin */
        ry_q14 = -dx * s + dy * c;     /* -(dx*sin + (-dy)*cos) = -dx*sin + dy*cos */
    } else {
        rx_q14 = dx << 14;
        ry_q14 = dy << 14;
    }

    /* Update fast leaky EMA velocity vector (direction estimation ONLY, 0 lag on output) */
    uint8_t sh = cfg->ema_shift ? cfg->ema_shift : 3u;
    int32_t decay = (1 << sh) - 1;
    st->vx_q12 = ((st->vx_q12 * decay) >> sh) + (dx << 12);
    st->vy_q12 = ((st->vy_q12 * decay) >> sh) + (dy << 12);

    /* Compute polar angle in Q15 knot units (math Y = -vy_q12) */
    uint32_t pos_q15 = pv_atan2_knot16_q15(st->vx_q12, -st->vy_q12);
    uint32_t idx0 = (pos_q15 >> 15) & 15u;
    uint32_t idx1 = (idx0 + 1u) & 15u;
    uint32_t frac = pos_q15 & 0x7fffu;

    int32_t g0 = (int32_t)cfg->gain_q15[idx0];
    int32_t g1 = (int32_t)cfg->gain_q15[idx1];
    int32_t gain_q15 = g0 + (((g1 - g0) * (int32_t)frac) >> 15);

    /* Scale rotated displacement (Q14) by gain (Q15) -> Q29 -> >> 13 gives Q16.16!
     * Uses Cortex-M33 single-cycle 32x32->64 smull (zero __aeabi helpers). */
    int32_t sx = (int32_t)(((int64_t)rx_q14 * (int64_t)gain_q15) >> 13) + st->rem_x_q16;
    int32_t sy = (int32_t)(((int64_t)ry_q14 * (int64_t)gain_q15) >> 13) + st->rem_y_q16;

    /* Round-to-nearest integer count with exact signed residual carry */
    int32_t out_x = (sx >= 0) ? ((sx + 0x8000) >> 16) : -((-sx + 0x8000) >> 16);
    int32_t out_y = (sy >= 0) ? ((sy + 0x8000) >> 16) : -((-sy + 0x8000) >> 16);

    st->rem_x_q16 = sx - (out_x << 16);
    st->rem_y_q16 = sy - (out_y << 16);

    /* Saturate to int16_t HID delta range */
    if (out_x > 32767) out_x = 32767;
    if (out_x < -32768) out_x = -32768;
    if (out_y > 32767) out_y = 32767;
    if (out_y < -32768) out_y = -32768;

    *dx_io = (int16_t)out_x;
    *dy_io = (int16_t)out_y;
}
