//! Playful, high-craft visual effects engine for MegaStrike HE Studio:
//! - Hall Strike: fractal branching lightning storm through the background dot matrix + paddle arc
//! - SUPERSNIPE: sniper scope reticle lock-on, bullet tracer, muzzle flash, sparks + living burning text
//! - Polar Aim: 360° polar radar sweep, 16-direction compass spokes & aurora wave in the dot matrix + aurora sheen

use crate::ui::theme::cad_sensor_screen_pos;
use egui::{
    Align2, Color32, ColorImage, Context, FontId, LayerId, Order, Pos2, Rect, Sense, Shape,
    Stroke, TextureHandle, TextureOptions, Ui, Vec2,
};
use std::time::Instant;

/// A single line segment of a procedural lightning bolt.
#[derive(Clone, Copy)]
pub struct LightningSeg {
    pub a: Pos2,
    pub b: Pos2,
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
    /// Normalized arrival order along the bolt (0.0 = start, 1.0 = tip).
    pub order: f32,
    /// Visual thickness/energy multiplier (1.0 = main trunk, 0.45..0.75 = fork).
    pub weight: f32,
    /// Subtle color shift (0.0 = electric cyan-blue, 1.0 = plasma violet).
    pub violet_mix: f32,
}

impl LightningSeg {
    fn new(a: Pos2, b: Pos2, order: f32, weight: f32, violet_mix: f32) -> Self {
        Self {
            a,
            b,
            min_x: a.x.min(b.x),
            max_x: a.x.max(b.x),
            min_y: a.y.min(b.y),
            max_y: a.y.max(b.y),
            order,
            weight,
            violet_mix,
        }
    }
}

struct LightningBolt {
    born: Instant,
    delay: f32,
    duration: f32,
    segs: Vec<LightningSeg>,
    /// Bounding box across all segments for fast dot-row rejection.
    bb_min: Pos2,
    bb_max: Pos2,
}

#[derive(Clone, Copy)]
struct Spark {
    angle: f32,
    speed: f32,
    size: f32,
    drag: f32,
    life: f32,
    heat_bias: f32,
}

struct SnipeBurst {
    born: Instant,
    target: Pos2,
    tracer_from: Pos2,
    sparks: Vec<Spark>,
    seed: u32,
}

struct PolarSweep {
    born: Instant,
    duration: f32,
    start_angle: f32,
}

struct HeatPulse {
    born: Instant,
    origin: Pos2,
    duration: f32,
}

/// Active dot-matrix FX snapshot passed into `draw_magnetic_dot_matrix`.
pub struct DotMatrixFx {
    pub lightning_segs: Vec<(LightningSeg, f32)>, // (segment, live_intensity)
    pub lightning_bb_min: Pos2,
    pub lightning_bb_max: Pos2,
    pub lightning_flash: f32, // global CAD x-ray flash (0..1)
    pub polar_sweeps: Vec<DotPolarSweep>,
    pub heat_pulses: Vec<DotHeatPulse>,
}

