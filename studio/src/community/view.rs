//! The Community tab of the Library drawer: the list from the configured index, Get,
//! Refresh, and "Submit to the community" (which only opens the browser).

use super::{
    Busy, Submit,
    index::{Item, Saved, save_download},
    submit_link,
};
use crate::{
    app::{Studio, Tone},
    desk::{self, AMBER, FAINT, MINT, MUTED, RAISED, TEXT},
    library::{Tab, share_code},
    widgets,
};
use eframe::egui::{self, Frame, Margin, RichText, Sense, Ui, pos2, vec2};

enum Act {
    Refresh,
    Get(String),
    Submit,
}

fn card(ui: &mut Ui, margin: i8, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(RAISED)
        .corner_radius(14)
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui);
        });
}

/// A calm warning: amber text with a small triangle.
fn warning_line(ui: &mut Ui, text: &str) {
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        desk::icon::warning(ui.painter(), r.center(), 13.0, AMBER);
        ui.label(RichText::new(text).font(desk::regular(12.5)).color(AMBER));
    });
}

impl Studio {
    /// Finished community requests: downloads go into My library. Called every frame
    /// the Library drawer is open, whichever tab is showing.
    pub fn community_poll(&mut self, ctx: &egui::Context) {
        let app = self.cfg.app.clone();
        for result in self.library.community.poll(&app) {
            let Ok(file) = result else {
                continue; // the error is on the Community tab
            };
            match save_download(&self.library.store, file) {
                Ok(Saved::Added(f)) => {
                    self.library.reload();
                    self.toast(format!("Added \"{}\" to My library", f.name), Tone::Good);
                }
                Ok(Saved::Updated(f)) => {
                    self.library.reload();
                    self.toast(format!("Updated \"{}\" in My library", f.name), Tone::Good);
                }
                Ok(Saved::AlreadyHave(f)) => self.toast(
                    format!("\"{}\" is already in your library", f.name),
                    Tone::Info,
                ),
                Err(e) => self.library.community.error = Some(format!("Couldn't save it: {e}")),
            }
        }
        // Demo flag: one Get once the list is there.
        if self.demo
            && self.library.community.busy.is_none()
            && self.library.community.listing.is_some()
            && let Some(id) = self.library.community.auto_get.take()
        {
            let ctx = ctx.clone();
            self.library
                .community
                .get(&app, &id, move || ctx.request_repaint());
        }
    }

    /// Demo-only flags: `--library-tab community` and `--get <id>`.
    pub fn community_demo(&mut self, args: &[String]) {
        let value = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        if value("--library-tab").as_deref() == Some("community") {
            self.library.tab = Tab::Community;
        }
        self.library.community.auto_get = value("--get");
    }

