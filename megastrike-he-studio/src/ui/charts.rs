//! Native high-DPI vector charts (Polar Radar, Diverging Bias/TTK Bars,
//! Live Hall Oscilloscope, Click Intent Calibration Scatter) using `egui::Painter`.

use crate::math::click_intent::ClickEventSummary;
use crate::math::purevector::{DIR16_DEGS, DIR16_NAMES, PureVectorFit};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

pub const COL_BG_CARD: Color32 = Color32::from_rgba_premultiplied(12, 13, 18, 214);
pub const COL_BORDER: Color32 = Color32::from_rgb(33, 37, 47);
pub const COL_TEXT: Color32 = Color32::from_rgb(242, 245, 250);
pub const COL_MUTED: Color32 = Color32::from_rgb(142, 152, 170);
pub const COL_ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
pub const COL_GREEN: Color32 = Color32::from_rgb(48, 209, 88);
pub const COL_RED: Color32 = Color32::from_rgb(255, 69, 58);
pub const COL_AMBER: Color32 = Color32::from_rgb(255, 159, 10);
pub const COL_VIOLET: Color32 = Color32::from_rgb(191, 90, 242);

pub fn kpi_card(ui: &mut egui::Ui, label: &str, value: &str, sub: &str, sub_col: Color32) {
    egui::Frame::new()
        .fill(COL_BG_CARD)
        .stroke(Stroke::new(1.0_f32, COL_BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(145.0);
            ui.label(egui::RichText::new(label.to_uppercase()).size(10.5).color(COL_MUTED));
            ui.add_space(3.0);
            ui.label(egui::RichText::new(value).size(17.5).strong().color(COL_TEXT));
            ui.add_space(2.0);
            ui.label(egui::RichText::new(sub).size(11.5).color(sub_col));
        });
}

/// Smooth closed Catmull-Rom spline through N polar points (4 subdivisions per segment).
fn smooth_closed_curve(pts: &[Pos2], subs: usize) -> Vec<Pos2> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(n * subs);
    for i in 0..n {
        let p0 = pts[(i + n - 1) % n];
        let p1 = pts[i];
        let p2 = pts[(i + 1) % n];
        let p3 = pts[(i + 2) % n];
        for s in 0..subs {
            let t = s as f32 / subs as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1.x)
                    + (-p0.x + p2.x) * t
                    + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                    + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
            let y = 0.5
                * ((2.0 * p1.y)
                    + (-p0.y + p2.y) * t
                    + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                    + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
            out.push(Pos2::new(x, y));
        }
    }
    out
}

