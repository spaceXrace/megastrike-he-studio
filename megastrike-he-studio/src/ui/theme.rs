//! Calm, spacious, Apple-inspired dark design system & custom vector UI primitives.

use crate::ui::fx::{DotMatrixFx, angle_diff_signed, dist_sq_point_seg};
use egui::{
    Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Pos2,
    Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};

// Pure black OLED canvas + subtle smoked-glass cards so the angled CAD x-ray backdrop shines through
pub const BG_CANVAS: Color32 = Color32::from_rgb(0, 0, 0);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(7, 8, 11);
pub const BG_CARD: Color32 = Color32::from_rgba_premultiplied(12, 13, 18, 214);
pub const BG_SURFACE: Color32 = Color32::from_rgb(22, 25, 34);
pub const BG_WELL: Color32 = Color32::from_rgba_premultiplied(6, 8, 11, 224);

// Whisper-quiet graphite hairlines (NEVER premultiplied white!)
pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(33, 37, 47);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(52, 58, 74);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 245, 250);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(142, 152, 170);
pub const TEXT_TERTIARY: Color32 = Color32::from_rgb(92, 102, 120);

pub const ACCENT_BLUE: Color32 = Color32::from_rgb(10, 132, 255);
pub const ACCENT_BLUE_TEXT: Color32 = Color32::from_rgb(100, 181, 255);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(48, 209, 88);
pub const ACCENT_GREEN_TEXT: Color32 = Color32::from_rgb(102, 232, 138);
pub const ACCENT_PURPLE: Color32 = Color32::from_rgb(191, 90, 242);
pub const ACCENT_PURPLE_TEXT: Color32 = Color32::from_rgb(214, 150, 255);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(255, 159, 10);
pub const ACCENT_AMBER_TEXT: Color32 = Color32::from_rgb(255, 192, 84);
pub const ACCENT_RED: Color32 = Color32::from_rgb(255, 69, 58);

pub fn alpen_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("alpenkreuzer".into()))
}

#[derive(Clone, Copy)]
pub enum BackdropPalette {
    Overview,
    HallStrike,
    PolarAim,
}

const CAD_FIELD_W: usize = 192;
const CAD_FIELD_H: usize = 120;
const CAD_FIELD: &[u8; CAD_FIELD_W * CAD_FIELD_H] = include_bytes!("../../assets/g6he_cad_field.bin");

/// Exact normalized `(u, v)` coordinates of the optical mouse sensor ring in `g6he_cad_field.bin`.
const CAD_SENSOR_U: f32 = 109.5 / (CAD_FIELD_W - 1) as f32;
const CAD_SENSOR_V: f32 = 117.5 / (CAD_FIELD_H - 1) as f32;

/// Map the optical mouse sensor in the CT scan / CAD backdrop to exact screen coordinates inside `rect`.
pub fn cad_sensor_screen_pos(rect: Rect) -> Pos2 {
    let panel_aspect = rect.width() / rect.height().max(1.0);
    let field_aspect = CAD_FIELD_W as f32 / CAD_FIELD_H as f32;
    let (u0, du, v0, dv) = if panel_aspect > field_aspect {
        let h_frac = field_aspect / panel_aspect;
        (0.0_f32, 1.0_f32, (1.0 - h_frac) * 0.5, h_frac)
    } else {
        let w_frac = panel_aspect / field_aspect;
        ((1.0 - w_frac) * 0.5, w_frac, 0.0_f32, 1.0_f32)
    };
    let nx = (CAD_SENSOR_U - u0) / du;
    let ny = (CAD_SENSOR_V - v0) / dv;
    Pos2::new(
        (rect.left() + nx * rect.width()).clamp(rect.left() + 16.0, rect.right() - 16.0),
        (rect.top() + ny * rect.height()).clamp(rect.top() + 16.0, rect.bottom() - 8.0),
    )
}

#[inline]
fn sample_cad_field(u: f32, v: f32) -> f32 {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return 0.0;
    }
    let fx = u * (CAD_FIELD_W - 1) as f32;
    let fy = v * (CAD_FIELD_H - 1) as f32;
    let x0 = (fx as usize).min(CAD_FIELD_W - 2);
    let y0 = (fy as usize).min(CAD_FIELD_H - 2);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let idx = y0 * CAD_FIELD_W + x0;
    let a = CAD_FIELD[idx] as f32;
    let b = CAD_FIELD[idx + 1] as f32;
    let c = CAD_FIELD[idx + CAD_FIELD_W] as f32;
    let d = CAD_FIELD[idx + CAD_FIELD_W + 1] as f32;
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    (top + (bot - top) * ty) * (1.0 / 255.0)
}

#[inline]
fn backdrop_gradient(palette: BackdropPalette, u: f32) -> (f32, f32, f32) {
    let u = u.clamp(0.0, 1.0);
    match palette {
        BackdropPalette::Overview => {
            if u < 0.5 {
                let t = u * 2.0;
                (10.0 + 160.0 * t, 150.0 - 55.0 * t, 255.0)
            } else {
                let t = (u - 0.5) * 2.0;
                (170.0 - 122.0 * t, 95.0 + 130.0 * t, 255.0 - 115.0 * t)
            }
        }
        BackdropPalette::HallStrike => (
            15.0 + 175.0 * u,
            155.0 - 65.0 * u,
            255.0 - 10.0 * u,
        ),
        BackdropPalette::PolarAim => (
            20.0 + 28.0 * u,
            195.0 + 35.0 * u,
            255.0 - 125.0 * u,
        ),
    }
}

/// A single dissolving ferrofluid wake droplet along the cursor's motion path.
#[derive(Clone, Copy)]
pub struct WakeDrop {
    pub pos: Pos2,
    pub vel: Vec2,
    pub age: f32,
}

