//! Overview & Firmware Tab — calm, visual-first Apple-inspired layout.

use crate::config::AppConfig;
use crate::hid::patcher::STOCK_V1011_SHA256;
use crate::hid::{
    ClickIntentConfig, DeviceMode, HidCmd, HidSnapshot, HidWorker, PatchOptions, PureVectorConfig,
    build_patched_firmware, sha256_hex,
};
use crate::math::click_intent::auto_speed_window_ms;
use crate::ui::fx::{StudioFx, draw_burning_text, draw_electric_text};
use crate::ui::theme::{
    ACCENT_AMBER, ACCENT_AMBER_TEXT, ACCENT_BLUE_TEXT, ACCENT_GREEN, ACCENT_GREEN_TEXT,
    ACCENT_RED, BORDER_HAIRLINE, TEXT_PRIMARY, TEXT_SECONDARY, TEXT_TERTIARY, alpen_font, card,
    draw_mouse_hero, primary_button, secondary_button, status_pill, toggle_switch,
    toggle_switch_colored,
};
use egui::Vec2;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

enum DialogResult {
    LoadedStock(Option<PathBuf>),
    BackupSavePath(Option<PathBuf>),
    ExportSavePath(Option<PathBuf>, Vec<u8>),
}

pub struct DashboardState {
    pub stock_bin: Option<Vec<u8>>,
    pub stock_path: Option<PathBuf>,
    pub stock_sha256: Option<String>,
    pub version_patch: u16,
    pub local_notice: Option<String>,
    dialog_rx: Option<Receiver<DialogResult>>,
}

impl Default for DashboardState {
    fn default() -> Self {
        let mut st = Self {
            stock_bin: None,
            stock_path: None,
            stock_sha256: None,
            version_patch: 18,
            local_notice: None,
            dialog_rx: None,
        };
        let cfg = AppConfig::load();
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(saved) = cfg.stock_bin_path {
            candidates.push(PathBuf::from(saved));
        }
        candidates.push(PathBuf::from("keychron-g6-he-8k-v1.0.11+0.bin"));
        candidates.push(PathBuf::from("../keychron-g6-he-8k-v1.0.11+0.bin"));
        for candidate in candidates {
            if let Ok(bytes) = std::fs::read(&candidate) {
                st.stock_sha256 = Some(sha256_hex(&bytes));
                st.stock_path = Some(candidate);
                st.stock_bin = Some(bytes);
                break;
            }
        }
        st
    }
}