/// Center-anchored triangle fan fill for any (possibly non-convex!) star-shaped polar polygon.
/// Avoids egui::Shape::convex_polygon self-intersection artifacts on concave polar curves.
fn fill_polar_fan(p: &egui::Painter, center: Pos2, ring: &[Pos2], color: Color32) {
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
        let a = (i + 1) as u32;
        let b = ((i + 1) % n + 1) as u32;
        mesh.indices.push(0);
        mesh.indices.push(a);
        mesh.indices.push(b);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// Draw 16-direction Polar Compass comparing Baseline vs After flick ratios (and optional Gain curve).
pub fn draw_polar_chart(
    ui: &mut egui::Ui,
    size: Vec2,
    before: Option<&PureVectorFit>,
    after: Option<&PureVectorFit>,
    before_label: &str,
    after_label: &str,
    show_fitted_gain: bool,
) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, COL_BG_CARD);
    p.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, COL_BORDER), egui::StrokeKind::Inside);

    // Header + explicit color legend inside card
    let header_x = rect.left() + 14.0;
    let header_y = rect.top() + 12.0;
    p.text(
        Pos2::new(header_x, header_y),
        Align2::LEFT_TOP,
        "Flick Distance by Direction",
        FontId::proportional(13.5),
        COL_TEXT,
    );
    p.text(
        Pos2::new(header_x, header_y + 18.0),
        Align2::LEFT_TOP,
        "1.00 = dead-on target  ·  outside = overshoot  ·  inside = undershoot",
        FontId::proportional(10.5),
        COL_MUTED,
    );

    // Legend row
    let mut lx = header_x;
    let ly = header_y + 37.0;
    let mut draw_legend_item = |col: Color32, text: &str| {
        p.circle_filled(Pos2::new(lx + 4.0, ly + 5.0), 3.8, col);
        let gal = p.layout_no_wrap(text.to_string(), FontId::proportional(10.5), COL_TEXT);
        let tw = gal.size().x;
        p.galley(Pos2::new(lx + 11.0, ly - 1.0), gal, COL_TEXT);
        lx += 11.0 + tw + 14.0;
    };
    if before.is_some() {
        draw_legend_item(COL_RED, before_label);
    }
    if after.is_some() {
        draw_legend_item(COL_GREEN, after_label);
    }
    if show_fitted_gain && before.or(after).is_some() {
        draw_legend_item(COL_ACCENT, "Mouse Gain ×");
    }

    let plot_top = header_y + 54.0;
    let plot_h = (rect.bottom() - plot_top - 12.0).max(120.0);
    let plot_w = (rect.width() - 24.0).max(120.0);
    let center = Pos2::new(rect.center().x, plot_top + plot_h * 0.5);
    let max_r = (plot_w.min(plot_h) * 0.40).max(46.0);

    // Dynamic radial scale centered at 1.00 so curves never look squished or clipped
    let mut max_dev = 0.14_f64;
    if let Some(b) = before {
        for d in &b.dir16 {
            max_dev = max_dev.max((d.flick_ratio - 1.0).abs());
        }
        if show_fitted_gain {
            for &g in &b.gains16 {
                max_dev = max_dev.max((g - 1.0).abs());
            }
        }
    }
    if let Some(a) = after {
        for d in &a.dir16 {
            max_dev = max_dev.max((d.flick_ratio - 1.0).abs());
        }
    }
    let span = ((max_dev * 1.18).max(0.15)).min(0.32) as f32;
    let r_min = 1.0 - span;
    let r_max = 1.0 + span;
    let map_r = |ratio: f64| -> f32 {
        (((ratio as f32) - r_min) / (r_max - r_min)).clamp(0.08, 1.06) * max_r
    };

    // Concentric guide rings (inner, 1.00 target ring, outer)
    let step = if span > 0.22 { 0.10_f64 } else { 0.05_f64 };
    for k in -3i32..=3 {
        let rv = 1.0 + k as f64 * step;
        if (rv as f32) < r_min + 0.01 || (rv as f32) > r_max + 0.01 {
            continue;
        }
        let rr = map_r(rv);
        let is_unit = k == 0;
        let col = if is_unit {
            Color32::from_rgba_unmultiplied(235, 241, 250, 175)
        } else {
            Color32::from_rgba_unmultiplied(100, 116, 139, 48)
        };
        p.circle_stroke(center, rr, Stroke::new(if is_unit { 1.6_f32 } else { 1.0_f32 }, col));
        if is_unit || k.abs() == 2 || (step >= 0.10 && k.abs() == 1) {
            p.text(
                Pos2::new(center.x + 5.0, center.y - rr + 7.0),
                Align2::LEFT_CENTER,
                format!("{rv:.2}"),
                FontId::monospace(9.5),
                if is_unit { COL_TEXT } else { COL_MUTED },
            );
        }
    }

    // Hover direction detection (16 sectors)
    let hover_dir: Option<usize> = resp.hover_pos().and_then(|hp| {
        let dv = hp - center;
        if dv.length() <= max_r + 22.0 && dv.length() >= 8.0 {
            let mut deg = (-dv.y).atan2(dv.x).to_degrees();
            if deg < 0.0 {
                deg += 360.0;
            }
            Some((((deg + 11.25) / 22.5).floor() as usize) % 16)
        } else {
            None
        }
    });

    // 16 Compass spokes (8 primary labels + 8 subtle intermediate 22.5 deg spokes)
    for i in 0..16 {
        let a = (DIR16_DEGS[i] as f32).to_radians();
        let dir = Vec2::new(a.cos(), -a.sin());
        let is_primary = i % 2 == 0;
        let is_hov = hover_dir == Some(i);
        p.line_segment(
            [center, center + dir * max_r],
            Stroke::new(
                if is_hov { 1.6_f32 } else { 1.0_f32 },
                if is_hov {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 160)
                } else {
                    Color32::from_rgba_unmultiplied(100, 116, 139, if is_primary { 58 } else { 24 })
                },
            ),
        );
        if is_primary || is_hov {
            p.text(
                center + dir * (max_r + 15.0),
                Align2::CENTER_CENTER,
                DIR16_NAMES[i],
                FontId::proportional(if is_hov { 11.5 } else { 10.5 }),
                if is_hov { COL_TEXT } else { COL_MUTED },
            );
        }
    }

    let draw_smooth_poly = |pts: &[Pos2], stroke_col: Color32, fill_alpha: u8, width: f32| {
        if pts.len() < 3 {
            return;
        }
        let smooth = smooth_closed_curve(pts, 4);
        if fill_alpha > 0 {
            let fill = Color32::from_rgba_unmultiplied(
                stroke_col.r(),
                stroke_col.g(),
                stroke_col.b(),
                fill_alpha,
            );
            fill_polar_fan(&p, center, &smooth, fill);
        }
        let mut closed = smooth;
        closed.push(closed[0]);
        p.add(egui::Shape::line(closed, Stroke::new(width, stroke_col)));
        for (i, &pt) in pts.iter().enumerate() {
            let r = if hover_dir == Some(i) { 4.2 } else { 2.4 };
            p.circle_filled(pt, r, stroke_col);
        }
    };

    if let Some(bef) = before {
        let pts: Vec<Pos2> = bef
            .dir16
            .iter()
            .map(|d| {
                let a = (d.angle_deg as f32).to_radians();
                center + Vec2::new(a.cos(), -a.sin()) * map_r(d.flick_ratio)
            })
            .collect();
        draw_smooth_poly(&pts, COL_RED, 28, 2.0);
    }

    if let Some(aft) = after {
        let pts: Vec<Pos2> = aft
            .dir16
            .iter()
            .map(|d| {
                let a = (d.angle_deg as f32).to_radians();
                center + Vec2::new(a.cos(), -a.sin()) * map_r(d.flick_ratio)
            })
            .collect();
        draw_smooth_poly(&pts, COL_GREEN, 34, 2.2);
    }

    if show_fitted_gain {
        if let Some(fit) = before.or(after) {
            let pts: Vec<Pos2> = fit
                .gains16
                .iter()
                .enumerate()
                .map(|(i, &g)| {
                    let a = (i as f32 * 22.5).to_radians();
                    center + Vec2::new(a.cos(), -a.sin()) * map_r(g)
                })
                .collect();
            draw_smooth_poly(&pts, COL_ACCENT, 0, 1.8);
        }
    }

    // Hover detail tooltip
    if let Some(idx) = hover_dir {
        let mut lines = vec![format!("{} ({:.1}°)", DIR16_NAMES[idx], DIR16_DEGS[idx])];
        if let Some(b) = before {
            let d = &b.dir16[idx];
            lines.push(format!(
                "{before_label}: {:.3}× ({:+.1}%) · {:.0} ms",
                d.flick_ratio, d.overshoot_pct, d.med_ttk_ms
            ));
        }
        if let Some(a) = after {
            let d = &a.dir16[idx];
            lines.push(format!(
                "{after_label}: {:.3}× ({:+.1}%) · {:.0} ms",
                d.flick_ratio, d.overshoot_pct, d.med_ttk_ms
            ));
        }
        if let Some(f) = before.or(after) {
            lines.push(format!("Mouse Gain: {:.3}×", f.gains16[idx]));
        }
        resp.on_hover_text(lines.join("\n"));
    }
}