/// High-density, live liquid-dissolve Magnetic Dot Matrix over pure #000000 black,
/// sampling the official Keychron G6 HE CAD field in a single fast GPU mesh draw call,
/// plus reactive Hall Strike lightning, Polar Aim 360° radar/aurora sweep, and SUPERSNIPE heatwave.
pub fn draw_magnetic_dot_matrix(
    painter: &egui::Painter,
    rect: Rect,
    palette: BackdropPalette,
    cursor: Option<Pos2>,
    wake: &[WakeDrop],
    click_pulse: Option<(Pos2, f32)>,
    fx: &DotMatrixFx,
) {
    let step = 7.5_f32;
    let cols = ((rect.width() / step).ceil() as usize).clamp(1, 320);
    let rows = ((rect.height() / step).ceil() as usize).clamp(1, 240);

    // Aspect-preserving cover UV mapping for the 192x120 (1.6:1) CAD field
    let panel_aspect = rect.width() / rect.height().max(1.0);
    let field_aspect = CAD_FIELD_W as f32 / CAD_FIELD_H as f32;
    let (u0, du, v0, dv) = if panel_aspect > field_aspect {
        let h_frac = field_aspect / panel_aspect;
        (0.0_f32, 1.0_f32, (1.0 - h_frac) * 0.5, h_frac)
    } else {
        let w_frac = panel_aspect / field_aspect;
        ((1.0 - w_frac) * 0.5, w_frac, 0.0_f32, 1.0_f32)
    };

    // Precompute wake drop parameters + tight bounding box for fast per-dot rejection
    const WAKE_LIFE: f32 = 0.65;
    let mut active_drops: Vec<(Pos2, Vec2, f32, f32, f32)> = Vec::with_capacity(wake.len() + 1);
    let mut bb_min_x = f32::INFINITY;
    let mut bb_min_y = f32::INFINITY;
    let mut bb_max_x = f32::NEG_INFINITY;
    let mut bb_max_y = f32::NEG_INFINITY;

    if let Some(cp) = cursor {
        let rad = 115.0_f32;
        active_drops.push((cp, Vec2::ZERO, rad, 1.0 / (rad * rad), 0.72));
        bb_min_x = bb_min_x.min(cp.x - rad);
        bb_min_y = bb_min_y.min(cp.y - rad);
        bb_max_x = bb_max_x.max(cp.x + rad);
        bb_max_y = bb_max_y.max(cp.y + rad);
    }
    for d in wake {
        let t = (d.age / WAKE_LIFE).clamp(0.0, 1.0);
        if t >= 1.0 {
            continue;
        }
        // Smoothly drift & expand while dissolving like liquid ink / ferrofluid
        let fade = (1.0 - t) * (1.0 - t);
        let drift_pos = d.pos + d.vel * (t * 22.0);
        let rad = 68.0 + t * 96.0;
        active_drops.push((drift_pos, d.vel, rad, 1.0 / (rad * rad), fade * 0.58));
        bb_min_x = bb_min_x.min(drift_pos.x - rad);
        bb_min_y = bb_min_y.min(drift_pos.y - rad);
        bb_max_x = bb_max_x.max(drift_pos.x + rad);
        bb_max_y = bb_max_y.max(drift_pos.y + rad);
    }
    let has_fluid = !active_drops.is_empty();
    let has_lightning = !fx.lightning_segs.is_empty();
    let has_polar = !fx.polar_sweeps.is_empty();
    let has_heat = !fx.heat_pulses.is_empty();

    let mut mesh = egui::Mesh::default();
    let total_dots = cols * rows;
    mesh.vertices.reserve(total_dots * 4);
    mesh.indices.reserve(total_dots * 6);

    let inv_w = 1.0 / rect.width().max(1.0);
    let inv_h = 1.0 / rect.height().max(1.0);
    let white_uv = egui::epaint::WHITE_UV;

    let pulse_info = click_pulse.map(|(pos, age)| {
        let wave_r = age * 580.0;
        let fade = (1.0 - age / 0.42).clamp(0.0, 1.0);
        (pos, wave_r, fade * fade)
    });

    for row in 0..rows {
        let gy = rect.top() + 4.0 + row as f32 * step;
        let ny = (gy - rect.top()) * inv_h;
        let fv = v0 + ny * dv;
        let top_calm = ((gy - rect.top() - 10.0) / 70.0).clamp(0.32, 1.0);
        let row_in_fluid = has_fluid && gy >= bb_min_y && gy <= bb_max_y;
        let row_in_lightning =
            has_lightning && gy >= fx.lightning_bb_min.y && gy <= fx.lightning_bb_max.y;

        for col in 0..cols {
            let gx = rect.left() + 4.0 + col as f32 * step;
            let nx = (gx - rect.left()) * inv_w;
            let fu = u0 + nx * du;

            let s = sample_cad_field(fu, fv) * top_calm;

            // Metaball-style liquid wake field (instant head + smoothly dissolving drifting trail)
            let mut px = gx;
            let mut py = gy;
            let mut raw_energy = 0.0_f32;
            if row_in_fluid && gx >= bb_min_x && gx <= bb_max_x {
                let mut disp_x = 0.0_f32;
                let mut disp_y = 0.0_f32;
                for &(dp, vel, _rad, inv_r2, weight) in &active_drops {
                    let dx = gx - dp.x;
                    let dy = gy - dp.y;
                    let d2 = dx * dx + dy * dy;
                    let q = d2 * inv_r2;
                    if q < 1.0 {
                        // Smooth cubic metaball kernel (1 - q)^2 -> liquid coalescence, zero hard edges
                        let k = (1.0 - q) * (1.0 - q) * weight;
                        raw_energy += k;
                        if d2 > 1.0 {
                            let inv_d = 1.0 / d2.sqrt();
                            // Soft radial surface-tension ripple + gentle swipe flow along velocity
                            disp_x += dx * inv_d * (k * 2.2) + vel.x * (k * 3.0);
                            disp_y += dy * inv_d * (k * 2.2) + vel.y * (k * 3.0);
                        }
                    }
                }
                // Softly clamp displacement so the dot grid ripples like liquid without tearing
                let disp_mag = disp_x.hypot(disp_y);
                if disp_mag > 4.2 {
                    let sc = 4.2 / disp_mag;
                    disp_x *= sc;
                    disp_y *= sc;
                }
                px += disp_x;
                py += disp_y;
            }
            // Smooth saturation so overlapping droplets melt together seamlessly without harsh hot spots
            let fluid = if raw_energy > 0.0 {
                1.0 - (-raw_energy * 1.45).exp()
            } else {
                0.0
            };

            let mut wave_boost = 0.0_f32;
            if let Some((pp, wr, wfade)) = pulse_info {
                let d = ((gx - pp.x).hypot(gy - pp.y) - wr).abs();
                if d < 28.0 {
                    let ring = 1.0 - d / 28.0;
                    wave_boost = ring * ring * wfade * (0.18 + s * 0.32);
                }
            }

            let grad_t = nx * 0.65 + ny * 0.35;
            let (cr, cg, cb) = backdrop_gradient(palette, grad_t);

            // Base CAD + liquid wake color
            let xray_boost = fx.lightning_flash * (0.06 + s * 0.42);
            let intensity = (0.075 + s * 0.28 + fluid * (0.24 + s * 0.34) + wave_boost + xray_boost).min(0.95);
            let mix = (s * 1.15 + fluid * 0.92 + wave_boost * 1.1 + xray_boost).min(1.0);
            let mut fr = (175.0 * (1.0 - mix) + cr * mix) * intensity;
            let mut fg = (190.0 * (1.0 - mix) + cg * mix) * intensity;
            let mut fb = (210.0 * (1.0 - mix) + cb * mix) * intensity;
            let mut rad = 0.80 + s * 0.82 + fluid * 0.72 + wave_boost * 0.45 + xray_boost * 0.5;

            // 1. Hall Strike Lightning crackling directly through the dot matrix!
            if row_in_lightning && gx >= fx.lightning_bb_min.x && gx <= fx.lightning_bb_max.x {
                let mut best_core = 0.0_f32;
                let mut best_corona = 0.0_f32;
                let mut best_violet = 0.0_f32;
                for &(seg, inten) in &fx.lightning_segs {
                    let pad = 42.0 * seg.weight + 6.0;
                    if gx < seg.min_x - pad
                        || gx > seg.max_x + pad
                        || gy < seg.min_y - pad
                        || gy > seg.max_y + pad
                    {
                        continue;
                    }
                    let d2 = dist_sq_point_seg(gx, gy, seg.a, seg.b);
                    let corona_r = 38.0 * seg.weight + 8.0;
                    if d2 < corona_r * corona_r {
                        let d = d2.sqrt();
                        let core_r = 9.5 * seg.weight + 2.5;
                        if d < core_r {
                            let c_val = (1.0 - d / core_r).powf(1.35) * inten * seg.weight.max(0.65);
                            if c_val > best_core {
                                best_core = c_val;
                                best_violet = seg.violet_mix;
                            }
                        }
                        let cor = (1.0 - d / corona_r).powi(2) * inten * seg.weight;
                        if cor > best_corona {
                            best_corona = cor;
                            if best_core <= 0.01 {
                                best_violet = seg.violet_mix;
                            }
                        }
                    }
                }
                if best_corona > 0.005 || best_core > 0.005 {
                    let bolt_r = 34.0 + 162.0 * best_violet;
                    let bolt_g = 176.0 - 80.0 * best_violet;
                    let bolt_b = 255.0;
                    fr += bolt_r * best_corona * 0.95 + 240.0 * best_core;
                    fg += bolt_g * best_corona * 0.95 + 252.0 * best_core;
                    fb += bolt_b * best_corona * 1.05 + 255.0 * best_core;
                    rad += best_corona * 0.85 + best_core * 1.45;
                    // Subtle electromagnetic crackle jitter on high-voltage core dots
                    if best_core > 0.18 {
                        let hash = ((row * 73856093) ^ (col * 19349663)) & 255;
                        let jx = (hash as f32 / 127.5 - 1.0) * best_core * 2.1;
                        let jy = (((hash.wrapping_mul(37)) & 255) as f32 / 127.5 - 1.0) * best_core * 2.1;
                        px += jx;
                        py += jy;
                    }
                }
            }

            // 2. Polar Aim 360° Radar Sweep + 16 Compass Spokes + Aurora Magnetic Wave!
            if has_polar {
                for sw in &fx.polar_sweeps {
                    let dx = gx - sw.origin.x;
                    let dy = gy - sw.origin.y;
                    let dist = dx.hypot(dy);
                    if dist > sw.max_radius + 70.0 {
                        continue;
                    }
                    let theta = dy.atan2(dx);
                    // Trailing radar sweep wedge behind sw.sweep_angle
                    let diff = angle_diff_signed(sw.sweep_angle, theta);
                    let radial_env = (1.0 - (dist / sw.max_radius).clamp(0.0, 1.0) * 0.45)
                        * (dist / 26.0).clamp(0.0, 1.0);
                    let mut beam = 0.0_f32;
                    let mut lead_edge = 0.0_f32;
                    if diff >= 0.0 && diff < 1.15 {
                        let trail = (1.0 - diff / 1.15).powf(2.2);
                        beam = trail * radial_env * sw.fade;
                        if diff < 0.095 {
                            lead_edge = (1.0 - diff / 0.095) * radial_env * sw.fade;
                        }
                    }

                    // 16 Polar Aim compass spokes (every 22.5°) illuminated as the radar passes!
                    let spoke_phase = (theta.rem_euclid(std::f32::consts::TAU) / (std::f32::consts::TAU / 16.0)).fract();
                    let spoke_dist = spoke_phase.min(1.0 - spoke_phase);
                    let spoke = if spoke_dist < 0.085 && dist > 18.0 {
                        (1.0 - spoke_dist / 0.085).powi(2) * (0.28 + beam * 0.95) * radial_env * sw.fade
                    } else {
                        0.0
                    };

                    // Two expanding concentric polar rings radiating outward
                    let ring1_r = sw.progress * sw.max_radius * 1.08;
                    let ring2_r = ((sw.progress - 0.16).max(0.0) / 0.84) * sw.max_radius * 0.95;
                    let d_r1 = (dist - ring1_r).abs();
                    let d_r2 = (dist - ring2_r).abs();
                    let mut ring_e = 0.0_f32;
                    if d_r1 < 26.0 {
                        ring_e += (1.0 - d_r1 / 26.0).powi(2) * sw.fade * 0.72;
                    }
                    if sw.progress > 0.16 && d_r2 < 22.0 {
                        ring_e += (1.0 - d_r2 / 22.0).powi(2) * sw.fade * 0.48;
                    }

                    // Subtle aurora borealis ribbon wave shimmering across the compass field
                    let aurora_band = ((theta * 3.0 + dist * 0.012 - sw.progress * 9.0).sin() * 0.5 + 0.5).powi(2);
                    // Crisp optical sensor core ignition right at the CT scan's PAW3950 sensor ring!
                    let sensor_core = if dist < 44.0 {
                        (1.0 - dist / 44.0).powi(2) * sw.fade * 1.15
                    } else {
                        0.0
                    };
                    let total_p = (beam * 0.78 + spoke * 0.74 + ring_e * 0.85 + sensor_core).min(1.5);
                    if total_p > 0.01 || lead_edge > 0.01 {
                        // Aurora Emerald (#30D158) <-> Polar Cyan (#00E5FF) <-> Ice White leading edge
                        let ar = 28.0 + 35.0 * aurora_band;
                        let ag = 228.0 + 20.0 * aurora_band;
                        let ab = 165.0 + 88.0 * (1.0 - aurora_band);
                        fr += ar * total_p + 195.0 * lead_edge + 120.0 * sensor_core;
                        fg += ag * total_p + 255.0 * lead_edge + 120.0 * sensor_core;
                        fb += ab * total_p + 245.0 * lead_edge + 115.0 * sensor_core;
                        rad += total_p * 0.85 + lead_edge * 0.95;
                        // Gentle radial magnetic pull as the radar wave locks each dot
                        if dist > 2.0 && (lead_edge > 0.05 || ring_e > 0.08) {
                            let push = (lead_edge * 2.4 + ring_e * 1.9).min(3.2);
                            px += (dx / dist) * push;
                            py += (dy / dist) * push;
                        }
                    }
                }
            }

            // 3. SUPERSNIPE fiery heatwave shock-ring blasting through the background dots!
            if has_heat {
                for hp in &fx.heat_pulses {
                    let dx = gx - hp.origin.x;
                    let dy = gy - hp.origin.y;
                    let dist = dx.hypot(dy);
                    let d = (dist - hp.radius).abs();
                    if d < 54.0 {
                        let ring = (1.0 - d / 54.0).powi(2) * hp.fade;
                        let hot_core = if d < 16.0 { (1.0 - d / 16.0) * hp.fade } else { 0.0 };
                        fr += 255.0 * (ring * 0.95 + hot_core * 0.85);
                        fg += 115.0 * ring + 215.0 * hot_core;
                        fb += 18.0 * ring + 125.0 * hot_core;
                        rad += ring * 0.95 + hot_core * 0.85;
                        if dist > 2.0 {
                            let push = (ring * 2.6 + hot_core * 1.8).min(3.4);
                            px += (dx / dist) * push;
                            py += (dy / dist) * push;
                        }
                    }
                }
            }

            let color = Color32::from_rgb(
                fr.clamp(0.0, 255.0) as u8,
                fg.clamp(0.0, 255.0) as u8,
                fb.clamp(0.0, 255.0) as u8,
            );
            let rad = rad.min(3.45);
            let base = mesh.vertices.len() as u32;
            mesh.vertices.push(egui::epaint::Vertex { pos: Pos2::new(px, py - rad), uv: white_uv, color });
            mesh.vertices.push(egui::epaint::Vertex { pos: Pos2::new(px + rad, py), uv: white_uv, color });
            mesh.vertices.push(egui::epaint::Vertex { pos: Pos2::new(px, py + rad), uv: white_uv, color });
            mesh.vertices.push(egui::epaint::Vertex { pos: Pos2::new(px - rad, py), uv: white_uv, color });
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    painter.add(egui::Shape::mesh(mesh));
}

pub fn configure_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "alpenkreuzer".into(),
        FontData::from_static(include_bytes!("../../assets/Alpenkreuzer.ttf")).into(),
    );
    let sans_candidates = [
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
        "/usr/share/fonts/inter/Inter-Regular.ttf",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];
    let mut loaded_sans = false;
    for path in sans_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("sys_sans".into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "sys_sans".into());
            loaded_sans = true;
            break;
        }
    }
    let mut alpen_chain = vec!["alpenkreuzer".into()];
    if loaded_sans {
        alpen_chain.push("sys_sans".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("alpenkreuzer".into()), alpen_chain);
    let mono_candidates = [
        "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "C:\\Windows\\Fonts\\consola.ttf",
    ];
    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("sys_mono".into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "sys_mono".into());
            break;
        }
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(13.0, 7.0);
    style.spacing.slider_width = 170.0;
    style.spacing.interact_size.y = 26.0;
    style.spacing.combo_width = 165.0;

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_CANVAS;
    v.window_fill = BG_CARD;
    v.extreme_bg_color = BG_WELL;
    v.faint_bg_color = BG_SURFACE;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(10, 132, 255, 65);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_BLUE);

    v.widgets.noninteractive.bg_fill = BG_CARD;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(10);

    v.widgets.inactive.bg_fill = BG_SURFACE;
    v.widgets.inactive.weak_bg_fill = BG_SURFACE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.bg_fill = Color32::from_rgb(42, 48, 63);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(42, 48, 63);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);

    v.widgets.active.bg_fill = Color32::from_rgb(52, 60, 78);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    v.widgets.active.corner_radius = CornerRadius::same(8);

    // Subtle slider rail & clean white handle
    v.slider_trailing_fill = true;

    style.visuals = v;
    ctx.set_style(style);
}

