//! Slide-in drawers (conflicts, settings and diagnostics, effect library) and toast
//! notices.

use crate::{
    app::{Drawer, Studio, Tone},
    desk::{self, AMBER, CORAL, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix},
    system, widgets,
};
use chroma_core::ipc::{EVENT_RECOVER, EVENT_RESCAN, EVENT_STOP};
use eframe::egui::{
    self, Align2, Color32, Frame, Id, Margin, Order, Rect, RichText, Sense, Ui, pos2, vec2,
};
use std::time::Instant;

const WIDTH: f32 = 400.0;

fn uptime(secs: u64) -> String {
    let (h, m) = (secs / 3600, secs / 60 % 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{secs} s")
    }
}

/// Small stat tile: value over label.
fn tile(ui: &mut Ui, value: &str, label: &str, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 58.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 12, RAISED);
    p.text(
        rect.left_top() + vec2(12.0, 10.0),
        Align2::LEFT_TOP,
        value,
        desk::strong(16.0),
        TEXT,
    );
    p.text(
        rect.left_top() + vec2(12.0, 35.0),
        Align2::LEFT_TOP,
        label,
        desk::regular(11.5),
        FAINT,
    );
}

fn tiles(ui: &mut Ui, items: &[(String, &str)]) {
    let gap = 8.0;
    let w = (ui.available_width() - gap) / 2.0;
    for pair in items.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (v, l) in pair {
                tile(ui, v, l, w);
            }
        });
    }
}