pub fn show_dashboard(
    ui: &mut egui::Ui,
    st: &mut DashboardState,
    snap: &HidSnapshot,
    worker: &HidWorker,
    ci_draft: &mut ClickIntentConfig,
    pv_draft: &mut PureVectorConfig,
    fx: &mut StudioFx,
) {
    // Poll non-blocking background file dialog result (keeps Wayland/Hyprland ping loop responsive!)
    if let Some(rx) = &st.dialog_rx {
        if let Ok(res) = rx.try_recv() {
            st.dialog_rx = None;
            match res {
                DialogResult::LoadedStock(Some(path)) => match std::fs::read(&path) {
                    Ok(bytes) => {
                        let mut cfg = AppConfig::load();
                        cfg.stock_bin_path = Some(path.display().to_string());
                        cfg.save();
                        st.stock_sha256 = Some(sha256_hex(&bytes));
                        st.stock_path = Some(path);
                        st.stock_bin = Some(bytes);
                        st.local_notice = Some("Stock firmware loaded.".into());
                    }
                    Err(e) => st.local_notice = Some(format!("Read error: {e}")),
                },
                DialogResult::BackupSavePath(Some(save_path)) => {
                    let mut cfg = AppConfig::load();
                    cfg.stock_bin_path = Some(save_path.display().to_string());
                    cfg.save();
                    worker.send(HidCmd::DumpStockSlot(save_path));
                }
                DialogResult::ExportSavePath(Some(path), patched) => {
                    st.local_notice = match std::fs::write(&path, &patched) {
                        Ok(_) => Some(format!("Exported to {}", path.display())),
                        Err(e) => Some(format!("Export failed: {e}")),
                    };
                }
                _ => {}
            }
        }
    }

    let live = &snap.live;
    let mode = live.mode.unwrap_or(DeviceMode::Disconnected);
    let connected = matches!(mode, DeviceMode::AppWired | DeviceMode::AppWireless);

    // Clean Header
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("Overview").size(24.0).strong().color(TEXT_PRIMARY));
            let sub = if connected {
                format!(
                    "Keychron G6 HE 8K  ·  v{}  ·  {} Hz  ·  {}%{}",
                    live.fw_version,
                    live.polling_hz,
                    live.battery_pct,
                    if live.charging { " Charging" } else { "" }
                )
            } else {
                mode.label().to_string()
            };
            ui.label(egui::RichText::new(sub).size(12.5).color(TEXT_SECONDARY));
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if secondary_button(ui, "Refresh", !snap.busy).clicked() {
                worker.send(HidCmd::Refresh);
            }
            if live.debounce_ms > 0 && connected {
                status_pill(
                    ui,
                    &format!("Debounce {} ms", live.debounce_ms),
                    ACCENT_AMBER,
                    ACCENT_AMBER_TEXT,
                );
            }
        });
    });

    ui.add_space(18.0);

    // Hero Section: Mouse Silhouette + Live Quick Toggles
    card(ui, |ui| {
        ui.columns(2, |cols| {
            // Left: Minimalist Vector Mouse Silhouette
            cols[0].vertical_centered(|ui| {
                let ci_on = ci_draft.enabled != 0;
                let snipe_on_hero = ci_draft.is_supersnipe();
                let pv_on = pv_draft.enabled != 0;
                if pv_on || (ci_on && snipe_on_hero) {
                    fx.mark_ambient_active();
                }
                let pv_gains = snap
                    .pv_status
                    .as_ref()
                    .map(|p| p.config.gain_q15)
                    .unwrap_or(pv_draft.gain_q15);
                let eff_lmb = ci_draft.effective_actuation_mm(live.lmb_actuation_mm);
                let eff_rmb = ci_draft.effective_actuation_mm(live.rmb_actuation_mm);
                draw_mouse_hero(
                    ui,
                    Vec2::new(340.0, 210.0),
                    eff_lmb,
                    eff_rmb,
                    ci_on,
                    snipe_on_hero,
                    pv_on,
                    &pv_gains,
                    live.active_dpi,
                    fx.time_s(),
                    fx.hall_flash_age(),
                    fx.polar_bloom_age(),
                );
            });

            // Right: Two Clean Instant Feature Rows
            cols[1].vertical(|ui| {
                ui.add_space(10.0);
                let time_s = fx.time_s();

                // Row 1: Hall Strike Quick Toggle (title + toggle on top, full-width description below)
                ui.horizontal(|ui| {
                    draw_electric_text(
                        ui,
                        "HALL STRIKE",
                        alpen_font(17.5),
                        fx.hall_flash_age(),
                        TEXT_PRIMARY,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut on = ci_draft.enabled != 0;
                        let resp = toggle_switch(ui, &mut on);
                        if resp.changed() {
                            ci_draft.enabled = if on { 1 } else { 0 };
                            worker.send(HidCmd::SetClickIntent(*ci_draft));
                            if on {
                                fx.trigger_hall_strike(Some(resp.rect.center()));
                            }
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("Zero-delay magnetic trigger for 0.10 mm actuation without accidental clicks.")
                        .size(11.5)
                        .color(TEXT_SECONDARY),
                );
                let ci_sub = match &snap.ci_status {
                    Some(c) => format!(
                        "LMB {} blocked  ·  RMB {} blocked",
                        c.block_cnt[0], c.block_cnt[1]
                    ),
                    None => "Custom firmware required".into(),
                };
                ui.label(egui::RichText::new(ci_sub).size(11.0).color(TEXT_TERTIARY));

                // Subpoint under Hall Strike: SUPERSNIPE (greyed out when Hall Strike is off)
                ui.add_space(13.0);
                let ci_enabled = ci_draft.enabled != 0;
                let mut snipe_on = ci_draft.is_supersnipe();
                let snipe_burning = ci_enabled && snipe_on;
                if snipe_burning {
                    fx.mark_ambient_active();
                }
                let snipe_supported = snap
                    .ci_status
                    .as_ref()
                    .map(|c| c.layout_ver >= 18)
                    .unwrap_or(true);
                let disabled_text = egui::Color32::from_rgb(76, 82, 96);
                let ember_pulse = 0.82 + 0.18 * (time_s * 10.2).sin();
                let accent_bar_col = if snipe_burning {
                    egui::Color32::from_rgb(255, (118.0 + 48.0 * ember_pulse) as u8, 22)
                } else if ci_enabled {
                    BORDER_HAIRLINE
                } else {
                    egui::Color32::from_rgb(26, 29, 37)
                };

                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(2.5, 42.0), egui::Sense::hover());
                    if snipe_burning {
                        ui.painter().rect_filled(
                            bar_rect.expand2(Vec2::new(2.0, 2.0)),
                            3.0,
                            egui::Color32::from_rgba_unmultiplied(255, 84, 12, (70.0 * ember_pulse) as u8),
                        );
                    }
                    ui.painter().rect_filled(bar_rect, 2.0, accent_bar_col);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        let mut label_center = ui.cursor().min;
                        let mut replay_snipe = false;
                        let mut toggle_center = None;
                        ui.horizontal(|ui| {
                            if snipe_burning {
                                let lbl_resp = draw_burning_text(
                                    ui,
                                    fx,
                                    "SUPERSNIPE",
                                    alpen_font(13.5),
                                );
                                label_center = lbl_resp.rect.center();
                                if lbl_resp.clicked() {
                                    replay_snipe = true;
                                }
                            } else {
                                let lbl_resp = ui.label(
                                    egui::RichText::new("SUPERSNIPE")
                                        .font(alpen_font(13.5))
                                        .color(if !ci_enabled { disabled_text } else { TEXT_PRIMARY }),
                                );
                                label_center = lbl_resp.rect.center();
                            }
                            if ci_enabled && !snipe_supported {
                                status_pill(ui, "FW v1.0.18+", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let resp = toggle_switch_colored(
                                    ui,
                                    &mut snipe_on,
                                    ci_enabled,
                                    egui::Color32::from_rgb(255, 110, 24),
                                );
                                toggle_center = Some(resp.rect.center());
                                if ci_enabled && resp.changed() {
                                    if snipe_on {
                                        if ci_draft.vel_thresh_mv_s
                                            == ClickIntentConfig::preset_recommended().vel_thresh_mv_s
                                        {
                                            ci_draft.vel_thresh_mv_s =
                                                ClickIntentConfig::SUPERSNIPE_VEL_THRESH_MV_S;
                                        }
                                        ci_draft.act_override_01 = ClickIntentConfig::SUPERSNIPE_ACT_01;
                                        let win_ms = auto_speed_window_ms(
                                            ci_draft.act_override_01 as f32 / 100.0,
                                            ci_draft.vel_thresh_mv_s,
                                        );
                                        ci_draft.window_us = (win_ms * 1000.0).round() as u16;
                                        fx.trigger_supersnipe(resp.rect.center(), Some(label_center));
                                    } else {
                                        if ci_draft.vel_thresh_mv_s
                                            == ClickIntentConfig::SUPERSNIPE_VEL_THRESH_MV_S
                                        {
                                            ci_draft.vel_thresh_mv_s =
                                                ClickIntentConfig::preset_recommended().vel_thresh_mv_s;
                                        }
                                        ci_draft.act_override_01 = 0;
                                        let win_ms = auto_speed_window_ms(0.10, ci_draft.vel_thresh_mv_s);
                                        ci_draft.window_us = (win_ms * 1000.0).round() as u16;
                                    }
                                    worker.send(HidCmd::SetClickIntent(*ci_draft));
                                }
                            });
                        });
                        if replay_snipe {
                            if let Some(tc) = toggle_center {
                                fx.trigger_supersnipe(tc, Some(label_center));
                            }
                        }
                        let snipe_desc = if !ci_enabled {
                            "Ultra-sensitive 0.02 mm trigger (enable Hall Strike first).".to_string()
                        } else if snipe_on {
                            format!(
                                "Active at {:.2} mm ({:.0}% of Setting 1)  ·  {:.1} ms speed window.",
                                ci_draft.act_override_01 as f32 / 100.0,
                                (ci_draft.act_override_01 as f32 / 10.0) * 100.0,
                                ci_draft.window_us as f32 / 1000.0,
                            )
                        } else {
                            "Ultra-sensitive 0.02 mm trigger (20% of Setting 1) — Keychron Launcher untouched.".to_string()
                        };
                        ui.label(
                            egui::RichText::new(snipe_desc)
                                .size(11.0)
                                .color(if ci_enabled { TEXT_SECONDARY } else { disabled_text }),
                        );
                    });
                });

                ui.add_space(12.0);
                let (sep_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter().hline(
                    sep_rect.x_range(),
                    sep_rect.center().y,
                    egui::Stroke::new(1.0_f32, BORDER_HAIRLINE),
                );
                ui.add_space(12.0);

                // Row 2: Polar Aim Quick Toggle
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("POLAR AIM")
                            .font(alpen_font(17.5))
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut on = pv_draft.enabled != 0;
                        let resp = toggle_switch(ui, &mut on);
                        if resp.changed() {
                            pv_draft.enabled = if on { 1 } else { 0 };
                            worker.send(HidCmd::SetPureVector(*pv_draft));
                            if on {
                                fx.trigger_polar_aim(Some(resp.rect.center()));
                            }
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("Personalized 16-direction hardware sensitivity curve.")
                        .size(11.5)
                        .color(TEXT_SECONDARY),
                );
                let pv_sub = match &snap.pv_status {
                    Some(p) => {
                        let min_g = p.config.gain_q15.iter().copied().min().unwrap_or(32768) as f32 / 32768.0;
                        let max_g = p.config.gain_q15.iter().copied().max().unwrap_or(32768) as f32 / 32768.0;
                        format!("Active range  ·  {min_g:.2}× to {max_g:.2}×")
                    }
                    None => "Custom firmware required".into(),
                };
                ui.label(egui::RichText::new(pv_sub).size(11.0).color(TEXT_TERTIARY));
            });
        });
    });

    ui.add_space(16.0);

    // Firmware Card
    // Auto-select next safe MCUboot version (1.0.18+0 or current_patch + 1) — no confusing manual version spinner!
    let next_patch: u16 = snap
        .live
        .fw_version
        .split('+')
        .next()
        .and_then(|v| {
            let mut it = v.split('.');
            if it.next() == Some("1") && it.next() == Some("0") {
                it.next()?.parse::<u16>().ok()
            } else {
                None
            }
        })
        .map(|cur| if cur >= 18 && cur < 99 { cur + 1 } else { 18 })
        .unwrap_or(18);
    st.version_patch = next_patch;

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Firmware").size(15.5).strong().color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(sha) = &st.stock_sha256 {
                    if sha == STOCK_V1011_SHA256 {
                        status_pill(ui, "Stock v1.0.11+0 Verified", ACCENT_GREEN, ACCENT_GREEN_TEXT);
                    } else {
                        status_pill(ui, "Custom Base Loaded", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                    }
                } else {
                    status_pill(ui, "Stock .bin Needed", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Install custom firmware over USB. Keychron Launcher continues to work normally.")
                .size(12.0)
                .color(TEXT_SECONDARY),
        );

        ui.add_space(12.0);

        let dialog_open = st.dialog_rx.is_some();
        ui.horizontal_wrapped(|ui| {
            if secondary_button(ui, "Load Stock .bin…", !snap.busy && !dialog_open)
                .on_hover_text("Select your Keychron G6 HE 8K stock v1.0.11+0 .bin.")
                .clicked()
            {
                let (tx, rx) = mpsc::channel();
                let ctx = ui.ctx().clone();
                st.dialog_rx = Some(rx);
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Firmware Binary", &["bin"])
                        .pick_file();
                    let _ = tx.send(DialogResult::LoadedStock(picked));
                    ctx.request_repaint();
                });
            }

            let can_dump =
                !snap.busy && !dialog_open && mode == DeviceMode::AppWired && snap.ci_status.is_some();
            if secondary_button(ui, "Backup Stock From Mouse…", can_dump)
                .on_hover_text("Back up the factory v1.0.11+0 firmware from your mouse.")
                .clicked()
            {
                let (tx, rx) = mpsc::channel();
                let ctx = ui.ctx().clone();
                st.dialog_rx = Some(rx);
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new()
                        .set_file_name("keychron-g6-he-8k-v1.0.11+0-backup.bin")
                        .add_filter("Firmware Binary", &["bin"])
                        .save_file();
                    let _ = tx.send(DialogResult::BackupSavePath(picked));
                    ctx.request_repaint();
                });
            }
        });

        ui.add_space(12.0);

        let can_flash = !snap.busy
            && st.stock_bin.is_some()
            && matches!(mode, DeviceMode::AppWired | DeviceMode::RecoveryBootloader);

        if mode == DeviceMode::AppWireless {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(245, 158, 11, 20))
                .stroke(egui::Stroke::new(1.0_f32, ACCENT_AMBER))
                .corner_radius(9.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        status_pill(ui, "USB Cable Required for Flashing", ACCENT_AMBER, ACCENT_AMBER_TEXT);
                        ui.label(
                            egui::RichText::new("Plug in via USB cable to install or restore firmware.")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        );
                    });
                });
            ui.add_space(10.0);
        }

        let flash_disabled_hint = if mode == DeviceMode::AppWireless {
            "Plug the mouse in directly via USB cable. Firmware flashing cannot run over the 2.4 GHz wireless dongle."
        } else if st.stock_bin.is_none() {
            "Load your stock v1.0.11+0 .bin first."
        } else {
            "Connect your Keychron G6 HE 8K via USB cable to flash."
        };

        ui.horizontal_wrapped(|ui| {
            let flash_lbl = format!("Install Custom Firmware (v1.0.{next_patch}+0)");
            let flash_resp = primary_button(ui, &flash_lbl, can_flash)
                .on_disabled_hover_text(flash_disabled_hint);
            if flash_resp.clicked() {
                if let Some(stock) = st.stock_bin.clone() {
                    worker.send(HidCmd::BuildAndFlash {
                        stock,
                        opts: PatchOptions {
                            version_patch: next_patch,
                            fast_scan_256us: true,
                            ci_cfg: *ci_draft,
                            pv_cfg: *pv_draft,
                        },
                    });
                }
            }

            let restore_resp = secondary_button(ui, "Restore Stock v1.0.11", can_flash)
                .on_disabled_hover_text(flash_disabled_hint);
            if restore_resp.clicked() {
                if let Some(stock) = st.stock_bin.clone() {
                    worker.send(HidCmd::RestoreStock(stock));
                }
            }

            if secondary_button(
                ui,
                "Export .bin…",
                !snap.busy && !dialog_open && st.stock_bin.is_some(),
            )
            .clicked()
            {
                if let Some(stock) = &st.stock_bin {
                    let opts = PatchOptions {
                        version_patch: st.version_patch,
                        fast_scan_256us: true,
                        ci_cfg: *ci_draft,
                        pv_cfg: *pv_draft,
                    };
                    match build_patched_firmware(stock, &opts) {
                        Ok(patched) => {
                            let (tx, rx) = mpsc::channel();
                            let ctx = ui.ctx().clone();
                            let default_name = format!("custom-g6he-v1.0.{}.bin", st.version_patch);
                            st.dialog_rx = Some(rx);
                            std::thread::spawn(move || {
                                let picked = rfd::FileDialog::new()
                                    .set_file_name(&default_name)
                                    .save_file();
                                let _ = tx.send(DialogResult::ExportSavePath(picked, patched));
                                ctx.request_repaint();
                            });
                        }
                        Err(e) => st.local_notice = Some(e),
                    }
                }
            }
        });

        if snap.busy {
            ui.add_space(12.0);
            ui.add(egui::ProgressBar::new(snap.progress).text(&snap.progress_msg).animate(true));
        }

        if let Some(msg) = &st.local_notice {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(msg).size(12.0).color(ACCENT_BLUE_TEXT));
        }
        if let Some((msg, is_err)) = &snap.toast {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(msg)
                    .size(12.0)
                    .color(if *is_err { ACCENT_RED } else { ACCENT_GREEN_TEXT }),
            );
        }
        if let Some(path) = &st.stock_path {
            let display_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("stock.bin");
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("Base image · {display_name}"))
                    .size(11.0)
                    .color(TEXT_TERTIARY),
            );
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("Unofficial community tool, not affiliated with Keychron. Installing custom firmware may void your warranty; use at your own risk.")
                .size(10.8)
                .color(TEXT_TERTIARY),
        );
    });
}