/// Full-width elevated card container with whisper-quiet hairline border.
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let avail = ui.available_width();
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
        .corner_radius(14.0)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_min_width((avail - 36.0).max(120.0));
            add_contents(ui)
        })
        .inner
}

/// Clean elevated metric tile.
pub fn metric_tile(ui: &mut Ui, label: &str, value: &str, caption: &str, accent: Color32) {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
        .corner_radius(13.0)
        .inner_margin(Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.set_min_width(155.0);
            ui.label(egui::RichText::new(label).size(11.5).color(TEXT_SECONDARY));
            ui.add_space(4.0);
            ui.label(egui::RichText::new(value).size(19.0).strong().color(TEXT_PRIMARY));
            ui.add_space(2.0);
            ui.label(egui::RichText::new(caption).size(11.5).color(accent));
        });
}

/// Crisp, high-contrast translucent status pill (exact-sized, never stretches or overflows in RTL).
pub fn status_pill(ui: &mut Ui, text: &str, bg_tint: Color32, text_col: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::proportional(11.5),
        text_col,
    );
    let desired = Vec2::new(galley.size().x + 20.0, 23.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let fill = Color32::from_rgba_unmultiplied(bg_tint.r(), bg_tint.g(), bg_tint.b(), 38);
    let p = ui.painter();
    p.rect_filled(rect, 99.0, fill);
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    p.galley(text_pos, galley, text_col);
}

