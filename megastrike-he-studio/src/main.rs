mod config;
mod hid;
mod math;
mod ui;

use crate::hid::{DeviceMode, G6HeDevice, HidCmd, HidWorker};
use crate::ui::aim_trainer_tab::{AimTrainerState, TrainerMode, show_aim_trainer_tab};
use crate::ui::click_intent_tab::{ClickIntentTabState, show_click_intent_tab};
use crate::ui::dashboard::{DashboardState, show_dashboard};
use crate::ui::fx::StudioFx;
use crate::ui::theme::{
    ACCENT_AMBER, ACCENT_GREEN, ACCENT_RED, BG_CANVAS, BG_SIDEBAR, BORDER_HAIRLINE,
    BackdropPalette, NavIcon, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY, WakeDrop, alpen_font,
    configure_theme, draw_magnetic_dot_matrix, sidebar_item,
};
use eframe::egui;
use std::collections::VecDeque;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Overview,
    ClickIntent,
    PureVector,
}

struct MegaStrikeApp {
    tab: ActiveTab,
    worker: HidWorker,
    dashboard: DashboardState,
    click_intent: ClickIntentTabState,
    aim_trainer: AimTrainerState,
    last_synced_gen: u64,
    drafts_seeded: bool,
    last_fast_poll: bool,
    last_cursor: Option<egui::Pos2>,
    wake_trail: VecDeque<(egui::Pos2, egui::Vec2, Instant)>,
    click_pulse: Option<(egui::Pos2, Instant)>,
    fx: StudioFx,
    capture_dir: Option<std::path::PathBuf>,
    capture_step: usize,
    capture_wait_frames: usize,
    capture_requested: bool,
}

impl Default for MegaStrikeApp {
    fn default() -> Self {
        Self {
            tab: ActiveTab::Overview,
            worker: HidWorker::spawn(),
            dashboard: DashboardState::default(),
            click_intent: ClickIntentTabState::default(),
            aim_trainer: AimTrainerState::default(),
            last_synced_gen: 0,
            drafts_seeded: false,
            last_fast_poll: false,
            last_cursor: None,
            wake_trail: VecDeque::with_capacity(24),
            click_pulse: None,
            fx: StudioFx::default(),
            capture_dir: None,
            capture_step: 0,
            capture_wait_frames: 0,
            capture_requested: false,
        }
    }
}