impl Studio {
    pub fn drawers(&mut self, ctx: &egui::Context) {
        let open = self.drawer.is_some();
        let k = ctx.animate_bool_with_time(Id::unique("drawer-open"), open, 0.2);
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && open
            && !ctx.egui_wants_keyboard_input()
        {
            self.drawer = None;
        }
        if k <= 0.0 {
            return;
        }
        let which = self
            .drawer
            .or_else(|| {
                ctx.data(|d| d.get_temp::<u8>(Id::unique("last-drawer")))
                    .map(|v| match v {
                        0 => Drawer::Conflicts,
                        2 => Drawer::Library,
                        _ => Drawer::Settings,
                    })
            })
            .unwrap_or(Drawer::Settings);
        ctx.data_mut(|d| {
            d.insert_temp(
                Id::unique("last-drawer"),
                match which {
                    Drawer::Conflicts => 0u8,
                    Drawer::Settings => 1u8,
                    Drawer::Library => 2u8,
                },
            )
        });
        let screen = ctx.content_rect();
        // Scrim: dims the app and closes the drawer on click.
        egui::Area::new(Id::unique("drawer-scrim"))
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let top = screen.top() + 64.0;
                let r = Rect::from_min_max(pos2(screen.left(), top), screen.max);
                let resp = ui.allocate_rect(r, Sense::click());
                ui.painter()
                    .rect_filled(r, 0, Color32::from_black_alpha((110.0 * k) as u8));
                if resp.clicked() {
                    self.drawer = None;
                }
            });
        let ease = 1.0 - (1.0 - k).powi(3);
        let x = screen.right() - (WIDTH + 14.0) * ease;
        let rect = Rect::from_min_max(
            pos2(x, screen.top() + 70.0),
            pos2(x + WIDTH, screen.bottom() - 14.0),
        );
        egui::Area::new(Id::unique("drawer"))
            .order(Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(desk::SURFACE)
                    .corner_radius(18)
                    .inner_margin(Margin::same(20))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 40,
                        spread: 0,
                        color: Color32::from_black_alpha(160),
                    })
                    .show(ui, |ui| {
                        ui.set_width(WIDTH - 40.0);
                        ui.set_height(rect.height() - 40.0);
                        ui.horizontal(|ui| {
                            widgets::title(
                                ui,
                                match which {
                                    Drawer::Conflicts => "Other lighting apps",
                                    Drawer::Settings => "Settings",
                                    Drawer::Library => "Effect library",
                                },
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if widgets::icon_button(ui, 30.0, false, |p, c, col| {
                                        desk::icon::close(p, c, 20.0, col)
                                    })
                                    .clicked()
                                    {
                                        self.drawer = None;
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 10.0;
                                match which {
                                    Drawer::Conflicts => self.conflicts_body(ui),
                                    Drawer::Settings => self.settings_body(ui),
                                    Drawer::Library => self.library_body(ui),
                                }
                            });
                    });
            });
    }

    fn conflicts_body(&mut self, ui: &mut Ui) {
        widgets::body(
            ui,
            "Vendor apps can fight OpenChroma for the same lights, which shows up as flicker or colours jumping back.",
        );
        let list = self.conflicts.list();
        let closing = self.conflicts.closing();
        if list.is_empty() && self.conflicts.kept_off().is_empty() {
            Frame::new()
                .fill(RAISED)
                .corner_radius(14)
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                        desk::icon::check(ui.painter(), r.center(), 18.0, MINT);
                        ui.label(
                            RichText::new("No other lighting software is running.").color(TEXT),
                        );
                    });
                });
        }
        let mut close_ids: Option<Vec<&'static str>> = None;
        let mut keep_off_ids: Option<Vec<&'static str>> = None;
        let mut restore_ids: Option<Vec<&'static str>> = None;
        for c in &list {
            Frame::new()
                .fill(RAISED)
                .corner_radius(14)
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(c.name).font(desk::strong(14.0)).color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            widgets::caption(
                                ui,
                                match c.running {
                                    1 => "1 process".to_string(),
                                    n => format!("{n} processes"),
                                },
                            );
                        });
                    });
                    detail(ui, "Affects", c.affects);
                    detail(ui, "While closed", c.loses);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!closing, |ui| {
                            if widgets::soft(ui, "Close for this session").clicked() {
                                close_ids = Some(vec![c.id]);
                            }
                            if c.can_keep_off
                                && widgets::ghost(ui, "Turn off permanently")
                                    .on_hover_text(
                                        "Disables its lighting service so it no longer starts with Windows. You can restore it here at any time.",
                                    )
                                    .clicked()
                            {
                                keep_off_ids = Some(vec![c.id]);
                            }
                        });
                        if c.needs_admin {
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                            desk::icon::shield(ui.painter(), r.center(), 15.0, AMBER);
                            resp.on_hover_text("Windows will ask for administrator approval");
                            widgets::caption(ui, "Needs admin approval");
                        }
                    });
                });
        }
        if list.len() > 1 {
            ui.add_enabled_ui(!closing, |ui| {
                if widgets::primary(ui, "Close all for this session").clicked() {
                    close_ids = Some(list.iter().map(|c| c.id).collect());
                }
            });
        }
        let kept_off = self.conflicts.kept_off();
        for k in &kept_off {
            Frame::new()
                .fill(RAISED)
                .corner_radius(14)
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new(k.name).font(desk::strong(14.0)).color(TEXT));
                    widgets::caption(
                        ui,
                        "Its lighting service is turned off, also after a restart.",
                    );
                    ui.add_space(6.0);
                    ui.add_enabled_ui(!closing, |ui| {
                        if widgets::soft(ui, "Restore").clicked() {
                            restore_ids = Some(vec![k.id]);
                        }
                    });
                });
        }
        if let Some(ids) = close_ids {
            self.conflicts.close(ids, ui.ctx().clone());
        }
        if let Some(ids) = keep_off_ids {
            self.conflicts.keep_off(ids, ui.ctx().clone());
        }
        if let Some(ids) = restore_ids {
            self.conflicts.restore(ids, ui.ctx().clone());
        }
        if closing {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(MINT));
                widgets::body(ui, "Closing, this can take a few seconds");
            });
        }
        if let Some(result) = self.conflicts.result() {
            let (color, text) = match &result {
                Ok(s) => (MINT, s.clone()),
                Err(e) => (CORAL, format!("Not everything worked: {e}")),
            };
            Frame::new()
                .fill(mix(desk::SURFACE, color, 0.1))
                .corner_radius(14)
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).color(TEXT));
                    if widgets::ghost(ui, "Dismiss").clicked() {
                        self.conflicts.clear_result();
                    }
                });
        }
        ui.add_space(4.0);
        Frame::new()
            .fill(RAISED)
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(
                    RichText::new("Windows Dynamic Lighting")
                        .font(desk::strong(14.0))
                        .color(TEXT),
                );
                widgets::body(
                    ui,
                    "In Settings, turn off \"Use Dynamic Lighting on my devices\" for the devices OpenChroma controls.",
                );
                ui.add_space(4.0);
                if widgets::soft(ui, "Open settings").clicked() {
                    system::open_dynamic_lighting_settings();
                }
            });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            desk::icon::check(ui.painter(), r.center(), 15.0, MINT);
            widgets::caption(ui, "Nothing is uninstalled.");
        });
        widgets::caption(
            ui,
            "Closed apps and services start again the next time you sign in, unless you turned a service off permanently. Onboard device profiles are not touched.",
        );
    }

    fn settings_body(&mut self, ui: &mut Ui) {
        let mut changing = false;
        if let Some((job, change)) = &self.autostart_job {
            changing = *change;
            match job.try_recv() {
                Ok(Ok(on)) => {
                    self.autostart = Some(on);
                    self.autostart_job = None;
                }
                Ok(Err(e)) => {
                    self.autostart_job = None;
                    self.toast(format!("Couldn't change start-up: {e}"), Tone::Warn);
                    // Show what Windows really has now.
                    self.query_autostart();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.autostart_job = None,
            }
        }
        let busy = self.autostart_job.is_some();
        changing &= busy;
        let mut auto = self.autostart.unwrap_or(false);
        let changed = widgets::row(ui, "Start with Windows", |ui| {
            ui.add_enabled_ui(!busy, |ui| widgets::toggle(ui, &mut auto).changed())
                .inner
        });
        if changed && !busy {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = ui.ctx().clone();
            let _ = std::thread::Builder::new()
                .name("autostart".into())
                .spawn(move || {
                    let _ = tx.send(system::set_autostart(auto).map(|()| auto));
                    ctx.request_repaint();
                });
            self.autostart_job = Some((rx, true));
        }
        widgets::caption(
            ui,
            if changing {
                "Waiting for administrator approval..."
            } else {
                "Starts the small lighting engine with administrator rights when you sign in (needed for memory lighting). Windows asks for approval once. This window stays closed."
            },
        );
        if !self.demo {
            self.install_row(ui);
        }
        self.app_settings(ui);
        ui.add_space(6.0);
        widgets::section(ui, "Engine");
        let status = self.status.clone();
        match &status {
            Some(s) => tiles(
                ui,
                &[
                    (format!("{:.1}%", s.cpu), "CPU"),
                    (format!("{:.1} MB", s.ram_mb), "Memory"),
                    (uptime(s.uptime_secs), "Running for"),
                    (
                        if s.version.is_empty() {
                            "unknown".into()
                        } else {
                            s.version.clone()
                        },
                        "Engine version",
                    ),
                ],
            ),
            None => {
                widgets::body(ui, "The engine isn't running.");
                if !self.demo && widgets::primary(ui, "Start engine").clicked() {
                    self.start_engine();
                }
            }
        }
        if let Some(s) = &status {
            ui.add_space(6.0);
            widgets::section(ui, "Screen capture");
            let cap = &s.capture;
            tiles(
                ui,
                &[
                    (
                        if cap.state.is_empty() {
                            "Off".into()
                        } else {
                            cap.state.clone()
                        },
                        "State",
                    ),
                    (format!("{:.0} fps", cap.fps), "Frame rate"),
                    (cap.resets.to_string(), "Recoveries"),
                    (format!("{:.1} MB", cap.helper_ram_mb), "Helper memory"),
                ],
            );
            if !cap.error.is_empty() {
                warning_line(ui, &cap.error);
            }
            if !s.warnings.is_empty() {
                ui.add_space(6.0);
                widgets::section(ui, "Warnings");
                for w in &s.warnings {
                    warning_line(ui, w);
                }
            }
        }
        ui.add_space(6.0);
        widgets::section(ui, "Troubleshooting");
        ui.horizontal_wrapped(|ui| {
            if widgets::soft(ui, "Rescan devices")
                .on_hover_text("Look for newly connected devices")
                .clicked()
            {
                self.signal(EVENT_RESCAN, "Rescanning devices");
            }
            if widgets::soft(ui, "Recover")
                .on_hover_text("Re-initialise every device, e.g. after sleep")
                .clicked()
            {
                self.signal(EVENT_RECOVER, "Recovering devices");
            }
            let stop = ui.add(
                egui::Button::new(RichText::new("Stop engine").color(CORAL))
                    .fill(alpha(CORAL, 0.12))
                    .corner_radius(10)
                    .min_size(vec2(0.0, 30.0)),
            );
            if stop
                .on_hover_text("Lights return to their own default until the engine starts again")
                .clicked()
            {
                self.signal(EVENT_STOP, "Asked the engine to stop");
            }
        });
        ui.add_space(10.0);
        widgets::caption(
            ui,
            format!(
                "OpenChroma studio {}{}",
                env!("CARGO_PKG_VERSION"),
                if self.demo { "  ·  demo mode" } else { "" }
            ),
        );
        widgets::caption(
            ui,
            format!("Settings folder: {}", chroma_core::home().display()),
        );
    }

    pub fn show_toasts(&mut self, ctx: &egui::Context, now: Instant) {
        self.toasts.retain(|t| now.duration_since(t.born) < t.life);
        if self.toasts.is_empty() {
            return;
        }
        self.animating = true;
        let screen = ctx.content_rect();
        let painter =
            ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("toasts")));
        let mut y = screen.bottom() - 24.0;
        let max_w = 460.0;
        for toast in self.toasts.iter().rev().take(3) {
            let age = now.duration_since(toast.born).as_secs_f32();
            let left = toast.life.as_secs_f32() - age;
            let k = (age / 0.2).min(1.0).min(left / 0.3).clamp(0.0, 1.0);
            let galley = painter.layout(
                toast.text.clone(),
                desk::regular(13.0),
                alpha(TEXT, k),
                max_w - 56.0,
            );
            let size = vec2(galley.size().x + 56.0, galley.size().y + 24.0);
            let rect = Rect::from_min_size(
                pos2(
                    screen.center().x - size.x / 2.0,
                    y - size.y + 10.0 * (1.0 - k),
                ),
                size,
            );
            desk::shadow(&painter, rect, 14.0, 24.0, (140.0 * k) as u8);
            painter.rect_filled(rect, 14, alpha(desk::CONTROL, k));
            let dot = match toast.tone {
                Tone::Info => desk::SKY,
                Tone::Good => MINT,
                Tone::Warn => AMBER,
            };
            widgets::status_dot(
                &painter,
                pos2(rect.left() + 22.0, rect.center().y),
                alpha(dot, k),
            );
            painter.galley(rect.min + vec2(38.0, 12.0), galley, TEXT);
            painter.rect_stroke(
                rect,
                14,
                desk::line(1.0, Color32::from_white_alpha((14.0 * k) as u8)),
                egui::StrokeKind::Inside,
            );
            y = rect.top() - 8.0;
        }
    }
}