/// Smoothly animated Apple-style pill toggle switch.
pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    toggle_switch_colored(ui, on, true, ACCENT_GREEN)
}

/// Smoothly animated Apple-style pill toggle switch with explicit disabled (greyed-out) state.
#[allow(dead_code)]
pub fn toggle_switch_enabled(ui: &mut Ui, on: &mut bool, enabled: bool) -> Response {
    toggle_switch_colored(ui, on, enabled, ACCENT_GREEN)
}

/// Smoothly animated Apple-style pill toggle switch with custom active accent color & subtle glow.
pub fn toggle_switch_colored(
    ui: &mut Ui,
    on: &mut bool,
    enabled: bool,
    active_accent: Color32,
) -> Response {
    let desired = Vec2::new(44.0, 24.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(desired, sense);
    if enabled && resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how_on = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() * 0.5;
    let bg = if enabled {
        Color32::from_rgb(
            (50.0 + (active_accent.r() as f32 - 50.0) * how_on) as u8,
            (56.0 + (active_accent.g() as f32 - 56.0) * how_on) as u8,
            (72.0 + (active_accent.b() as f32 - 72.0) * how_on) as u8,
        )
    } else {
        Color32::from_rgb(30, 33, 42)
    };
    let p = ui.painter();
    if enabled && how_on > 0.05 {
        p.rect_filled(
            rect.expand(2.5),
            r + 2.5,
            Color32::from_rgba_unmultiplied(
                active_accent.r(),
                active_accent.g(),
                active_accent.b(),
                (34.0 * how_on) as u8,
            ),
        );
    }
    p.rect_filled(rect, r, bg);
    let thumb_x = egui::lerp((rect.left() + r)..=(rect.right() - r), how_on);
    let center = Pos2::new(thumb_x, rect.center().y);
    if enabled {
        p.circle_filled(center + Vec2::new(0.0, 1.0), r - 2.5, Color32::from_black_alpha(55));
        p.circle_filled(center, r - 2.5, Color32::WHITE);
    } else {
        p.circle_filled(center, r - 2.5, Color32::from_rgb(86, 93, 108));
    }
    resp
}

/// Compact inline pill toggle (exact-sized, works cleanly in both LTR and RTL layouts).
pub fn mini_toggle(ui: &mut Ui, on: &mut bool, label: &str) -> bool {
    let mut changed = false;
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.5),
        TEXT_SECONDARY,
    );
    let sw_w = 32.0_f32;
    let sw_h = 18.0_f32;
    let gap = 7.0_f32;
    let desired = Vec2::new(sw_w + gap + galley.size().x, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *on = !*on;
        changed = true;
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let sw_rect = Rect::from_min_size(
        Pos2::new(rect.left(), rect.center().y - sw_h * 0.5),
        Vec2::new(sw_w, sw_h),
    );
    let r = sw_h * 0.5;
    let bg = Color32::from_rgb(
        (46.0 + (ACCENT_BLUE.r() as f32 - 46.0) * t) as u8,
        (52.0 + (ACCENT_BLUE.g() as f32 - 52.0) * t) as u8,
        (66.0 + (ACCENT_BLUE.b() as f32 - 66.0) * t) as u8,
    );
    let p = ui.painter();
    p.rect_filled(sw_rect, r, bg);
    let tx = egui::lerp((sw_rect.left() + r)..=(sw_rect.right() - r), t);
    p.circle_filled(Pos2::new(tx, sw_rect.center().y), r - 2.2, Color32::WHITE);
    let text_col = if resp.hovered() { TEXT_PRIMARY } else { TEXT_SECONDARY };
    p.galley(
        Pos2::new(sw_rect.right() + gap, rect.center().y - galley.size().y * 0.5),
        galley,
        text_col,
    );
    changed
}