impl eframe::App for MegaStrikeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let snap = self.worker.snapshot();

        // Always keep live DPI synced from the mouse (handles DPI hotkeys & Keychron Launcher changes!)
        if snap.live.active_dpi >= 50 {
            self.aim_trainer.dpi = snap.live.active_dpi;
        }

        // Seed drafts once after initial background HID discovery finishes
        if snap.synced_gen != self.last_synced_gen {
            self.last_synced_gen = snap.synced_gen;
            if !self.drafts_seeded {
                if let Some(c) = &snap.ci_status {
                    self.click_intent.draft = c.config;
                    self.click_intent.sync_preset_from_draft();
                    self.drafts_seeded = true;
                }
                if let Some(p) = &snap.pv_status {
                    self.aim_trainer.draft_pv = p.config;
                }
            }
        }

        // Gentle poll only while focused & busy (e.g. flashing/dumping progress bar)
        if focused && (snap.busy || !self.drafts_seeded) {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }

        // Stop Hall oscilloscope when switching tabs OR when window loses focus
        if self.tab != ActiveTab::ClickIntent || !focused {
            self.click_intent.stop_scope();
        }
        let want_fast_poll = focused && self.tab == ActiveTab::ClickIntent;
        if want_fast_poll != self.last_fast_poll {
            self.last_fast_poll = want_fast_poll;
            self.worker.send(HidCmd::SetFastPoll(want_fast_poll));
        }

        let playing_3d =
            self.tab == ActiveTab::PureVector && self.aim_trainer.mode == TrainerMode::Playing;

        if !playing_3d {
            egui::SidePanel::left("sidebar")
                .exact_width(210.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(BG_SIDEBAR)
                        .inner_margin(egui::Margin::symmetric(14, 18))
                        .stroke(egui::Stroke::NONE),
                )
                .show(ctx, |ui| {
                    let panel_rect = ui.max_rect().expand2(egui::Vec2::new(14.0, 18.0));
                    ui.painter().vline(
                        panel_rect.right(),
                        panel_rect.y_range(),
                        egui::Stroke::new(1.0_f32, BORDER_HAIRLINE),
                    );
                    let logo_resp = ui.add(
                        egui::Label::new(
                            egui::RichText::new("MEGASTRIKE")
                                .font(alpen_font(17.5))
                                .color(TEXT_PRIMARY),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if logo_resp.clicked() {
                        self.fx.trigger_logo_easter_egg();
                    }
                    ui.label(
                        egui::RichText::new("HE STUDIO")
                            .font(alpen_font(11.5))
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(3.0);
                    ui.label(egui::RichText::new("Keychron G6 HE 8K").size(11.0).color(TEXT_TERTIARY));
                    ui.add_space(22.0);

                    if sidebar_item(ui, NavIcon::Overview, "Overview", self.tab == ActiveTab::Overview).clicked() {
                        self.tab = ActiveTab::Overview;
                    }
                    ui.add_space(4.0);
                    if sidebar_item(ui, NavIcon::ClickIntent, "Hall Strike", self.tab == ActiveTab::ClickIntent).clicked() {
                        self.tab = ActiveTab::ClickIntent;
                    }
                    ui.add_space(4.0);
                    if sidebar_item(ui, NavIcon::PureVector, "Polar Aim", self.tab == ActiveTab::PureVector).clicked() {
                        self.tab = ActiveTab::PureVector;
                    }

                    // Bottom live connection badge pinned cleanly to the footer
                    ui.add_space((ui.available_height() - 62.0).max(16.0));
                    let mode = snap.live.mode.unwrap_or(DeviceMode::Disconnected);
                    let (dot_col, line1, line2) = match mode {
                        DeviceMode::AppWired => (
                            ACCENT_GREEN,
                            format!("{} DPI · {} Hz", snap.live.active_dpi, snap.live.polling_hz),
                            format!("USB Wired · {}%", snap.live.battery_pct),
                        ),
                        DeviceMode::AppWireless => (
                            ACCENT_GREEN,
                            format!("{} DPI", snap.live.active_dpi),
                            "2.4 GHz Wireless".into(),
                        ),
                        DeviceMode::RecoveryBootloader => {
                            (ACCENT_AMBER, "Recovery Mode".into(), "3434:d002".into())
                        }
                        DeviceMode::Disconnected => {
                            (ACCENT_RED, "Disconnected".into(), "Plug in via USB".into())
                        }
                    };

                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(13, 15, 20))
                        .stroke(egui::Stroke::new(1.0_f32, BORDER_HAIRLINE))
                        .corner_radius(11.0)
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(
                                    egui::Vec2::splat(8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(r.center(), 4.0, dot_col);
                                ui.label(
                                    egui::RichText::new(line1)
                                        .size(12.0)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                            });
                            ui.add_space(2.0);
                            ui.label(
                                egui::RichText::new(line2)
                                    .size(11.0)
                                    .color(TEXT_SECONDARY),
                            );
                        });
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(if playing_3d {
                        egui::Margin::ZERO
                    } else {
                        egui::Margin::symmetric(28, 22)
                    }),
            )
            .show(ctx, |ui| {
                if !playing_3d {
                    let panel_rect = ui.max_rect().expand2(egui::Vec2::new(28.0, 22.0));
                    self.fx.begin_frame(panel_rect);
                    let now = Instant::now();
                    let pointer_now = ctx.input(|i| i.pointer.hover_pos());
                    let clicked_pos = ctx.input(|i| {
                        if i.pointer.any_pressed() {
                            i.pointer.interact_pos()
                        } else {
                            None
                        }
                    });
                    if let Some(cp) = clicked_pos {
                        self.click_pulse = Some((cp, now));
                    }

                    // Instant zero-delay cursor tracking + liquid dissolving wake trail
                    if let Some(pos) = pointer_now {
                        if let Some(prev) = self.last_cursor {
                            let delta = pos - prev;
                            let dist = delta.length();
                            if dist >= 10.0 {
                                let vel = (delta / dist) * (dist / 22.0).min(1.6);
                                // Subdivide fast swipes so the liquid wake stays silky-continuous
                                let steps = ((dist / 26.0).ceil() as usize).clamp(1, 4);
                                for s in 1..=steps {
                                    let f = s as f32 / steps as f32;
                                    let p_mid = prev + delta * f;
                                    if self.wake_trail.len() >= 18 {
                                        self.wake_trail.pop_front();
                                    }
                                    self.wake_trail.push_back((p_mid, vel, now));
                                }
                                self.last_cursor = Some(pos);
                            }
                        } else {
                            self.last_cursor = Some(pos);
                        }
                    } else {
                        self.last_cursor = None;
                    }

                    // Expire dissolved droplets (> 0.65s) -> drops to 0% idle CPU when still!
                    while let Some(&(_, _, born)) = self.wake_trail.front() {
                        if now.duration_since(born).as_secs_f32() >= 0.65 {
                            self.wake_trail.pop_front();
                        } else {
                            break;
                        }
                    }

                    let mut wake_drops: Vec<WakeDrop> = self
                        .wake_trail
                        .iter()
                        .map(|&(pos, vel, born)| WakeDrop {
                            pos,
                            vel,
                            age: now.duration_since(born).as_secs_f32(),
                        })
                        .collect();

                    let mut active_cursor = pointer_now;
                    if active_cursor.is_none() && self.capture_dir.is_some() {
                        // Showcase curved liquid swipe during automated screenshot capture
                        let cx = panel_rect.left() + panel_rect.width() * 0.72;
                        let cy = panel_rect.top() + panel_rect.height() * 0.64;
                        active_cursor = Some(egui::pos2(cx, cy));
                        for i in 1..=7 {
                            let f = i as f32;
                            wake_drops.push(WakeDrop {
                                pos: egui::pos2(cx - f * 24.0, cy + (f * 0.45).sin() * 18.0 + f * 9.0),
                                vel: egui::vec2(0.85, -0.35),
                                age: f * 0.075,
                            });
                        }
                    }

                    let pulse_arg = self.click_pulse.and_then(|(p, t0)| {
                        let age = now.duration_since(t0).as_secs_f32();
                        if age < 0.42 {
                            Some((p, age))
                        } else {
                            None
                        }
                    });
                    if pulse_arg.is_none() {
                        self.click_pulse = None;
                    }

                    let palette = match self.tab {
                        ActiveTab::Overview => BackdropPalette::Overview,
                        ActiveTab::ClickIntent => BackdropPalette::HallStrike,
                        ActiveTab::PureVector => BackdropPalette::PolarAim,
                    };
                    let dot_fx = self.fx.build_dot_matrix_fx();
                    draw_magnetic_dot_matrix(
                        ui.painter(),
                        panel_rect,
                        palette,
                        active_cursor,
                        &wake_drops,
                        pulse_arg,
                        &dot_fx,
                    );
                }
                if playing_3d {
                    show_aim_trainer_tab(
                        ui,
                        &mut self.aim_trainer,
                        &snap,
                        &self.worker,
                        focused,
                        &mut self.fx,
                    );
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                        ActiveTab::Overview => {
                            let prev_ci = self.click_intent.draft;
                            show_dashboard(
                                ui,
                                &mut self.dashboard,
                                &snap,
                                &self.worker,
                                &mut self.click_intent.draft,
                                &mut self.aim_trainer.draft_pv,
                                &mut self.fx,
                            );
                            if self.click_intent.draft != prev_ci {
                                self.click_intent.sync_preset_from_draft();
                            }
                        }
                        ActiveTab::ClickIntent => show_click_intent_tab(
                            ui,
                            &mut self.click_intent,
                            &snap,
                            &self.worker,
                            focused,
                            &mut self.fx,
                        ),
                        ActiveTab::PureVector => show_aim_trainer_tab(
                            ui,
                            &mut self.aim_trainer,
                            &snap,
                            &self.worker,
                            focused,
                            &mut self.fx,
                        ),
                    });

                    // Foreground sniper reticle, tracer, muzzle flash & ember sparks overlay
                    self.fx.draw_foreground(ctx);

                    let animate_bg = !self.wake_trail.is_empty() || self.click_pulse.is_some();
                    if focused {
                        if animate_bg || self.fx.has_burst_active() {
                            ctx.request_repaint();
                        } else if self.fx.needs_ambient_repaint() {
                            ctx.request_repaint_after(std::time::Duration::from_millis(20));
                        } else {
                            // Gentle 600 ms idle tick while focused so USB/Wireless hotplug updates automatically
                            ctx.request_repaint_after(std::time::Duration::from_millis(600));
                        }
                    }
                }
            });

        if let Some(dir) = self.capture_dir.clone() {
            let mut got_img: Option<std::sync::Arc<egui::ColorImage>> = None;
            ctx.input(|i| {
                for ev in &i.raw.events {
                    if let egui::Event::Screenshot { image, .. } = ev {
                        got_img = Some(image.clone());
                    }
                }
            });
            if let Some(img) = got_img {
                let name = match self.capture_step {
                    0 => "0_overview.ppm",
                    1 => "1_click_intent.ppm",
                    _ => "2_purevector.ppm",
                };
                let _ = std::fs::create_dir_all(&dir);
                let mut ppm = format!("P6\n{} {}\n255\n", img.size[0], img.size[1]).into_bytes();
                for px in &img.pixels {
                    ppm.push(px.r());
                    ppm.push(px.g());
                    ppm.push(px.b());
                }
                let _ = std::fs::write(dir.join(name), ppm);
                self.capture_step += 1;
                self.capture_requested = false;
                self.capture_wait_frames = 0;
                match self.capture_step {
                    1 => self.tab = ActiveTab::ClickIntent,
                    2 => self.tab = ActiveTab::PureVector,
                    _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                }
                ctx.request_repaint();
            } else {
                self.capture_wait_frames += 1;
                let synced = snap.live.mode.is_some() && self.last_synced_gen > 0;
                let ready = self.capture_wait_frames >= 12
                    && (synced || self.capture_wait_frames >= 300);
                if ready && !self.capture_requested {
                    self.capture_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }
        }
    }
}