/// Draw per-direction diverging overshoot/undershoot bars + median TTK comparison.
pub fn draw_bias_bar_chart(
    ui: &mut egui::Ui,
    size: Vec2,
    before: Option<&PureVectorFit>,
    after: Option<&PureVectorFit>,
    before_label: &str,
    after_label: &str,
) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, COL_BG_CARD);
    p.rect_stroke(rect, 10.0, Stroke::new(1.0_f32, COL_BORDER), egui::StrokeKind::Inside);

    // Header + explicit explanation + legend
    let header_x = rect.left() + 14.0;
    let header_y = rect.top() + 12.0;
    p.text(
        Pos2::new(header_x, header_y),
        Align2::LEFT_TOP,
        "Per-Direction Overshoot & Time-to-Kill",
        FontId::proportional(13.5),
        COL_TEXT,
    );
    p.text(
        Pos2::new(header_x, header_y + 18.0),
        Align2::LEFT_TOP,
        "← Undershoot (%)   |   0% = Perfect   |   Overshoot (%) →",
        FontId::proportional(10.5),
        COL_MUTED,
    );

    let mut lx = header_x;
    let ly = header_y + 37.0;
    let mut draw_legend_item = |col: Color32, text: &str| {
        p.rect_filled(
            Rect::from_min_size(Pos2::new(lx, ly + 2.0), Vec2::new(8.0, 7.0)),
            1.5,
            col,
        );
        let gal = p.layout_no_wrap(text.to_string(), FontId::proportional(10.5), COL_TEXT);
        let tw = gal.size().x;
        p.galley(Pos2::new(lx + 12.0, ly - 1.0), gal, COL_TEXT);
        lx += 12.0 + tw + 14.0;
    };
    if before.is_some() {
        draw_legend_item(COL_RED, before_label);
    }
    if after.is_some() {
        draw_legend_item(COL_GREEN, after_label);
    }

    let compact = rect.width() < 420.0;
    let pad_l = 42.0;
    let pad_r = if compact { 88.0 } else { 126.0 };
    let pad_t = 68.0;
    let pad_b = 24.0;
    let chart_w = (rect.width() - pad_l - pad_r).max(80.0);
    let chart_h = (rect.height() - pad_t - pad_b).max(160.0);
    let row_h = chart_h / 16.0;

    // Right column header
    p.text(
        Pos2::new(rect.right() - 10.0, pad_t - 10.0),
        Align2::RIGHT_CENTER,
        if before.is_some() && after.is_some() { "TTK (ms)" } else { "Bias | TTK" },
        FontId::proportional(10.0),
        COL_MUTED,
    );

    // Dynamic symmetric X range so bars never clip
    let mut max_abs = 12.0_f32;
    for fit in [before, after].into_iter().flatten() {
        for d in &fit.dir16 {
            max_abs = max_abs.max(d.overshoot_pct.abs() as f32);
        }
    }
    let lim = ((max_abs / 5.0).ceil() * 5.0).clamp(12.0, 30.0);
    let min_v = -lim;
    let max_v = lim;
    let map_x = |v: f32| -> f32 {
        rect.left() + pad_l + ((v.clamp(min_v, max_v) - min_v) / (max_v - min_v)) * chart_w
    };
    let x0 = map_x(0.0);

    let tick_step = if lim >= 25.0 { 10.0 } else { 5.0 };
    let mut tick = -lim;
    while tick <= lim + 0.1 {
        let x = map_x(tick);
        let is0 = tick.abs() < 0.1;
        p.line_segment(
            [Pos2::new(x, rect.top() + pad_t - 2.0), Pos2::new(x, rect.bottom() - pad_b + 2.0)],
            Stroke::new(
                if is0 { 1.4_f32 } else { 1.0_f32 },
                if is0 {
                    Color32::from_rgba_unmultiplied(235, 241, 250, 175)
                } else {
                    Color32::from_rgba_unmultiplied(100, 116, 139, 45)
                },
            ),
        );
        if !compact || is0 || (tick.abs() - lim).abs() < 0.1 || (tick.abs() - lim * 0.5).abs() < 2.6 {
            p.text(
                Pos2::new(x, rect.bottom() - 11.0),
                Align2::CENTER_CENTER,
                format!("{}{:.0}%", if tick > 0.1 { "+" } else { "" }, tick),
                FontId::monospace(9.5),
                if is0 { COL_TEXT } else { COL_MUTED },
            );
        }
        tick += tick_step;
    }

    let hover_row: Option<usize> = resp.hover_pos().and_then(|hp| {
        if hp.y >= rect.top() + pad_t && hp.y <= rect.bottom() - pad_b {
            let idx = ((hp.y - (rect.top() + pad_t)) / row_h).floor() as isize;
            if (0..16).contains(&idx) {
                Some(idx as usize)
            } else {
                None
            }
        } else {
            None
        }
    });

    for i in 0..16 {
        let y = rect.top() + pad_t + i as f32 * row_h;
        if hover_row == Some(i) {
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(rect.left() + 6.0, y),
                    Pos2::new(rect.right() - 6.0, y + row_h),
                ),
                4.0,
                Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            );
        }

        p.text(
            Pos2::new(rect.left() + pad_l - 6.0, y + row_h * 0.5),
            Align2::RIGHT_CENTER,
            DIR16_NAMES[i],
            FontId::monospace(if i % 2 == 0 { 10.5 } else { 9.5 }),
            if hover_row == Some(i) || i % 2 == 0 { COL_TEXT } else { COL_MUTED },
        );

        let bar_h = if before.is_some() && after.is_some() {
            (row_h * 0.34).clamp(4.0, 7.0)
        } else {
            (row_h * 0.54).clamp(5.0, 9.0)
        };
        if let Some(bef) = before {
            let ov = bef.dir16[i].overshoot_pct as f32;
            let xb = map_x(ov);
            let y_top = if after.is_some() { y + row_h * 0.12 } else { y + (row_h - bar_h) * 0.5 };
            let r = Rect::from_min_max(
                Pos2::new(x0.min(xb), y_top),
                Pos2::new(x0.max(xb).max(x0.min(xb) + 2.0), y_top + bar_h),
            );
            p.rect_filled(r, 1.5, COL_RED);
        }
        if let Some(aft) = after {
            let ov = aft.dir16[i].overshoot_pct as f32;
            let xa = map_x(ov);
            let y_top = if before.is_some() { y + row_h * 0.54 } else { y + (row_h - bar_h) * 0.5 };
            let r = Rect::from_min_max(
                Pos2::new(x0.min(xa), y_top),
                Pos2::new(x0.max(xa).max(x0.min(xa) + 2.0), y_top + bar_h),
            );
            p.rect_filled(r, 1.5, COL_GREEN);
        }

        // Right-side TTK comparison label
        let (txt, col) = match (before, after) {
            (Some(b), Some(a)) => {
                let bt = b.dir16[i].med_ttk_ms.round() as i32;
                let at = a.dir16[i].med_ttk_ms.round() as i32;
                let dt = at - bt;
                let c = if dt <= -10 { COL_GREEN } else if dt >= 20 { COL_RED } else { COL_MUTED };
                if compact {
                    (format!("{bt}→{at}"), c)
                } else {
                    (format!("{bt}→{at}ms ({dt:+})"), c)
                }
            }
            (Some(b), None) => (
                if compact {
                    format!("{:+.0}% · {:.0}ms", b.dir16[i].overshoot_pct, b.dir16[i].med_ttk_ms)
                } else {
                    format!("{:+.1}% | {:.0}ms", b.dir16[i].overshoot_pct, b.dir16[i].med_ttk_ms)
                },
                COL_MUTED,
            ),
            (None, Some(a)) => (
                format!("{:+.1}% | {:.0}ms", a.dir16[i].overshoot_pct, a.dir16[i].med_ttk_ms),
                COL_GREEN,
            ),
            (None, None) => (String::new(), COL_MUTED),
        };
        p.text(
            Pos2::new(rect.right() - 10.0, y + row_h * 0.5),
            Align2::RIGHT_CENTER,
            txt,
            FontId::monospace(9.5),
            col,
        );
    }

    if let Some(idx) = hover_row {
        let mut lines = vec![format!("{} ({:.1}°)", DIR16_NAMES[idx], DIR16_DEGS[idx])];
        if let Some(b) = before {
            let d = &b.dir16[idx];
            lines.push(format!(
                "{before_label}: {:+.1}% bias · {:.0} ms TTK",
                d.overshoot_pct, d.med_ttk_ms
            ));
        }
        if let Some(a) = after {
            let d = &a.dir16[idx];
            lines.push(format!(
                "{after_label}: {:+.1}% bias · {:.0} ms TTK",
                d.overshoot_pct, d.med_ttk_ms
            ));
        }
        resp.on_hover_text(lines.join("\n"));
    }
}