/// Clean Apple-style segmented control (exact-sized, always left-to-right even inside RTL layouts).
pub fn segmented_control<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    items: &[(T, &str)],
) -> bool {
    let mut changed = false;
    let font = FontId::proportional(12.0);
    let pad_x = 12.0_f32;
    let gap = 2.0_f32;
    let outer_pad = 3.0_f32;

    let mut galleys = Vec::with_capacity(items.len());
    let mut widths = Vec::with_capacity(items.len());
    let mut total_w = outer_pad * 2.0;
    for &(val, label) in items {
        let active = *current == val;
        let col = if active { Color32::WHITE } else { TEXT_SECONDARY };
        let g = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), col);
        let w = (g.size().x + pad_x * 2.0).max(38.0);
        widths.push(w);
        galleys.push(g);
        total_w += w;
    }
    if items.len() > 1 {
        total_w += gap * (items.len() - 1) as f32;
    }

    let (outer_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 30.0), Sense::hover());
    ui.painter().rect_filled(outer_rect, 9.0, BG_WELL);
    ui.painter().rect_stroke(
        outer_rect,
        9.0,
        Stroke::new(1.0_f32, BORDER_HAIRLINE),
        StrokeKind::Inside,
    );

    let mut x = outer_rect.left() + outer_pad;
    let base_id = ui.id().with("seg").with(items.len()).with(items.first().map(|x| x.1).unwrap_or(""));
    for (idx, ((&(val, _), w), galley)) in items.iter().zip(widths.iter()).zip(galleys.into_iter()).enumerate() {
        let seg_rect = Rect::from_min_size(
            Pos2::new(x, outer_rect.top() + outer_pad),
            Vec2::new(*w, outer_rect.height() - outer_pad * 2.0),
        );
        let resp = ui.interact(seg_rect, base_id.with(idx), Sense::click());
        let active = *current == val;
        if resp.clicked() && !active {
            *current = val;
            changed = true;
        }
        let fill = if active {
            Color32::from_rgb(48, 56, 74)
        } else if resp.hovered() {
            Color32::from_rgb(28, 33, 45)
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(seg_rect, 6.5, fill);
        }
        let col = if active { Color32::WHITE } else if resp.hovered() { TEXT_PRIMARY } else { TEXT_SECONDARY };
        let tpos = Pos2::new(
            seg_rect.center().x - galley.size().x * 0.5,
            seg_rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(tpos, galley, col);
        x += *w + gap;
    }
    changed
}

/// Primary filled accent button (clean compact sizing, never stretches unexpectedly).
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .size(12.5)
            .strong()
            .color(if enabled { Color32::WHITE } else { TEXT_TERTIARY }),
    )
    .fill(if enabled { ACCENT_BLUE } else { BG_SURFACE })
    .stroke(Stroke::NONE)
    .corner_radius(8.5)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add_enabled(enabled, btn)
}

/// Subtle secondary button.
pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .size(12.5)
            .color(if enabled { TEXT_PRIMARY } else { TEXT_TERTIARY }),
    )
    .fill(BG_SURFACE)
    .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
    .corner_radius(8.5)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add_enabled(enabled, btn)
}

#[derive(Clone, Copy)]
pub enum NavIcon {
    Overview,
    ClickIntent,
    PureVector,
}