    pub fn community_view(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let wake = move || ctx.request_repaint();
        let app = self.cfg.app.clone();
        self.library.community.open(&app, wake.clone());
        let mut act: Option<Act> = None;
        let c = &self.library.community;
        let busy = c.busy.clone();

        // Header: library name, Refresh, where it comes from and what is sent.
        card(ui, 14, |ui| {
            ui.horizontal(|ui| {
                let title = c
                    .listing
                    .as_ref()
                    .map(|(_, i)| i.name.clone())
                    .unwrap_or_else(|| "Community library".into());
                let w = (ui.available_width() - 110.0).max(60.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                let g = widgets::one_line(ui.painter(), title, desk::strong(15.0), TEXT, w);
                ui.painter()
                    .galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, TEXT);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if busy == Some(Busy::Index) {
                        ui.add(egui::Spinner::new().size(16.0).color(MINT));
                    } else if ui
                        .add_enabled_ui(busy.is_none(), |ui| widgets::soft(ui, "Refresh"))
                        .inner
                        .on_hover_text("Download the list again")
                        .clicked()
                    {
                        act = Some(Act::Refresh);
                    }
                });
            });
            let location = super::index::Location::from_setting(&app.community_index).ok();
            if let Some((_, index)) = &c.listing {
                let mut meta = vec![match index.items.len() {
                    1 => "1 effect".to_string(),
                    n => format!("{n} effects"),
                }];
                if !index.updated.is_empty() {
                    meta.push(format!("updated {}", index.updated));
                }
                widgets::caption(ui, meta.join("  ·  "));
            }
            match &location {
                Some(loc) if loc.is_web() => {
                    widgets::caption(ui, format!("From {}", loc.describe()));
                    widgets::caption(
                        ui,
                        "Opening this tab, Refresh and Get each make a normal web request to that address. The host sees your IP address, like any website; nothing else about you or your PC is sent.",
                    );
                }
                Some(loc) => {
                    let full = loc.describe();
                    let short = std::path::Path::new(&full)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| full.clone());
                    widgets::caption(
                        ui,
                        format!(
                            "From the folder \u{201c}{short}\u{201d} on the test hardware, so nothing goes over the network."
                        ),
                    )
                    .on_hover_text(full);
                }
                None => {}
            }
            if let Some(e) = &c.error {
                ui.add_space(2.0);
                warning_line(ui, e);
            }
        });

        if c.listing.is_none() && busy == Some(Busy::Index) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(MINT));
                widgets::body(ui, "Loading the library list…");
            });
        }

        // The list.
        let items: Vec<Item> = c
            .listing
            .as_ref()
            .map(|(_, i)| i.items.clone())
            .unwrap_or_default();
        let skipped = c.listing.as_ref().map_or(0, |(_, i)| i.skipped);
        let has_submit = c.submit_url().is_some();
        if c.listing.is_some() && items.is_empty() {
            widgets::body(ui, "This library has no effects yet.");
        }
        for item in &items {
            let local = self
                .library
                .items
                .iter()
                .find(|f| f.id == item.id)
                .map(|f| f.revision);
            card(ui, 12, |ui| {
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 130.0).max(60.0);
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    let g = widgets::one_line(
                        ui.painter(),
                        item.name.clone(),
                        desk::strong(14.0),
                        TEXT,
                        w,
                    );
                    if g.size().x >= w - 1.0 {
                        resp.on_hover_text(&item.name);
                    }
                    ui.painter()
                        .galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, TEXT);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if busy == Some(Busy::Get(item.id.clone())) {
                            ui.add(egui::Spinner::new().size(16.0).color(MINT));
                        } else if !item.readable() {
                            widgets::caption(ui, "Needs a newer OpenChroma");
                        } else if local.is_some_and(|rev| rev >= item.revision) {
                            ui.label(
                                RichText::new("In your library")
                                    .font(desk::regular(12.5))
                                    .color(MINT),
                            );
                        } else {
                            let label = if local.is_some() { "Update" } else { "Get" };
                            if ui
                                .add_enabled_ui(busy.is_none(), |ui| widgets::primary(ui, label))
                                .inner
                                .on_hover_text("Download, check and add it to My library")
                                .clicked()
                            {
                                act = Some(Act::Get(item.id.clone()));
                            }
                        }
                    });
                });
                let mut meta = Vec::new();
                if !item.author.is_empty() {
                    meta.push(format!("by {}", item.author));
                }
                if !item.tags.is_empty() {
                    meta.push(item.tags.join(", "));
                }
                if !meta.is_empty() {
                    widgets::caption(ui, meta.join("  ·  "));
                }
                if !item.description.is_empty() {
                    ui.label(
                        RichText::new(&item.description)
                            .font(desk::regular(12.5))
                            .color(MUTED),
                    );
                }
                if !item.needs.is_empty() {
                    let needs: Vec<&str> = item.needs.iter().map(|n| n.label()).collect();
                    ui.label(
                        RichText::new(needs.join("  ·  "))
                            .font(desk::regular(12.0))
                            .color(desk::SKY),
                    );
                }
            });
        }
        if skipped > 0 {
            widgets::caption(
                ui,
                match skipped {
                    1 => "1 entry in the list was not valid and is not shown".to_string(),
                    n => format!("{n} entries in the list were not valid and are not shown"),
                },
            );
        }

        // Submit: opens the library's page in the browser, nothing else.
        if has_submit {
            ui.add_space(4.0);
            let names: Vec<String> = self.library.items.iter().map(|f| f.name.clone()).collect();
            let pick = &mut self.library.community.pick;
            card(ui, 12, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(
                    RichText::new("Share one of yours")
                        .font(desk::strong(13.5))
                        .color(TEXT),
                );
                if names.is_empty() {
                    widgets::caption(
                        ui,
                        "Save an effect to My library first, then share it here.",
                    );
                    return;
                }
                *pick = (*pick).min(names.len() - 1);
                widgets::select(ui, "community-submit-pick", &names, pick);
                if widgets::primary(ui, "Submit to the community")
                    .on_hover_text("Opens the library's submission page in your browser")
                    .clicked()
                {
                    act = Some(Act::Submit);
                }
                widgets::caption(
                    ui,
                    "Opens the library's submission page in your browser with the share code filled in. You post it there; OpenChroma itself sends nothing.",
                );
            });
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new("Effects from the community are checked before they are saved; nothing runs from the network.")
                .font(desk::regular(12.0))
                .color(FAINT),
        );

        match act {
            Some(Act::Refresh) => {
                self.library.community.refresh(&app, wake);
            }
            Some(Act::Get(id)) => {
                self.library.community.get(&app, &id, wake);
            }
            Some(Act::Submit) => self.community_submit(ui.ctx()),
            None => {}
        }
    }

    fn community_submit(&mut self, ctx: &egui::Context) {
        let Some(page) = self.library.community.submit_url().map(str::to_string) else {
            return;
        };
        let Some(file) = self.library.items.get(self.library.community.pick).cloned() else {
            return;
        };
        let code = match share_code(&file) {
            Ok(c) => c,
            Err(e) => {
                self.toast(format!("Couldn't make a share code: {e}"), Tone::Warn);
                return;
            }
        };
        match submit_link(&page, &file, &code) {
            Ok(Submit::Open(url)) => {
                crate::system::open_web_page(&url);
                self.toast("Opened the submission page in your browser", Tone::Info);
            }
            Ok(Submit::Paste { url, code }) => {
                ctx.copy_text(code);
                crate::system::open_web_page(&url);
                self.toast(
                    "The share code is on your clipboard. Paste it into the page that opened.",
                    Tone::Info,
                );
            }
            Err(e) => self.toast(e, Tone::Warn),
        }
    }
}