/// Draw standalone 16-knot live hardware PureVector curve (when no new calibration session is open yet).
pub fn draw_live_pv_polar(ui: &mut egui::Ui, size: Vec2, gain_q15: &[u16; 16], enabled: bool) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 12.0, Color32::from_rgba_unmultiplied(7, 9, 13, 224));
    p.rect_stroke(rect, 12.0, Stroke::new(1.0_f32, COL_BORDER), egui::StrokeKind::Inside);

    let center = rect.center() + Vec2::new(0.0, 2.0);
    let max_r = (rect.width().min(rect.height()) * 0.37).max(40.0);
    let r_min = 0.80f32;
    let r_max = 1.20f32;
    let map_r = |g: f32| -> f32 { ((g - r_min) / (r_max - r_min)).clamp(0.08, 1.12) * max_r };

    for &rv in &[0.85f32, 0.90, 0.95, 1.00, 1.05, 1.10, 1.15] {
        let rr = map_r(rv);
        let is1 = (rv - 1.0).abs() < 1e-4;
        let col = if is1 {
            Color32::from_rgba_unmultiplied(242, 245, 250, 130)
        } else {
            Color32::from_rgba_unmultiplied(142, 152, 170, 35)
        };
        p.circle_stroke(center, rr, Stroke::new(if is1 { 1.3_f32 } else { 1.0_f32 }, col));
        if (rv - 0.90).abs() < 0.01 || is1 || (rv - 1.10).abs() < 0.01 {
            p.text(
                Pos2::new(center.x + 4.0, center.y - rr + 7.0),
                Align2::LEFT_CENTER,
                format!("{rv:.2}×"),
                FontId::proportional(9.5),
                COL_MUTED,
            );
        }
    }

    for i in 0..16 {
        let a = (DIR16_DEGS[i] as f32).to_radians();
        let dir = Vec2::new(a.cos(), -a.sin());
        let is_primary = i % 2 == 0;
        p.line_segment(
            [center, center + dir * max_r],
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(142, 152, 170, if is_primary { 40 } else { 20 }),
            ),
        );
        if is_primary {
            p.text(
                center + dir * (max_r + 15.0),
                Align2::CENTER_CENTER,
                DIR16_NAMES[i],
                FontId::proportional(11.0),
                COL_MUTED,
            );
        }
    }

    let col = if enabled { COL_GREEN } else { COL_MUTED };
    let pts: Vec<Pos2> = gain_q15
        .iter()
        .enumerate()
        .map(|(i, &q)| {
            let a = (i as f32 * 22.5).to_radians();
            let g = q as f32 / 32768.0;
            center + Vec2::new(a.cos(), -a.sin()) * map_r(g)
        })
        .collect();
    if pts.len() >= 3 {
        let smooth = smooth_closed_curve(&pts, 4);
        let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), if enabled { 34 } else { 16 });
        fill_polar_fan(&p, center, &smooth, fill);
        let mut closed = smooth;
        closed.push(closed[0]);
        p.add(egui::Shape::line(closed, Stroke::new(2.2_f32, col)));
        for &pt in &pts {
            p.circle_filled(pt, 2.5, col);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScopeClickMarker {
    pub t_s: f64,
    pub is_optical: bool,
    pub is_right: bool,
}

/// Real-time dual-channel Hall Effect oscilloscope (LMB + RMB travel in mm) on a fixed
/// wall-clock timebase so radio/USB polling-rate changes never speed up or slow down the trace.
pub fn draw_hall_scope(
    ui: &mut egui::Ui,
    size: Vec2,
    l_travel: &[(f64, f32)],
    r_travel: &[(f64, f32)],
    markers: &[ScopeClickMarker],
    now_s: f64,
    window_s: f64,
    l_act_mm: f32,
    r_act_mm: f32,
    cps_live: [u32; 2],
    cps_peak: [u32; 2],
) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 11.0, Color32::from_rgba_unmultiplied(7, 9, 13, 224));
    p.rect_stroke(rect, 11.0, Stroke::new(1.0_f32, COL_BORDER), egui::StrokeKind::Inside);

    let pad_l = 38.0;
    let pad_r = 12.0;
    let pad_t = 14.0;
    let pad_b = 20.0;
    let cw = (rect.width() - pad_l - pad_r).max(40.0);
    let ch = (rect.height() - pad_t - pad_b).max(40.0);
    let win = window_s.max(0.5);

    let map_x = |t: f64| -> f32 {
        let age = (now_s - t).clamp(0.0, win);
        rect.right() - pad_r - ((age / win) as f32) * cw
    };
    let map_y = |mm: f32| -> f32 {
        rect.bottom() - pad_b - (mm.clamp(0.0, 0.72) / 0.72) * ch
    };

    // Vertical fixed wall-clock gridlines (-2.0s, -1.5s, -1.0s, -0.5s, now)
    for step in 0..=5 {
        let age = step as f64 * 0.5;
        if age > win + 1e-6 {
            continue;
        }
        let x = rect.right() - pad_r - ((age / win) as f32) * cw;
        p.line_segment(
            [Pos2::new(x, rect.top() + pad_t), Pos2::new(x, rect.bottom() - pad_b)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(100, 116, 139, 26)),
        );
        if step == 0 || step % 2 == 0 {
            let lbl = if step == 0 {
                "now".to_string()
            } else {
                format!("-{:.0}s", age)
            };
            p.text(
                Pos2::new(x, rect.bottom() - 8.0),
                if step == 0 { Align2::RIGHT_CENTER } else { Align2::CENTER_CENTER },
                lbl,
                FontId::monospace(9.0),
                COL_MUTED,
            );
        }
    }

    for &mm in &[0.0f32, 0.10, 0.25, 0.50, 0.70] {
        let y = map_y(mm);
        p.line_segment(
            [Pos2::new(rect.left() + pad_l, y), Pos2::new(rect.right() - pad_r, y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(100, 116, 139, 45)),
        );
        p.text(
            Pos2::new(rect.left() + pad_l - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{mm:.2}"),
            FontId::monospace(9.5),
            COL_MUTED,
        );
    }

    // Actuation threshold lines
    let yl = map_y(l_act_mm);
    p.line_segment(
        [Pos2::new(rect.left() + pad_l, yl), Pos2::new(rect.right() - pad_r, yl)],
        Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(56, 189, 248, 120)),
    );
    if (r_act_mm - l_act_mm).abs() > 0.01 {
        let yr = map_y(r_act_mm);
        p.line_segment(
            [Pos2::new(rect.left() + pad_l, yr), Pos2::new(rect.right() - pad_r, yr)],
            Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(167, 139, 250, 120)),
        );
    }

    // Vertical accepted-click trigger markers: Green = Hall Trigger, White = Optical Fallback
    let t_min = now_s - win;
    for m in markers {
        if m.t_s < t_min || m.t_s > now_s + 0.05 {
            continue;
        }
        let x = map_x(m.t_s);
        let (line_col, cap_col) = if m.is_optical {
            (
                Color32::from_rgba_unmultiplied(245, 248, 255, 215),
                Color32::WHITE,
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(48, 209, 88, 210),
                COL_GREEN,
            )
        };
        p.line_segment(
            [Pos2::new(x, rect.top() + pad_t), Pos2::new(x, rect.bottom() - pad_b)],
            Stroke::new(1.6_f32, line_col),
        );
        p.circle_filled(Pos2::new(x, rect.top() + pad_t + 2.0), 2.6, cap_col);
        p.text(
            Pos2::new(x + 3.0, rect.top() + pad_t + 3.0),
            Align2::LEFT_TOP,
            if m.is_right { "R" } else { "L" },
            FontId::monospace(8.5),
            cap_col,
        );
    }

    let draw_trace = |vals: &[(f64, f32)], col: Color32| {
        if vals.len() < 2 {
            return;
        }
        let pts: Vec<Pos2> = vals
            .iter()
            .filter(|&&(t, _)| t >= t_min)
            .map(|&(t, mm)| Pos2::new(map_x(t), map_y(mm)))
            .collect();
        if pts.len() >= 2 {
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, col)));
        }
    };
    draw_trace(r_travel, COL_VIOLET);
    draw_trace(l_travel, COL_ACCENT);

    // Compact top-left hardware CPS readout + top-right trigger legend
    let ly = rect.top() + 8.0;
    let total_cps = cps_live[0] + cps_live[1];
    let peak_max = cps_peak[0].max(cps_peak[1]);
    let cps_txt = if peak_max > 0 {
        format!("CPS  L {:2} · R {:2}  (Peak {peak_max})", cps_live[0], cps_live[1])
    } else {
        format!("CPS  L {:2} · R {:2}", cps_live[0], cps_live[1])
    };
    let cps_col = if total_cps >= 20 {
        COL_GREEN
    } else if total_cps > 0 {
        COL_TEXT
    } else {
        COL_MUTED
    };
    p.text(
        Pos2::new(rect.left() + pad_l + 4.0, ly),
        Align2::LEFT_CENTER,
        cps_txt,
        FontId::monospace(9.5),
        cps_col,
    );

    let lx = rect.right() - pad_r - 4.0;
    p.text(
        Pos2::new(lx, ly),
        Align2::RIGHT_CENTER,
        "│ Optical",
        FontId::monospace(9.5),
        Color32::from_rgba_unmultiplied(245, 248, 255, 220),
    );
    p.text(
        Pos2::new(lx - 66.0, ly),
        Align2::RIGHT_CENTER,
        "│ Hall",
        FontId::monospace(9.5),
        COL_GREEN,
    );
}