/// Minimalist macOS-style sidebar navigation item.
pub fn sidebar_item(ui: &mut Ui, icon: NavIcon, label: &str, selected: bool) -> Response {
    let desired = Vec2::new(ui.available_width(), 36.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let fill = if selected {
        Color32::from_rgba_unmultiplied(10, 132, 255, 36)
    } else if hovered {
        Color32::from_rgb(26, 30, 41)
    } else {
        Color32::TRANSPARENT
    };
    p.rect_filled(rect, 8.5, fill);

    let fg = if selected {
        ACCENT_BLUE_TEXT
    } else if hovered {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };

    let ic = Pos2::new(rect.left() + 18.0, rect.center().y);
    let st = Stroke::new(1.5_f32, fg);
    match icon {
        NavIcon::Overview => {
            let s = 5.2;
            p.rect_stroke(Rect::from_center_size(ic + Vec2::new(-3.6, -3.6), Vec2::splat(s)), 1.5, st, StrokeKind::Inside);
            p.rect_stroke(Rect::from_center_size(ic + Vec2::new(3.6, -3.6), Vec2::splat(s)), 1.5, st, StrokeKind::Inside);
            p.rect_stroke(Rect::from_center_size(ic + Vec2::new(-3.6, 3.6), Vec2::splat(s)), 1.5, st, StrokeKind::Inside);
            p.rect_stroke(Rect::from_center_size(ic + Vec2::new(3.6, 3.6), Vec2::splat(s)), 1.5, st, StrokeKind::Inside);
        }
        NavIcon::ClickIntent => {
            let pts = vec![
                ic + Vec2::new(-7.0, 1.5),
                ic + Vec2::new(-3.2, 1.5),
                ic + Vec2::new(-1.0, -5.5),
                ic + Vec2::new(1.8, 5.0),
                ic + Vec2::new(4.2, -1.0),
                ic + Vec2::new(7.0, -1.0),
            ];
            p.add(egui::Shape::line(pts, st));
        }
        NavIcon::PureVector => {
            p.circle_stroke(ic, 5.8, st);
            p.line_segment([ic + Vec2::new(-8.0, 0.0), ic + Vec2::new(-3.2, 0.0)], st);
            p.line_segment([ic + Vec2::new(3.2, 0.0), ic + Vec2::new(8.0, 0.0)], st);
            p.line_segment([ic + Vec2::new(0.0, -8.0), ic + Vec2::new(0.0, -3.2)], st);
            p.line_segment([ic + Vec2::new(0.0, 3.2), ic + Vec2::new(0.0, 8.0)], st);
        }
    }

    p.text(
        Pos2::new(rect.left() + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if selected { TEXT_PRIMARY } else { fg },
    );
    resp
}

/// Official Keychron G6 HE 8K (123.7 × 63.0 mm) right-half top-down CAD profile
/// extracted directly from Keychron's official Rhinoceros CAD model (`x_mm`, `y_mm` from front nose).
const G6HE_HALF_PROFILE_MM: &[(f32, f32)] = &[
    (0.0, 0.0),
    (9.5, 0.4),
    (17.5, 1.5),
    (23.8, 3.6),
    (27.6, 6.8),
    (28.9, 10.5),
    (29.5, 16.0),
    (30.0, 24.0),
    (30.3, 33.0),
    (30.4, 43.0),
    (30.5, 53.0),
    (30.5, 63.0),
    (30.6, 72.0),
    (31.2, 79.5),
    (31.5, 86.5), // Widest palm flare (63.0 mm exact)
    (31.3, 93.0),
    (30.5, 99.0),
    (28.8, 105.0),
    (25.9, 111.0),
    (22.0, 116.0),
    (17.2, 119.8),
    (11.6, 122.2),
    (5.5, 123.3),
    (0.0, 123.7),
];

/// Smooth Catmull-Rom interpolation of the 16-knot Polar Aim sensitivity curve at any angle `theta_rad`.
fn sample_polar_curve_r(pv_gains: &[u16; 16], theta_rad: f32, halo_r: f32) -> f32 {
    let fidx = theta_rad.rem_euclid(std::f32::consts::TAU) / (std::f32::consts::TAU / 16.0);
    let i1 = (fidx.floor() as usize) % 16;
    let t = fidx - fidx.floor();
    let r_at = |k: usize| -> f32 {
        let g = pv_gains[k % 16] as f32 / 32768.0;
        halo_r * (1.0 + (g - 1.0) * 2.5).clamp(0.75, 1.25)
    };
    let p0 = r_at((i1 + 15) % 16);
    let p1 = r_at(i1);
    let p2 = r_at((i1 + 1) % 16);
    let p3 = r_at((i1 + 2) % 16);
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Center-anchored triangle fan fill for any (possibly concave!) custom polar sensitivity curve.
fn fill_polar_fan_mesh(p: &egui::Painter, center: Pos2, ring: &[Pos2], color: Color32) {
    let n = ring.len();
    if n < 3 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    mesh.vertices.reserve(n + 1);
    mesh.indices.reserve(n * 3);
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color,
    });
    for &pt in ring {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: pt,
            uv: egui::epaint::WHITE_UV,
            color,
        });
    }
    for i in 0..n {
        mesh.indices.push(0);
        mesh.indices.push((i + 1) as u32);
        mesh.indices.push(((i + 1) % n + 1) as u32);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Precision CAD top-down Keychron G6 HE 8K visualization with live Polar Aim radar aura
/// conforming directly to the custom 16-knot sensitivity curve, Hall Strike lightning paddles,
/// and SUPERSNIPE molten actuation glow.
#[allow(clippy::too_many_arguments)]
pub fn draw_mouse_hero(
    ui: &mut Ui,
    size: Vec2,
    lmb_act_mm: f32,
    rmb_act_mm: f32,
    ci_on: bool,
    supersnipe_on: bool,
    pv_on: bool,
    pv_gains: &[u16; 16],
    dpi: u16,
    time_s: f32,
    hall_flash_age: Option<f32>,
    polar_bloom_age: Option<f32>,
) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    let c = rect.center();

    // Exact 123.7 x 63.0 mm aspect ratio scaled crisply into the hero stage
    let target_h = (size.y - 26.0).clamp(115.0, 168.0);
    let mm_to_px = target_h / 123.7;
    let to_pt = |x_mm: f32, y_mm: f32| -> Pos2 {
        Pos2::new(c.x + x_mm * mm_to_px, c.y + (y_mm - 61.85) * mm_to_px)
    };

    // 1. Live Polar Aim 16-knot directional aura around the mouse (radar strictly follows custom curve!)
    let base_halo_r = 71.0 * (target_h / 146.0);
    if pv_on {
        let bloom = polar_bloom_age
            .map(|age| {
                let u = (age / 0.55).clamp(0.0, 1.0);
                if u >= 1.0 {
                    1.0
                } else {
                    1.0 - (-u * 6.5).exp() * (u * 10.0).cos() * 0.65
                }
            })
            .unwrap_or(1.0);
        let halo_r = base_halo_r * bloom;

        // Subtle 1.00x reference circle + 8 compass ticks
        p.circle_stroke(
            c,
            halo_r,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(142, 152, 170, 34)),
        );
        for i in 0..8 {
            let a = (i as f32 * 45.0).to_radians();
            let dir = Vec2::new(a.cos(), -a.sin());
            p.line_segment(
                [c + dir * (halo_r - 3.0), c + dir * (halo_r + 3.0)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(142, 152, 170, 52)),
            );
        }

        // Smooth 64-point contour of the user's exact custom 16-knot sensitivity curve
        const SAMPLES: usize = 64;
        let mut smooth_pts = Vec::with_capacity(SAMPLES);
        for i in 0..SAMPLES {
            let a = (i as f32 / SAMPLES as f32) * std::f32::consts::TAU;
            let r = sample_polar_curve_r(pv_gains, a, halo_r);
            smooth_pts.push(c + Vec2::new(a.cos(), -a.sin()) * r);
        }
        fill_polar_fan_mesh(
            &p,
            c,
            &smooth_pts,
            Color32::from_rgba_unmultiplied(48, 209, 88, 16),
        );

        // Smooth 20-slice radar sweep wedge clipped EXACTLY to the custom sensitivity curve radius r(a)!
        let sweep_a = (time_s * 1.35).rem_euclid(std::f32::consts::TAU);
        let trail_span = 0.85_f32;
        let slices = 20usize;
        let mut sweep_mesh = egui::Mesh::default();
        sweep_mesh.vertices.reserve(slices + 2);
        sweep_mesh.indices.reserve(slices * 3);
        let mut trail_arc = Vec::with_capacity(slices + 1);
        for s in 0..=slices {
            let f = s as f32 / slices as f32; // 0 = leading edge, 1 = tail end
            let a = sweep_a - f * trail_span;
            let r = sample_polar_curve_r(pv_gains, a, halo_r);
            let pt = c + Vec2::new(a.cos(), -a.sin()) * r;
            trail_arc.push((pt, f));
        }
        for s in 0..slices {
            let (p0, f0) = trail_arc[s];
            let (p1, f1) = trail_arc[s + 1];
            let intensity = ((1.0 - (f0 + f1) * 0.5).powf(2.2)).clamp(0.0, 1.0);
            let col_outer = Color32::from_rgba_unmultiplied(48, 236, 152, (intensity * 54.0) as u8);
            let col_center = Color32::from_rgba_unmultiplied(48, 236, 152, (intensity * 10.0) as u8);
            let base = sweep_mesh.vertices.len() as u32;
            sweep_mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: egui::epaint::WHITE_UV, color: col_center });
            sweep_mesh.vertices.push(egui::epaint::Vertex { pos: p0, uv: egui::epaint::WHITE_UV, color: col_outer });
            sweep_mesh.vertices.push(egui::epaint::Vertex { pos: p1, uv: egui::epaint::WHITE_UV, color: col_outer });
            sweep_mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
        p.add(egui::Shape::mesh(sweep_mesh));

        // Base custom sensitivity curve outline
        let mut closed = smooth_pts;
        closed.push(closed[0]);
        p.add(egui::Shape::line(
            closed,
            Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(48, 224, 128, 125)),
        ));

        // Illuminated perimeter wake hugging the exact custom curve right behind the radar tip
        for s in 0..slices {
            let (p0, f0) = trail_arc[s];
            let (p1, _) = trail_arc[s + 1];
            let glow = (1.0 - f0).powf(2.0);
            if glow > 0.05 {
                p.line_segment(
                    [p0, p1],
                    Stroke::new(
                        1.4_f32 + glow * 1.4,
                        Color32::from_rgba_unmultiplied(120, 255, 198, (glow * 215.0) as u8),
                    ),
                );
            }
        }

        // Crisp leading radar beam from center right to the custom curve contour + tracking bead on the curve!
        let lead_r = sample_polar_curve_r(pv_gains, sweep_a, halo_r);
        let lead_pt = c + Vec2::new(sweep_a.cos(), -sweep_a.sin()) * lead_r;
        p.line_segment(
            [c, lead_pt],
            Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(120, 255, 200, 120)),
        );
        p.circle_filled(lead_pt, 4.8, Color32::from_rgba_unmultiplied(48, 236, 152, 65));
        p.circle_filled(lead_pt, 2.3, Color32::from_rgb(215, 255, 236));

        // Gently ping each of the 16 knot vertices right on the custom curve as the radar passes
        for i in 0..16 {
            let ka = (i as f32 * 22.5).to_radians();
            let diff = angle_diff_signed(sweep_a, ka);
            if diff >= 0.0 && diff < 0.95 {
                let ping = (1.0 - diff / 0.95).powi(2);
                let kr = sample_polar_curve_r(pv_gains, ka, halo_r);
                let kpt = c + Vec2::new(ka.cos(), -ka.sin()) * kr;
                p.circle_filled(
                    kpt,
                    1.2 + ping * 1.8,
                    Color32::from_rgba_unmultiplied(135, 255, 202, (ping * 215.0) as u8),
                );
            }
        }

        // Expanding contour pulse during initial Polar Aim bloom (follows the custom curve shape!)
        if let Some(age) = polar_bloom_age {
            if age < 0.72 {
                let u = (age / 0.72).clamp(0.0, 1.0);
                let scale = 0.85 + u * 0.45;
                let fade = (1.0 - u) * (1.0 - u);
                let mut pulse_pts = Vec::with_capacity(SAMPLES + 1);
                for i in 0..=SAMPLES {
                    let a = (i as f32 / SAMPLES as f32) * std::f32::consts::TAU;
                    let r = sample_polar_curve_r(pv_gains, a, base_halo_r) * scale;
                    pulse_pts.push(c + Vec2::new(a.cos(), -a.sin()) * r);
                }
                p.add(egui::Shape::line(
                    pulse_pts,
                    Stroke::new(
                        1.7_f32 * (1.0 - u * 0.5),
                        Color32::from_rgba_unmultiplied(64, 240, 172, (fade * 175.0) as u8),
                    ),
                ));
            }
        }
    }

    // Build exact full closed CAD silhouette (right flank down, left flank up)
    let mut body_pts: Vec<Pos2> = Vec::with_capacity(G6HE_HALF_PROFILE_MM.len() * 2);
    for &(x, y) in G6HE_HALF_PROFILE_MM {
        body_pts.push(to_pt(x, y));
    }
    for &(x, y) in G6HE_HALF_PROFILE_MM.iter().rev().skip(1) {
        if x > 0.01 {
            body_pts.push(to_pt(-x, y));
        }
    }

    // 2. Soft layered ambient drop shadow
    for &(dy, alpha) in &[(7.0, 26u8), (4.0, 44), (2.0, 58)] {
        let sh: Vec<Pos2> = body_pts.iter().map(|pt| *pt + Vec2::new(0.0, dy)).collect();
        p.add(egui::Shape::convex_polygon(
            sh,
            Color32::from_black_alpha(alpha),
            Stroke::NONE,
        ));
    }

    // 3. Sculpted left-side thumb buttons (protruding 1.6 mm on left flank per CAD)
    for &(y0, y1) in &[(43.5f32, 56.5f32), (59.5, 72.5)] {
        let btn = Rect::from_min_max(to_pt(-32.2, y0), to_pt(-29.4, y1));
        p.rect_filled(btn, 2.5, Color32::from_rgb(56, 65, 84));
        p.rect_stroke(btn, 2.5, Stroke::new(0.9_f32, BORDER_STRONG), StrokeKind::Inside);
    }

    // 4. Main matte-graphite CAD body shell
    p.add(egui::Shape::convex_polygon(
        body_pts.clone(),
        Color32::from_rgb(30, 35, 47),
        Stroke::NONE,
    ));

    // Subtle sculpted matte-graphite surface contour (soft vertical highlight ridge, no hard circles)
    let ridge = Rect::from_min_max(to_pt(-14.0, 58.0), to_pt(14.0, 108.0));
    p.rect_filled(ridge, 14.0 * mm_to_px, Color32::from_rgb(34, 40, 53));

    // 5. Exact curved-seam LMB & RMB Hall-Effect paddles (from CAD seam y≈52.5mm center -> 45.5mm flank)
    let build_paddle = |sign: f32| -> Vec<Pos2> {
        let mut pts = Vec::new();
        // Start just beside center seam near front nose
        let cx = sign * 1.1;
        pts.push(to_pt(cx, 0.8));
        for &(x, y) in G6HE_HALF_PROFILE_MM {
            if x >= 8.0 && y <= 46.0 {
                pts.push(to_pt(sign * (x - 1.2), y + 0.6));
            }
        }
        // Curved crescent trailing seam back to center (matching real G6 HE shell)
        let seam_curve: &[(f32, f32)] = &[
            (28.8, 46.8),
            (25.5, 49.4),
            (20.0, 51.4),
            (12.0, 52.3),
            (1.1, 52.6),
        ];
        for &(sx, sy) in seam_curve {
            pts.push(to_pt(sign * sx, sy));
        }
        if sign < 0.0 {
            pts.reverse();
        }
        pts
    };

    let hall_surge = hall_flash_age
        .map(|age| {
            if age < 0.0 || age > 0.65 {
                0.0
            } else {
                let f = 1.0 - age / 0.65;
                f * f * (0.75 + 0.25 * (age * 70.0).sin())
            }
        })
        .unwrap_or(0.0);

    let lmb_fill = if ci_on {
        let a = (44.0 + hall_surge * 110.0).min(180.0) as u8;
        Color32::from_rgba_unmultiplied(10, 132, 255, a)
    } else {
        Color32::from_rgb(36, 42, 56)
    };
    let rmb_fill = if ci_on {
        let a = (40.0 + hall_surge * 110.0).min(180.0) as u8;
        Color32::from_rgba_unmultiplied(191, 90, 242, a)
    } else {
        Color32::from_rgb(36, 42, 56)
    };
    p.add(egui::Shape::convex_polygon(build_paddle(-1.0), lmb_fill, Stroke::NONE));
    p.add(egui::Shape::convex_polygon(build_paddle(1.0), rmb_fill, Stroke::NONE));

    // Miniature electric lightning arc crackling across LMB & RMB paddles when Hall Strike activates!
    if ci_on && hall_surge > 0.06 {
        let jag = (time_s * 55.0).sin() * 3.0;
        let arc = vec![
            to_pt(-25.0, 24.0),
            to_pt(-14.0, 19.0 + jag),
            to_pt(-4.0, 29.0 - jag * 0.8),
            to_pt(6.0, 18.5 + jag * 0.7),
            to_pt(16.0, 28.0 - jag),
            to_pt(25.0, 23.5),
        ];
        p.add(egui::Shape::line(
            arc.clone(),
            Stroke::new(3.6_f32, Color32::from_rgba_unmultiplied(40, 170, 255, (hall_surge * 120.0) as u8)),
        ));
        p.add(egui::Shape::line(
            arc,
            Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(232, 250, 255, (hall_surge * 250.0) as u8)),
        ));
    }

    // Crisp recessed paddle seam lines (crescent arch + center split)
    let seam_col = Color32::from_rgb(16, 19, 27);
    let mut arch_pts: Vec<Pos2> = Vec::new();
    let arch_half: &[(f32, f32)] = &[
        (30.3, 45.2),
        (28.5, 47.6),
        (24.5, 50.0),
        (18.0, 51.7),
        (10.0, 52.5),
        (0.0, 52.7),
    ];
    for &(ax, ay) in arch_half {
        arch_pts.push(to_pt(-ax, ay));
    }
    for &(ax, ay) in arch_half.iter().rev().skip(1) {
        arch_pts.push(to_pt(ax, ay));
    }
    p.add(egui::Shape::line(arch_pts, Stroke::new(1.5_f32, seam_col)));
    p.line_segment([to_pt(0.0, 0.4), to_pt(0.0, 52.7)], Stroke::new(1.4_f32, seam_col));

    // Outer CAD shell contour stroke (subtle specular edge)
    let mut outline = body_pts;
    outline.push(outline[0]);
    p.add(egui::Shape::line(outline, Stroke::new(1.3_f32, BORDER_STRONG)));

    // 6. Recessed scroll wheel well + notched wheel (exact CAD y=14..33.5 mm, w=10.3 mm)
    let well = Rect::from_min_max(to_pt(-5.2, 13.8), to_pt(5.2, 33.8));
    p.rect_filled(well, 5.0 * mm_to_px, Color32::from_rgb(14, 16, 22));
    p.rect_stroke(well, 5.0 * mm_to_px, Stroke::new(0.9_f32, BORDER_HAIRLINE), StrokeKind::Inside);

    let wheel = Rect::from_min_max(to_pt(-3.5, 16.0), to_pt(3.5, 31.6));
    p.rect_filled(wheel, 3.2 * mm_to_px, Color32::from_rgb(46, 54, 70));
    p.rect_stroke(wheel, 3.2 * mm_to_px, Stroke::new(0.9_f32, BORDER_STRONG), StrokeKind::Inside);
    // Tactile scroll notches
    for step in 0..5 {
        let ny = 18.2 + step as f32 * 2.8;
        p.line_segment(
            [to_pt(-2.5, ny), to_pt(2.5, ny)],
            Stroke::new(0.9_f32, Color32::from_rgb(24, 28, 38)),
        );
    }

    // 7. Crisp CAD-style actuation callouts cleanly outside the Polar Aim halo
    let l_anchor = to_pt(-16.0, 26.0);
    let r_anchor = to_pt(16.0, 26.0);
    let l_end = to_pt(-62.0, 26.0);
    let r_end = to_pt(62.0, 26.0);
    let snipe_active = ci_on && supersnipe_on;
    let snipe_flicker = 0.85 + 0.15 * (time_s * 10.5).sin();
    let snipe_col = Color32::from_rgb(255, (176.0 + 42.0 * snipe_flicker) as u8, 78);
    let l_col = if snipe_active {
        snipe_col
    } else if ci_on {
        ACCENT_BLUE_TEXT
    } else {
        TEXT_SECONDARY
    };
    let r_col = if snipe_active {
        snipe_col
    } else if ci_on {
        ACCENT_PURPLE_TEXT
    } else {
        TEXT_SECONDARY
    };
    let callout_line_col = if snipe_active {
        Color32::from_rgba_unmultiplied(255, 130, 38, (135.0 * snipe_flicker) as u8)
    } else {
        BORDER_STRONG
    };

    p.line_segment([l_anchor, l_end], Stroke::new(1.0_f32, callout_line_col));
    if snipe_active {
        p.circle_filled(
            l_anchor,
            5.2,
            Color32::from_rgba_unmultiplied(255, 92, 16, (68.0 * snipe_flicker) as u8),
        );
    }
    p.circle_filled(l_anchor, 2.4, l_col);
    p.text(
        l_end + Vec2::new(-5.0, 0.0),
        Align2::RIGHT_CENTER,
        format!("{lmb_act_mm:.2} mm"),
        FontId::monospace(11.0),
        l_col,
    );

    p.line_segment([r_anchor, r_end], Stroke::new(1.0_f32, callout_line_col));
    if snipe_active {
        p.circle_filled(
            r_anchor,
            5.2,
            Color32::from_rgba_unmultiplied(255, 92, 16, (68.0 * snipe_flicker) as u8),
        );
    }
    p.circle_filled(r_anchor, 2.4, r_col);
    p.text(
        r_end + Vec2::new(5.0, 0.0),
        Align2::LEFT_CENTER,
        format!("{rmb_act_mm:.2} mm"),
        FontId::monospace(11.0),
        r_col,
    );

    // 8. Clean DPI readout centered on the palm hump
    if dpi > 0 {
        p.text(
            to_pt(0.0, 82.0),
            Align2::CENTER_CENTER,
            format!("{dpi}"),
            FontId::proportional(13.5),
            TEXT_PRIMARY,
        );
        p.text(
            to_pt(0.0, 94.0),
            Align2::CENTER_CENTER,
            "DPI",
            FontId::proportional(9.0),
            TEXT_TERTIARY,
        );
    }
}