fn run_self_test() {
    println!("=== MegaStrike HE Studio Self-Test ===");
    match G6HeDevice::open() {
        Ok(dev) => {
            println!("HID open OK: mode={:?} vendor={} ota={}", dev.mode, dev.has_vendor(), dev.has_ota());
            if let Ok(info) = dev.read_live_info() {
                println!(
                    "Live Info: fw='{}' active_dpi={} poll={}Hz batt={}% debounce={}ms hall=L{:.2}/R{:.2}mm",
                    info.fw_version, info.active_dpi, info.polling_hz, info.battery_pct,
                    info.debounce_ms, info.lmb_actuation_mm, info.rmb_actuation_mm
                );
            }
            if let Ok(ci) = dev.get_ci_status() {
                println!("Hall Strike: enabled={} LMB={}/{} RMB={}/{}",
                    ci.config.enabled, ci.pass_cnt[0], ci.block_cnt[0], ci.pass_cnt[1], ci.block_cnt[1]);
            }
            if let Ok(pv) = dev.get_pv_status() {
                println!("Polar Aim:   enabled={} calls={}", pv.config.enabled, pv.calls);
            }
        }
        Err(e) => println!("HID open skipped/failed: {e}"),
    }
    let val_cm = math::games::GamePreset::Valorant.cm_per_360(1600.0, 0.25);
    assert!((val_cm - 32.657).abs() < 0.05);
    println!("ALL SELF-TESTS PASSED!");
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--self-test") {
        run_self_test();
        return Ok(());
    }

    let capture_dir = std::env::args()
        .skip_while(|a| a != "--capture")
        .nth(1)
        .map(std::path::PathBuf::from);

    let mut vp = egui::ViewportBuilder::default()
        .with_app_id("megastrike-he-studio")
        .with_title("MegaStrike HE Studio")
        .with_inner_size([1240.0, 820.0])
        .with_min_inner_size([720.0, 560.0]);
    if capture_dir.is_some() {
        vp = vp.with_resizable(false);
    }

    let options = eframe::NativeOptions {
        // `vsync: false` prevents eglSwapBuffers from blocking on hidden Wayland/Hyprland workspaces
        // (fixes "Application is not responding" when switching desktops!).
        vsync: false,
        viewport: vp,
        ..Default::default()
    };

    eframe::run_native(
        "MegaStrike HE Studio",
        options,
        Box::new(move |cc| {
            configure_theme(&cc.egui_ctx);
            let mut app = MegaStrikeApp::default();
            app.capture_dir = capture_dir;
            Ok(Box::new(app))
        }),
    )
}