impl Default for DotMatrixFx {
    fn default() -> Self {
        Self {
            lightning_segs: Vec::new(),
            lightning_bb_min: Pos2::new(f32::INFINITY, f32::INFINITY),
            lightning_bb_max: Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY),
            lightning_flash: 0.0,
            polar_sweeps: Vec::new(),
            heat_pulses: Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct DotPolarSweep {
    pub origin: Pos2,
    pub progress: f32,    // 0..1
    pub sweep_angle: f32, // radians
    pub max_radius: f32,
    pub fade: f32,
}

#[derive(Clone, Copy)]
pub struct DotHeatPulse {
    pub origin: Pos2,
    pub radius: f32,
    pub fade: f32,
}

/// Central visual-FX controller held on `MegaStrikeApp`.
pub struct StudioFx {
    start_time: Instant,
    canvas_rect: Rect,
    rng: u64,
    lightning_bolts: Vec<LightningBolt>,
    snipe_bursts: Vec<SnipeBurst>,
    polar_sweeps: Vec<PolarSweep>,
    heat_pulses: Vec<HeatPulse>,
    hall_flash_t0: Option<Instant>,
    polar_bloom_t0: Option<Instant>,
    ambient_frame_active: bool,
    easter_cycle: usize,
    fire_tex: Option<TextureHandle>,
    fire_pixels: Vec<Color32>,
    fire_last_frame_s: f32,
}

impl Default for StudioFx {
    fn default() -> Self {
        Self {
            start_time: Instant::now(),
            canvas_rect: Rect::from_min_size(Pos2::new(210.0, 0.0), Vec2::new(1030.0, 820.0)),
            rng: 0x5EED_CAFE_BABE_1337,
            lightning_bolts: Vec::new(),
            snipe_bursts: Vec::new(),
            polar_sweeps: Vec::new(),
            heat_pulses: Vec::new(),
            hall_flash_t0: None,
            polar_bloom_t0: None,
            ambient_frame_active: false,
            easter_cycle: 0,
            fire_tex: None,
            fire_pixels: Vec::new(),
            fire_last_frame_s: -1.0,
        }
    }
}

impl StudioFx {
    pub fn begin_frame(&mut self, canvas_rect: Rect) {
        self.canvas_rect = canvas_rect;
        self.ambient_frame_active = false;
        let now = Instant::now();

        self.lightning_bolts
            .retain(|b| now.duration_since(b.born).as_secs_f32() < b.delay + b.duration);
        self.snipe_bursts
            .retain(|s| now.duration_since(s.born).as_secs_f32() < 0.92);
        self.polar_sweeps
            .retain(|p| now.duration_since(p.born).as_secs_f32() < p.duration);
        self.heat_pulses
            .retain(|h| now.duration_since(h.born).as_secs_f32() < h.duration);
        if let Some(t0) = self.hall_flash_t0 {
            if now.duration_since(t0).as_secs_f32() > 0.85 {
                self.hall_flash_t0 = None;
            }
        }
        if let Some(t0) = self.polar_bloom_t0 {
            if now.duration_since(t0).as_secs_f32() > 1.1 {
                self.polar_bloom_t0 = None;
            }
        }
    }

    pub fn time_s(&self) -> f32 {
        self.start_time.elapsed().as_secs_f32()
    }

    pub fn mark_ambient_active(&mut self) {
        self.ambient_frame_active = true;
    }

    pub fn has_burst_active(&self) -> bool {
        !self.lightning_bolts.is_empty()
            || !self.snipe_bursts.is_empty()
            || !self.polar_sweeps.is_empty()
            || !self.heat_pulses.is_empty()
            || self.hall_flash_t0.is_some()
            || self.polar_bloom_t0.is_some()
    }

    pub fn needs_ambient_repaint(&self) -> bool {
        self.ambient_frame_active
    }

    pub fn hall_flash_age(&self) -> Option<f32> {
        self.hall_flash_t0.map(|t| t.elapsed().as_secs_f32())
    }

    pub fn polar_bloom_age(&self) -> Option<f32> {
        self.polar_bloom_t0.map(|t| t.elapsed().as_secs_f32())
    }

    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn next_signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    /// Trigger Hall Strike lightning storm across the background dot matrix!
    pub fn trigger_hall_strike(&mut self, origin_hint: Option<Pos2>) {
        let r = self.canvas_rect;
        let now = Instant::now();
        self.hall_flash_t0 = Some(now);

        // Primary dramatic bolt: arcs from upper-right / near toggle across the dot matrix down-left
        let start1 = origin_hint
            .map(|p| Pos2::new(p.x.clamp(r.left() + 60.0, r.right() - 40.0), r.top() + 8.0))
            .unwrap_or_else(|| Pos2::new(r.left() + r.width() * 0.78, r.top() + 10.0));
        let mid1 = origin_hint.unwrap_or_else(|| Pos2::new(r.left() + r.width() * 0.65, r.top() + r.height() * 0.28));
        let end1 = Pos2::new(
            r.left() + r.width() * (0.14 + self.next_f32() * 0.24),
            r.bottom() - 12.0,
        );

        let mut segs1 = Vec::with_capacity(96);
        self.subdivide_bolt(start1, mid1, 0.0, 0.32, 34.0, 1.0, 0.12, 4, &mut segs1);
        self.subdivide_bolt(mid1, end1, 0.32, 1.0, 68.0, 1.0, 0.28, 5, &mut segs1);

        // Add dramatic forked side branches shooting across the visible lower/side dot matrix
        let main_snapshot = segs1.clone();
        for (idx, seg) in main_snapshot.iter().enumerate() {
            if idx % 6 == 2 && seg.order > 0.16 && seg.order < 0.88 {
                let side = if (idx / 6) % 2 == 0 { 1.0 } else { -1.0 };
                let branch_len = 130.0 + self.next_f32() * 190.0;
                let angle = (0.45 + self.next_f32() * 0.85) * side + 1.05;
                let tip = Pos2::new(
                    (seg.a.x + angle.cos() * branch_len).clamp(r.left() + 10.0, r.right() - 10.0),
                    (seg.a.y + angle.sin().abs() * branch_len * 0.90).clamp(r.top() + 10.0, r.bottom() - 10.0),
                );
                let violet = if side > 0.0 { 0.85 } else { 0.15 };
                self.subdivide_bolt(seg.a, tip, seg.order, (seg.order + 0.26).min(1.0), 36.0, 0.68, violet, 3, &mut segs1);
            }
        }
        self.push_bolt(now, 0.0, 0.96, segs1);

        // Secondary counter-arc (staggered 130ms re-strike): arcs across the canvas into the open lower dot matrix
        let start2 = Pos2::new(
            r.left() + r.width() * (0.18 + self.next_f32() * 0.22),
            r.top() + 14.0,
        );
        let end2 = Pos2::new(
            r.left() + r.width() * (0.72 + self.next_f32() * 0.22),
            r.bottom() - 16.0,
        );
        let mut segs2 = Vec::with_capacity(84);
        self.subdivide_bolt(start2, end2, 0.0, 1.0, 68.0, 0.90, 0.65, 5, &mut segs2);
        // Horizontal lower-canvas arc so the open dot field beneath the cards crackles dramatically
        let low_l = Pos2::new(r.left() + r.width() * 0.10, r.top() + r.height() * (0.66 + self.next_f32() * 0.14));
        let low_r = Pos2::new(r.left() + r.width() * 0.90, r.top() + r.height() * (0.62 + self.next_f32() * 0.20));
        self.subdivide_bolt(low_l, low_r, 0.15, 0.95, 48.0, 0.78, 0.35, 4, &mut segs2);
        let snap2 = segs2.clone();
        for (idx, seg) in snap2.iter().enumerate() {
            if idx % 9 == 4 && seg.order > 0.22 && seg.order < 0.82 {
                let branch_len = 115.0 + self.next_f32() * 145.0;
                let dir_x = if idx % 2 == 0 { 1.0 } else { -1.0 };
                let tip = Pos2::new(
                    (seg.a.x + dir_x * branch_len).clamp(r.left() + 12.0, r.right() - 12.0),
                    (seg.a.y + branch_len * 0.65).clamp(r.top() + 12.0, r.bottom() - 12.0),
                );
                self.subdivide_bolt(seg.a, tip, seg.order, (seg.order + 0.24).min(1.0), 30.0, 0.56, 0.2, 3, &mut segs2);
            }
        }
        self.push_bolt(now, 0.13, 0.84, segs2);
    }

    fn push_bolt(&mut self, born: Instant, delay: f32, duration: f32, segs: Vec<LightningSeg>) {
        if segs.is_empty() {
            return;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for s in &segs {
            min_x = min_x.min(s.min_x);
            min_y = min_y.min(s.min_y);
            max_x = max_x.max(s.max_x);
            max_y = max_y.max(s.max_y);
        }
        self.lightning_bolts.push(LightningBolt {
            born,
            delay,
            duration,
            segs,
            bb_min: Pos2::new(min_x, min_y),
            bb_max: Pos2::new(max_x, max_y),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn subdivide_bolt(
        &mut self,
        a: Pos2,
        b: Pos2,
        ord0: f32,
        ord1: f32,
        jitter: f32,
        weight: f32,
        violet_mix: f32,
        depth: u8,
        out: &mut Vec<LightningSeg>,
    ) {
        if depth == 0 {
            out.push(LightningSeg::new(a, b, (ord0 + ord1) * 0.5, weight, violet_mix));
            return;
        }
        let d = b - a;
        let len = d.length().max(1.0);
        let perp = Vec2::new(-d.y / len, d.x / len);
        let mid = Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
            + perp * (self.next_signed() * jitter);
        let ord_m = (ord0 + ord1) * 0.5;
        self.subdivide_bolt(a, mid, ord0, ord_m, jitter * 0.56, weight, violet_mix, depth - 1, out);
        self.subdivide_bolt(mid, b, ord_m, ord1, jitter * 0.56, weight, violet_mix, depth - 1, out);
    }

    /// Trigger SUPERSNIPE reticle lock-on, bullet tracer, muzzle flash, spark burst + fiery dot-matrix heatwave!
    pub fn trigger_supersnipe(&mut self, target: Pos2, tracer_from: Option<Pos2>) {
        let now = Instant::now();
        let mut sparks = Vec::with_capacity(20);
        for i in 0..20 {
            let base_angle = (i as f32 / 20.0) * std::f32::consts::TAU + self.next_signed() * 0.22;
            sparks.push(Spark {
                angle: base_angle,
                speed: 85.0 + self.next_f32() * 195.0,
                size: 1.4 + self.next_f32() * 2.2,
                drag: 2.6 + self.next_f32() * 2.2,
                life: 0.34 + self.next_f32() * 0.30,
                heat_bias: self.next_f32(),
            });
        }
        let from = tracer_from.unwrap_or_else(|| Pos2::new(target.x - 260.0, target.y - 24.0));
        let seed = (self.rng & 0xFFFF_FFFF) as u32;
        self.snipe_bursts.push(SnipeBurst {
            born: now,
            target,
            tracer_from: from,
            sparks,
            seed,
        });
        // Fiery heatwave shock-ring in the background dot matrix synced with the shot impact
        self.heat_pulses.push(HeatPulse {
            born: now,
            origin: target,
            duration: 0.78,
        });
    }

    /// Trigger Polar Aim 360° radar sweep + 16-spoke compass + aurora wave radiating
    /// straight out of the background CT scan's optical mouse sensor!
    pub fn trigger_polar_aim(&mut self, _origin_hint: Option<Pos2>) {
        let now = Instant::now();
        self.polar_bloom_t0 = Some(now);
        self.polar_sweeps.push(PolarSweep {
            born: now,
            duration: 1.65,
            start_angle: -std::f32::consts::FRAC_PI_2, // start pointing North along the mouse axis
        });
    }

    /// Fun Easter egg when clicking the MEGASTRIKE wordmark in the sidebar!
    pub fn trigger_logo_easter_egg(&mut self) {
        let r = self.canvas_rect;
        match self.easter_cycle % 3 {
            0 => self.trigger_hall_strike(Some(Pos2::new(r.left() + r.width() * 0.72, r.top() + 130.0))),
            1 => self.trigger_polar_aim(Some(r.center())),
            _ => self.trigger_supersnipe(
                Pos2::new(r.center().x + 120.0, r.top() + 200.0),
                Some(Pos2::new(r.left() + 80.0, r.top() + 190.0)),
            ),
        }
        self.easter_cycle = self.easter_cycle.wrapping_add(1);
    }

    /// Build the per-frame dot-matrix FX payload for `draw_magnetic_dot_matrix`.
    pub fn build_dot_matrix_fx(&self) -> DotMatrixFx {
        let now = Instant::now();
        let mut out = DotMatrixFx::default();

        // 1. Lightning bolts
        let mut max_flash = 0.0_f32;
        for bolt in &self.lightning_bolts {
            let elapsed = now.duration_since(bolt.born).as_secs_f32() - bolt.delay;
            if elapsed < 0.0 || elapsed >= bolt.duration {
                continue;
            }
            let t = elapsed / bolt.duration;
            // Fast propagation (0..0.11) then electric double-flicker & glowing afterburn
            let travel = (elapsed / 0.085).clamp(0.0, 1.0);
            let flicker = if t < 0.14 {
                1.0
            } else if t < 0.24 {
                0.45 + 0.55 * ((elapsed * 95.0).sin() * 0.5 + 0.5)
            } else if t < 0.34 {
                0.96
            } else {
                let d = ((t - 0.34) / 0.66).clamp(0.0, 1.0);
                (1.0 - d) * (1.0 - d) * (0.82 + 0.18 * (elapsed * 55.0).sin())
            };

            if flicker > 0.02 {
                let pad = 48.0;
                out.lightning_bb_min.x = out.lightning_bb_min.x.min(bolt.bb_min.x - pad);
                out.lightning_bb_min.y = out.lightning_bb_min.y.min(bolt.bb_min.y - pad);
                out.lightning_bb_max.x = out.lightning_bb_max.x.max(bolt.bb_max.x + pad);
                out.lightning_bb_max.y = out.lightning_bb_max.y.max(bolt.bb_max.y + pad);
                max_flash = max_flash.max(flicker * (1.0 - t * 0.65));

                for seg in &bolt.segs {
                    if seg.order <= travel + 0.05 {
                        let head_boost = if (travel - seg.order).abs() < 0.12 && travel < 1.0 {
                            1.35
                        } else {
                            1.0
                        };
                        out.lightning_segs.push((*seg, flicker * head_boost));
                    }
                }
            }
        }
        out.lightning_flash = max_flash.clamp(0.0, 1.0);

        // 2. Polar Aim 360° radar sweeps (always locked to the CT scan's optical mouse sensor!)
        let diag = self.canvas_rect.width().hypot(self.canvas_rect.height()).max(500.0);
        let sensor_pos = cad_sensor_screen_pos(self.canvas_rect);
        for sw in &self.polar_sweeps {
            let elapsed = now.duration_since(sw.born).as_secs_f32();
            if elapsed >= sw.duration {
                continue;
            }
            let p = (elapsed / sw.duration).clamp(0.0, 1.0);
            // Ease-out-cubic rotation over a full 360° + 45° settle
            let ease = 1.0 - (1.0 - p).powi(3);
            let sweep_angle = sw.start_angle + ease * (std::f32::consts::TAU * 1.12);
            let fade_in = (p / 0.08).clamp(0.0, 1.0);
            let fade_out = (1.0 - ((p - 0.68) / 0.32).clamp(0.0, 1.0)).powi(2);
            out.polar_sweeps.push(DotPolarSweep {
                origin: sensor_pos,
                progress: p,
                sweep_angle,
                max_radius: diag * 1.12,
                fade: fade_in * fade_out,
            });
        }

        // 3. SUPERSNIPE fiery heatwave pulses (fires right at shot impact t=0.22s!)
        for hp in &self.heat_pulses {
            let elapsed = now.duration_since(hp.born).as_secs_f32() - 0.21;
            if elapsed < 0.0 || elapsed >= hp.duration - 0.21 {
                continue;
            }
            let dur = (hp.duration - 0.21).max(0.1);
            let t = (elapsed / dur).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - t).powi(2);
            out.heat_pulses.push(DotHeatPulse {
                origin: hp.origin,
                radius: 18.0 + ease * 620.0,
                fade: (1.0 - t) * (1.0 - t),
            });
        }

        out
    }

    /// Paint foreground overlay FX (sniper scope reticle lock-on, bullet tracer, muzzle flash, spark shower).
    pub fn draw_foreground(&self, ctx: &Context) {
        if self.snipe_bursts.is_empty() {
            return;
        }
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, egui::Id::new("megastrike_fx_overlay")));
        let now = Instant::now();

        for burst in &self.snipe_bursts {
            let t = now.duration_since(burst.born).as_secs_f32();
            draw_snipe_burst(&painter, burst, t);
        }
    }

    /// Generate/update the silky procedural 2D turbulent FBM fire texture for SUPERSNIPE.
    fn update_fire_texture(&mut self, ctx: &Context, time_s: f32) -> TextureHandle {
        const FW: usize = 136;
        const FH: usize = 48;

        // Avoid recomputing twice within the same frame
        if (time_s - self.fire_last_frame_s).abs() < 0.004 {
            if let Some(tex) = &self.fire_tex {
                return tex.clone();
            }
        }
        self.fire_last_frame_s = time_s;
        if self.fire_pixels.len() != FW * FH {
            self.fire_pixels.resize(FW * FH, Color32::TRANSPARENT);
        }

        // Normalized text region inside the fire quad:
        // pad_x = 12% each side, pad_bot = 10%, text_h = 34%, flame rise = 56% above text
        const U_PAD: f32 = 0.11;
        const V_BOT_TEXT: f32 = 0.10;
        const V_TOP_TEXT: f32 = 0.42;

        let inv_w = 1.0 / (FW - 1) as f32;
        let inv_h = 1.0 / (FH - 1) as f32;

        for py in 0..FH {
            // v = 0 at very bottom, v = 1 at very top
            let v = 1.0 - py as f32 * inv_h;
            let row_off = py * FW;

            let vert = if v < V_BOT_TEXT {
                let f = (v / V_BOT_TEXT).clamp(0.0, 1.0);
                f * f * 0.52
            } else if v < V_TOP_TEXT {
                let f = (v - V_BOT_TEXT) / (V_TOP_TEXT - V_BOT_TEXT);
                0.52 + 0.48 * f
            } else {
                let f = ((v - V_TOP_TEXT) / (1.0 - V_TOP_TEXT)).clamp(0.0, 1.0);
                (1.0 - f).powf(0.92)
            };
            let f_up = ((v - V_TOP_TEXT) / (1.0 - V_TOP_TEXT)).clamp(0.0, 1.0);
            let cap = if v < V_TOP_TEXT { 0.78 } else { 1.0 };
            let glow_v = (-((v - (V_BOT_TEXT + V_TOP_TEXT) * 0.56) / 0.22).powi(2)).exp();
            // Guarantee zero alpha at very top edge so wisps never clip flat
            let top_soft = ((1.0 - v) / 0.12).clamp(0.0, 1.0);

            for px in 0..FW {
                let u = px as f32 * inv_w;

                // Organic turbulent horizontal envelope matching the word span
                let edge_dist = (u - U_PAD).min((1.0 - U_PAD) - u);
                let edge_wobble = (vnoise2(u * 9.0, v * 5.0 - time_s * 3.5) - 0.5) * 0.065 * (0.3 + v);
                let mut x_env = ((edge_dist + 0.028 + edge_wobble) / 0.072).clamp(0.0, 1.0);
                x_env = x_env * x_env * (3.0 - 2.0 * x_env);

                if x_env <= 0.002 {
                    self.fire_pixels[row_off + px] = Color32::TRANSPARENT;
                    continue;
                }

                // Swirling upward domain warp (creates graceful curling flame licks!)
                let wx = (vnoise2(u * 5.5, v * 2.6 - time_s * 2.5) - 0.5) * (0.025 + 0.135 * v);
                let wy = (vnoise2(u * 7.5 + 11.3, v * 3.2 - time_s * 3.2) - 0.5) * 0.075;
                let n = fbm2((u + wx) * 14.0, (v + wy) * 4.8 - time_s * 4.5);
                let lick = vnoise2((u + wx * 1.5) * 26.0, v * 8.5 - time_s * 6.8);
                let turb = n * 0.74 + lick * 0.26;

                let erosion = (1.0 - turb) * (0.34 + 1.20 * f_up);
                let flame = (vert * x_env * 1.14 - erosion) * cap;
                let glow = x_env * glow_v * 0.34 * (0.65 + 0.45 * n);
                let heat = (flame.max(glow) * top_soft).clamp(0.0, 1.0);

                self.fire_pixels[row_off + px] = fire_blackbody(heat);
            }
        }

        let image = ColorImage {
            size: [FW, FH],
            pixels: self.fire_pixels.clone(),
        };
        if let Some(tex) = &mut self.fire_tex {
            tex.set(image, TextureOptions::LINEAR);
            tex.clone()
        } else {
            let tex = ctx.load_texture("supersnipe_fire_tex", image, TextureOptions::LINEAR);
            self.fire_tex = Some(tex.clone());
            tex
        }
    }
}

#[inline]
fn hash2_f32(ix: i32, iy: i32) -> f32 {
    let n = (ix.wrapping_mul(374_761_393)).wrapping_add(iy.wrapping_mul(668_265_263)) as u32;
    let n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    let n = (n ^ (n >> 16)) & 0x00FF_FFFF;
    n as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn vnoise2(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    // Quintic smoothstep for zero grid artifacts
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let a = hash2_f32(ix, iy);
    let b = hash2_f32(ix + 1, iy);
    let c = hash2_f32(ix, iy + 1);
    let d = hash2_f32(ix + 1, iy + 1);
    a + (b - a) * ux + (c - a) * uy + (a - b - c + d) * ux * uy
}

#[inline]
fn fbm2(x: f32, y: f32) -> f32 {
    let mut val = 0.0_f32;
    let mut amp = 0.52_f32;
    let mut freq = 1.0_f32;
    for _ in 0..4 {
        val += vnoise2(x * freq, y * freq) * amp;
        freq *= 2.08;
        amp *= 0.48;
    }
    val
}

#[inline]
fn fire_blackbody(h: f32) -> Color32 {
    if h <= 0.04 {
        return Color32::TRANSPARENT;
    }
    let (r, g, b, a) = if h < 0.28 {
        let t = (h - 0.04) / 0.24;
        (
            (190.0 + 65.0 * t) as u8,
            (14.0 + 34.0 * t * t) as u8,
            0u8,
            (t.powf(1.35) * 190.0) as u8,
        )
    } else if h < 0.56 {
        let t = (h - 0.28) / 0.28;
        (
            255u8,
            (48.0 + 114.0 * t) as u8,
            (4.0 + 14.0 * t * t) as u8,
            (190.0 + 52.0 * t) as u8,
        )
    } else if h < 0.80 {
        let t = (h - 0.56) / 0.24;
        (
            255u8,
            (162.0 + 70.0 * t) as u8,
            (18.0 + 92.0 * t) as u8,
            (242.0 + 13.0 * t) as u8,
        )
    } else {
        let t = ((h - 0.80) / 0.20).clamp(0.0, 1.0);
        (
            255u8,
            (232.0 + 23.0 * t) as u8,
            (110.0 + 130.0 * t) as u8,
            255u8,
        )
    };
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Draw the SUPERSNIPE tactical sniper-scope snap-in, bullet tracer, muzzle flash & spark burst.
fn draw_snipe_burst(p: &egui::Painter, burst: &SnipeBurst, t: f32) {
    const SHOT_T: f32 = 0.22;
    let c = burst.target;

    // Phase 1 (0.00..0.22s): Tactical sniper scope snaps inward onto the toggle button!
    // Phase 2 (0.22..0.52s): Recoil kick + lock confirmation fade-out
    if t < 0.56 {
        let (r, rot, alpha, hot_mix) = if t < SHOT_T {
            let u = (t / SHOT_T).clamp(0.0, 1.0);
            // Snappy ease-out with slight springy lock at the end
            let ease = 1.0 - (1.0 - u).powi(3);
            let r = 74.0 - 52.0 * ease;
            let rot = -0.58 * (1.0 - ease);
            let alpha = (u * 3.5).clamp(0.0, 1.0);
            let hot = (u * u).clamp(0.0, 1.0);
            (r, rot, alpha, hot)
        } else {
            let u = ((t - SHOT_T) / 0.34).clamp(0.0, 1.0);
            let kick = (1.0 - (u * 2.6).min(1.0)) * 9.5;
            let r = 22.0 + kick + u * 14.0;
            let alpha = (1.0 - u) * (1.0 - u);
            (r, 0.0, alpha, 1.0)
        };

        let col_ring = Color32::from_rgba_unmultiplied(
            255,
            (185.0 - 95.0 * hot_mix) as u8,
            (90.0 - 65.0 * hot_mix) as u8,
            (alpha * 230.0) as u8,
        );
        let col_dim = Color32::from_rgba_unmultiplied(
            255,
            130,
            40,
            (alpha * 115.0) as u8,
        );

        // Outer fine reticle ring
        p.circle_stroke(c, r, Stroke::new(1.3_f32, col_dim));

        // 4 tactical corner arc-brackets (rotated with scope acquisition)
        for q in 0..4 {
            let base = rot + (q as f32) * std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_4;
            let span = 0.28_f32;
            let steps = 6;
            let mut pts = Vec::with_capacity(steps + 1);
            for s in 0..=steps {
                let a = base - span + (s as f32 / steps as f32) * (span * 2.0);
                pts.push(Pos2::new(c.x + a.cos() * (r + 3.0), c.y + a.sin() * (r + 3.0)));
            }
            p.add(Shape::line(pts, Stroke::new(2.0_f32, col_ring)));
        }

        // Crosshair stadia lines + mil-dot ticks
        let gap = (r * 0.28).max(5.5);
        let ext = r + 10.0;
        for axis in 0..4 {
            let a = rot + (axis as f32) * std::f32::consts::FRAC_PI_2;
            let dir = Vec2::new(a.cos(), a.sin());
            let perp = Vec2::new(-dir.y, dir.x);
            p.line_segment([c + dir * gap, c + dir * ext], Stroke::new(1.4_f32, col_ring));
            // 2 tiny mil-dot ticks along each crosshair arm
            for &frac in &[0.55_f32, 0.80] {
                let pt = c + dir * (gap + (ext - gap) * frac);
                p.line_segment([pt - perp * 2.5, pt + perp * 2.5], Stroke::new(1.1_f32, col_dim));
            }
        }

        // Laser center pip (tightens and turns incandescent right before firing!)
        let pip_r = if t < SHOT_T { 2.0 + (1.0 - hot_mix) * 2.2 } else { 2.4 };
        p.circle_filled(
            c,
            pip_r,
            Color32::from_rgba_unmultiplied(255, 240, 195, (alpha * 255.0) as u8),
        );
    }

    // Bullet tracer streak streaking from the SUPERSNIPE title right into the bullseye toggle!
    if t >= SHOT_T - 0.05 && t < SHOT_T + 0.22 {
        let u = ((t - (SHOT_T - 0.05)) / 0.27).clamp(0.0, 1.0);
        let head = (u * 2.4).clamp(0.0, 1.0);
        let tail = ((u - 0.14) * 1.45).clamp(0.0, 1.0);
        if head > tail {
            let p0 = burst.tracer_from.lerp(c, tail);
            let p1 = burst.tracer_from.lerp(c, head);
            let fade = (1.0 - u) * (1.0 - u);
            p.line_segment(
                [p0, p1],
                Stroke::new(4.5_f32, Color32::from_rgba_unmultiplied(255, 100, 15, (fade * 115.0) as u8)),
            );
            p.line_segment(
                [p0, p1],
                Stroke::new(1.8_f32, Color32::from_rgba_unmultiplied(255, 244, 196, (fade * 245.0) as u8)),
            );
        }
    }

    // Phase 2+: Impact muzzle flash, anamorphic horizontal lens flare, shockwave ring & sparks!
    if t >= SHOT_T {
        let dt = t - SHOT_T;

        // Crisp white-gold muzzle flash + anamorphic flare (0..0.18s)
        if dt < 0.20 {
            let u = (dt / 0.20).clamp(0.0, 1.0);
            let fade = (1.0 - u) * (1.0 - u);
            let core_r = 6.0 + (1.0 - u) * 16.0;
            p.circle_filled(
                c,
                core_r * 1.65,
                Color32::from_rgba_unmultiplied(255, 115, 20, (fade * 120.0) as u8),
            );
            p.circle_filled(
                c,
                core_r * 0.85,
                Color32::from_rgba_unmultiplied(255, 245, 210, (fade * 240.0) as u8),
            );
            // Sharp horizontal sniper lens-flare streak
            let flare_w = 56.0 + u * 44.0;
            p.line_segment(
                [Pos2::new(c.x - flare_w, c.y), Pos2::new(c.x + flare_w, c.y)],
                Stroke::new(2.6 * (1.0 - u * 0.6), Color32::from_rgba_unmultiplied(255, 210, 120, (fade * 210.0) as u8)),
            );
            p.line_segment(
                [Pos2::new(c.x - flare_w * 0.5, c.y), Pos2::new(c.x + flare_w * 0.5, c.y)],
                Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(255, 255, 245, (fade * 255.0) as u8)),
            );
        }

        // Expanding fiery shockwave ring (0..0.44s)
        if dt < 0.44 {
            let u = (dt / 0.44).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powi(3);
            let ring_r = 10.0 + ease * 96.0;
            let fade = (1.0 - u) * (1.0 - u);
            p.circle_stroke(
                c,
                ring_r,
                Stroke::new(2.6 * (1.0 - u * 0.7), Color32::from_rgba_unmultiplied(255, 130, 30, (fade * 210.0) as u8)),
            );
            p.circle_stroke(
                c,
                ring_r * 0.72,
                Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(255, 230, 160, (fade * 145.0) as u8)),
            );
        }

        // Physics-simulated molten sparks with gravity & glowing streak tails
        let _ = burst.seed;
        for sp in &burst.sparks {
            if dt >= sp.life {
                continue;
            }
            let u = (dt / sp.life).clamp(0.0, 1.0);
            // Analytical exponential drag displacement: v0 * (1 - exp(-k*t)) / k
            let disp = sp.speed * (1.0 - (-sp.drag * dt).exp()) / sp.drag;
            let disp_prev = sp.speed * (1.0 - (-sp.drag * (dt - 0.022).max(0.0)).exp()) / sp.drag;
            let grav = 160.0 * dt * dt;
            let grav_prev = 160.0 * (dt - 0.022).max(0.0).powi(2);

            let pos = Pos2::new(c.x + sp.angle.cos() * disp, c.y + sp.angle.sin() * disp + grav);
            let prev = Pos2::new(
                c.x + sp.angle.cos() * disp_prev,
                c.y + sp.angle.sin() * disp_prev + grav_prev,
            );
            let cool = (u * 1.15 + sp.heat_bias * 0.2).clamp(0.0, 1.0);
            let alpha = ((1.0 - u) * (1.0 - u) * 255.0) as u8;
            // White-hot -> gold -> blazing orange -> deep ember red
            let col = Color32::from_rgba_unmultiplied(
                255,
                (245.0 * (1.0 - cool).powf(0.85) + 45.0 * cool) as u8,
                (190.0 * (1.0 - cool).powi(2)) as u8,
                alpha,
            );
            p.line_segment([prev, pos], Stroke::new(sp.size * (1.0 - u * 0.55), col));
            p.circle_filled(pos, sp.size * 0.55 * (1.0 - u * 0.4), col);
        }
    }
}

/// Draw the living, turbulent 2D-shader "BURNING" SUPERSNIPE display text!
/// Returns the allocated `egui::Response` (clickable to replay the snipe shot!).
pub fn draw_burning_text(
    ui: &mut Ui,
    fx: &mut StudioFx,
    text: &str,
    font_id: FontId,
) -> egui::Response {
    let time_s = fx.time_s();
    let measure = ui.painter().layout_no_wrap(text.to_owned(), font_id.clone(), Color32::WHITE);
    let size = measure.size();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

    let tex = fx.update_fire_texture(ui.ctx(), time_s);
    let p = ui.painter();
    let w = rect.width().max(10.0);
    let h = rect.height().max(10.0);

    // 1. Paint the silky GPU-filtered procedural fire texture tightly anchored to the word!
    // Matches U_PAD=0.11, V_BOT_TEXT=0.10, V_TOP_TEXT=0.42 in update_fire_texture.
    let pad_x = w * 0.141;
    let total_h = h / 0.32;
    let pad_bot = total_h * 0.10;
    let pad_top = total_h * 0.58;
    let fire_rect = Rect::from_min_max(
        Pos2::new(rect.left() - pad_x, rect.top() - pad_top),
        Pos2::new(rect.right() + pad_x, rect.bottom() + pad_bot),
    );
    p.image(
        tex.id(),
        fire_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );

    // 2. Crisp dark-ember contour around the glyphs so SUPERSNIPE pops effortlessly out of the bright flame core
    let outline_col = Color32::from_rgba_unmultiplied(36, 6, 0, 210);
    for (ox, oy) in [(-0.9_f32, -0.7), (0.9, -0.7), (-0.9, 0.7), (0.9, 0.7), (0.0, 1.0)] {
        let g = p.layout_no_wrap(text.to_owned(), font_id.clone(), outline_col);
        p.galley(rect.min + Vec2::new(ox, oy), g, outline_col);
    }

    // 3. Smooth 8-band molten vertical gradient inside the crisp Alpenkreuzer glyphs
    //    (fiery orange top -> bright gold mid -> incandescent warm ivory-white base)
    let shimmer = (time_s * 9.5).sin() * 0.035;
    let bands = 8usize;
    for b in 0..bands {
        let f0 = b as f32 / bands as f32;
        let f1 = (b + 1) as f32 / bands as f32;
        let fm = ((f0 + f1) * 0.5 + shimmer).clamp(0.0, 1.0);
        let col = if fm < 0.45 {
            let t = fm / 0.45;
            Color32::from_rgb(255, (108.0 + 98.0 * t) as u8, (18.0 + 52.0 * t) as u8)
        } else {
            let t = (fm - 0.45) / 0.55;
            Color32::from_rgb(255, (206.0 + 46.0 * t) as u8, (70.0 + 166.0 * t) as u8)
        };
        let y0 = rect.top() + h * f0;
        let y1 = rect.top() + h * f1 + 0.6;
        let clip = Rect::from_min_max(
            Pos2::new(rect.left() - 2.0, y0),
            Pos2::new(rect.right() + 2.0, y1),
        );
        let cp = p.with_clip_rect(clip);
        let g = cp.layout_no_wrap(text.to_owned(), font_id.clone(), col);
        cp.galley(rect.min, g, col);
    }

    // 4. Tiny glowing floating ember sparks drifting upward out of the flame tips
    for i in 0..8 {
        let seed = i as f32 * 1.618_034;
        let speed = 0.52 + seed.fract() * 0.48;
        let life = (time_s * speed + seed).fract();
        let x0 = rect.left() + (seed * 3.71).fract() * w;
        let drift_x = (time_s * 3.8 + seed * 5.0).sin() * (2.0 + life * 4.2);
        let rise_y = 4.0 + life * (pad_top * 0.85 + (seed * 2.1).fract() * 8.0);
        let pos = Pos2::new(x0 + drift_x, rect.top() - rise_y);
        let alpha = ((1.0 - life).powf(1.2) * (life * 6.0).min(1.0) * 225.0) as u8;
        let r_px = (1.15 - life * 0.6).max(0.45);
        let col = Color32::from_rgba_unmultiplied(
            255,
            (225.0 * (1.0 - life) + 72.0 * life) as u8,
            (115.0 * (1.0 - life).powi(2)) as u8,
            alpha,
        );
        p.circle_filled(pos, r_px, col);
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draw `"HALL STRIKE"` with a crisp electric blue-white discharge flash right when enabled.
pub fn draw_electric_text(
    ui: &mut Ui,
    text: &str,
    font_id: FontId,
    flash_age: Option<f32>,
    base_col: Color32,
) -> egui::Response {
    let flash = flash_age
        .map(|age| {
            if age < 0.0 || age > 0.65 {
                0.0
            } else {
                let f = 1.0 - age / 0.65;
                f * f * (0.78 + 0.22 * (age * 65.0).sin())
            }
        })
        .unwrap_or(0.0);

    if flash <= 0.01 {
        return ui.label(egui::RichText::new(text).font(font_id).color(base_col));
    }

    let measure = ui.painter().layout_no_wrap(text.to_owned(), font_id.clone(), base_col);
    let (rect, resp) = ui.allocate_exact_size(measure.size(), Sense::hover());
    let p = ui.painter();

    // Electric plasma halo around the letters during strike discharge
    p.rect_filled(
        rect.expand2(Vec2::new(7.0, 3.0)),
        7.0,
        Color32::from_rgba_unmultiplied(40, 168, 255, (flash * 68.0) as u8),
    );
    let col = Color32::from_rgb(
        (base_col.r() as f32 + (225.0 - base_col.r() as f32) * flash) as u8,
        (base_col.g() as f32 + (248.0 - base_col.g() as f32) * flash) as u8,
        255,
    );
    let g = p.layout_no_wrap(text.to_owned(), font_id, col);
    p.galley(rect.min, g, col);

    // Tiny crackling spark ticks along the top edge during peak discharge
    if flash > 0.35 {
        let stroke = Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(150, 228, 255, (flash * 210.0) as u8));
        let y = rect.top() + 1.0;
        let x1 = rect.left() + rect.width() * 0.28;
        let x2 = rect.left() + rect.width() * 0.72;
        p.line_segment([Pos2::new(x1, y), Pos2::new(x1 + 5.0, y - 4.5)], stroke);
        p.line_segment([Pos2::new(x1 + 5.0, y - 4.5), Pos2::new(x1 + 11.0, y - 1.5)], stroke);
        p.line_segment([Pos2::new(x2, y), Pos2::new(x2 - 4.0, y - 5.0)], stroke);
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draw a fiery glowing SUPERSNIPE pill badge (used in the Hall Strike preset bar).
pub fn burning_status_pill(ui: &mut Ui, text: &str, time_s: f32) {
    let font = FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, Color32::from_rgb(255, 232, 168));
    let desired = Vec2::new(galley.size().x + 22.0, 23.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let p = ui.painter();
    let pulse = 0.82 + 0.18 * (time_s * 9.0).sin();

    // Fiery translucent capsule + glowing ember border
    p.rect_filled(
        rect,
        99.0,
        Color32::from_rgba_unmultiplied(255, 86, 12, (46.0 * pulse) as u8),
    );
    p.rect_stroke(
        rect,
        99.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 148, 36, (165.0 * pulse) as u8)),
        egui::StrokeKind::Inside,
    );

    // 4 tiny rising flame wisps above the pill
    for i in 0..5 {
        let f = (i as f32 + 0.5) / 5.0;
        let x = rect.left() + 10.0 + f * (rect.width() - 20.0);
        let life = (time_s * (0.75 + i as f32 * 0.13) + i as f32 * 0.37).fract();
        let pos = Pos2::new(x + (time_s * 5.0 + i as f32).sin() * 2.0, rect.top() + 1.0 - life * 10.0);
        let alpha = ((1.0 - life) * (life * 5.0).min(1.0) * 190.0) as u8;
        p.circle_filled(
            pos,
            (1.2 - life * 0.6).max(0.5),
            Color32::from_rgba_unmultiplied(255, (190.0 * (1.0 - life) + 60.0 * life) as u8, 35, alpha),
        );
    }

    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    p.galley(text_pos, galley, Color32::from_rgb(255, 236, 178));
}

/// Squared distance from point `(px, py)` to line segment `a..b`.
#[inline]
pub fn dist_sq_point_seg(px: f32, py: f32, a: Pos2, b: Pos2) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-4 {
        let dx = px - a.x;
        let dy = py - a.y;
        return dx * dx + dy * dy;
    }
    let t = (((px - a.x) * abx + (py - a.y) * aby) / len2).clamp(0.0, 1.0);
    let cx = a.x + abx * t;
    let cy = a.y + aby * t;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Shortest signed angular difference in `[-PI, PI]`.
#[inline]
pub fn angle_diff_signed(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

/// Tiny crisp 3D aim-trainer hit burst (drawn inside the 3D viewport when nailing a target).
pub fn draw_3d_hit_burst(p: &egui::Painter, center: Pos2, age_s: f32) {
    if age_s < 0.0 || age_s >= 0.26 {
        return;
    }
    let u = (age_s / 0.26).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - u).powi(3);
    let fade = (1.0 - u) * (1.0 - u);

    let r = 8.0 + ease * 36.0;
    p.circle_stroke(
        center,
        r,
        Stroke::new(2.0 * (1.0 - u * 0.5), Color32::from_rgba_unmultiplied(48, 209, 88, (fade * 215.0) as u8)),
    );
    for i in 0..6 {
        let a = (i as f32 / 6.0) * std::f32::consts::TAU + 0.35;
        let d0 = 6.0 + ease * 18.0;
        let d1 = 12.0 + ease * 34.0;
        let dir = Vec2::new(a.cos(), a.sin());
        p.line_segment(
            [center + dir * d0, center + dir * d1],
            Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(150, 255, 190, (fade * 220.0) as u8)),
        );
    }
    let _ = Align2::CENTER_CENTER;
}