fn detail(ui: &mut Ui, label: &str, text: &str) {
    let mut job = egui::text::LayoutJob::default();
    let fmt = |color| egui::TextFormat {
        font_id: desk::regular(12.5),
        color,
        ..Default::default()
    };
    job.append(&format!("{label}: "), 0.0, fmt(FAINT));
    job.append(text, 0.0, fmt(MUTED));
    job.wrap.max_width = ui.available_width();
    ui.label(job);
}

fn warning_line(ui: &mut Ui, text: &str) {
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        desk::icon::warning(ui.painter(), r.center(), 14.0, AMBER);
        ui.label(RichText::new(text).font(desk::regular(12.5)).color(MUTED));
    });
}

impl Studio {
    /// Install (a copy running from its own folder) or uninstall (the installed copy).
    fn install_row(&mut self, ui: &mut Ui) {
        let (here, version) = self
            .install_info
            .get_or_insert_with(|| (system::is_installed_copy(), system::installed_version()))
            .clone();
        ui.add_space(6.0);
        let (label, button) = if here {
            ("Installed app", "Uninstall...")
        } else {
            ("Install OpenChroma", "Install...")
        };
        let clicked = widgets::row(ui, label, |ui| widgets::soft(ui, button).clicked());
        let caption = match (here, &version) {
            (true, v) => format!(
                "Version {} in Program Files, listed in Windows Settings > Apps. Uninstalling keeps your lighting settings unless you choose otherwise.",
                v.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))
            ),
            (false, Some(v)) => format!(
                "Version {v} is installed; this copy runs from its own folder. Install to replace the installed version with this one."
            ),
            (false, None) => "Adds OpenChroma to Start and to Windows Settings > Apps, starts it when you sign in, and keeps your settings.".into(),
        };
        widgets::caption(ui, caption);
        if clicked {
            let result = if here {
                system::start_uninstall()
            } else {
                system::start_install()
            };
            if let Err(e) = result {
                self.toast(e, Tone::Warn);
            }
        }
    }
}