/// Click Intent Calibration Scatter (v8 velocity vs peak travel) with threshold line.
pub fn draw_ci_cal_scatter(
    ui: &mut egui::Ui,
    size: Vec2,
    events: &[ClickEventSummary],
    v_thresh: i32,
    depth_override_mm: f32,
) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 11.0, Color32::from_rgba_unmultiplied(7, 9, 13, 224));
    p.rect_stroke(rect, 11.0, Stroke::new(1.0_f32, COL_BORDER), egui::StrokeKind::Inside);

    let pad_l = 42.0;
    let pad_r = 14.0;
    let pad_t = 16.0;
    let pad_b = 24.0;
    let cw = (rect.width() - pad_l - pad_r).max(60.0);
    let ch = (rect.height() - pad_t - pad_b).max(60.0);

    let max_v = events
        .iter()
        .map(|e| e.v8_mv_s)
        .fold(4000.0f32, f32::max)
        .clamp(3000.0, 25000.0);

    let map_x = |v: f32| -> f32 {
        rect.left() + pad_l + (v.clamp(0.0, max_v) / max_v) * cw
    };
    let map_y = |mm: f32| -> f32 {
        rect.bottom() - pad_b - (mm.clamp(0.0, 0.72) / 0.72) * ch
    };

    // Decision boundary lines
    let xv = map_x(v_thresh as f32);
    p.line_segment(
        [Pos2::new(xv, rect.top() + pad_t), Pos2::new(xv, rect.bottom() - pad_b)],
        Stroke::new(1.8_f32, COL_GREEN),
    );
    if depth_override_mm > 0.01 {
        let yo = map_y(depth_override_mm);
        p.line_segment(
            [Pos2::new(rect.left() + pad_l, yo), Pos2::new(rect.right() - pad_r, yo)],
            Stroke::new(1.4_f32, COL_AMBER),
        );
    }

    for ev in events {
        let pt = Pos2::new(map_x(ev.v8_mv_s), map_y(ev.peak_travel_mm));
        if ev.is_intentional {
            p.circle_filled(pt, 4.0, COL_ACCENT);
        } else {
            p.circle_stroke(pt, 4.5, Stroke::new(2.0_f32, COL_RED));
        }
    }

    p.text(
        Pos2::new(rect.center().x, rect.bottom() - 10.0),
        Align2::CENTER_CENTER,
        format!("Pre-actuation velocity v(8ms) [0 .. {max_v:.0} mV/s]  |  Green = v_min ({v_thresh})"),
        FontId::proportional(10.0),
        COL_MUTED,
    );
}
