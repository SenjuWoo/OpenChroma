//! The Library drawer: My library (cards with live previews, apply, rename, delete,
//! export, share code, import) and the Community tab (see `crate::community`).

use super::{EffectFile, MAX_NAME, Tab, apply, from_text, parse, share_code};
use crate::{
    app::{Drawer, Studio, Tone},
    desk::{self, CONTROL, CORAL, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix},
    widgets,
};
use chroma_core::Scene;
use eframe::egui::{
    self, Align2, Color32, Frame, Id, Margin, Order, Rect, RichText, Sense, Ui, pos2, vec2,
};
use std::path::PathBuf;

enum Act {
    Apply(usize),
    Copy(usize),
    Export(usize),
    StartRename(usize),
    Rename,
    CancelRename,
    AskDelete(usize),
    Delete,
    CancelDelete,
    Import,
}

/// Top-bar glyph: two stacked cards.
pub fn icon(p: &egui::Painter, c: egui::Pos2, s: f32, color: Color32) {
    let w = s * 0.62;
    let h = s * 0.48;
    let back = Rect::from_center_size(c + vec2(-s * 0.08, -s * 0.12), vec2(w, h));
    let front = Rect::from_center_size(c + vec2(s * 0.1, s * 0.1), vec2(w, h));
    let stroke = desk::line(1.5, color);
    p.rect_stroke(back, 3, stroke, egui::StrokeKind::Middle);
    p.rect_filled(front.expand(1.5), 4, desk::BG);
    p.rect_stroke(front, 3, stroke, egui::StrokeKind::Middle);
    p.line_segment(
        [
            pos2(front.left() + 3.0, front.center().y),
            pos2(front.right() - 3.0, front.center().y),
        ],
        desk::line(1.2, color),
    );
}

/// Where exported files go: the user's Downloads folder.
fn downloads_dir() -> PathBuf {
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
    };
    let mut raw: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: a valid GUID pointer and out pointer; the returned string is freed with
    // CoTaskMemFree as documented, also on failure.
    let found = unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut raw);
        let path = if hr >= 0 && !raw.is_null() {
            let mut len = 0usize;
            while *raw.add(len) != 0 {
                len += 1;
            }
            let wide = std::slice::from_raw_parts(raw, len);
            Some(PathBuf::from(String::from_utf16_lossy(wide)))
        } else {
            None
        };
        CoTaskMemFree(raw as *const _);
        path
    };
    found
        .filter(|p| p.is_dir())
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|u| PathBuf::from(u).join("Downloads"))
                .filter(|p| p.is_dir())
        })
        .unwrap_or_else(chroma_core::home)
}

/// Writes `file` into `dir` as `<id>.ocfx.json`, or `<id>-2.ocfx.json` and so on if that
/// name is taken. The id is the only part of the name that comes from the file.
pub fn export_to(dir: &std::path::Path, file: &EffectFile) -> Result<PathBuf, String> {
    let json = super::to_json(file);
    for n in 1..100 {
        let name = if n == 1 {
            format!("{}{}", file.id, super::store::EXT)
        } else {
            format!("{}-{n}{}", file.id, super::store::EXT)
        };
        let path = dir.join(name);
        if !path.exists() {
            std::fs::write(&path, json.as_bytes()).map_err(|e| e.to_string())?;
            return Ok(path);
        }
    }
    Err("Too many exported copies with this name".into())
}

impl Studio {
    pub fn library_body(&mut self, ui: &mut Ui) {
        if !self.library.loaded {
            self.library.reload();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (tab, label) in [(Tab::Mine, "My library"), (Tab::Community, "Community")] {
                if tab_button(ui, label, self.library.tab == tab) {
                    self.library.tab = tab;
                }
            }
        });
        ui.add_space(2.0);
        self.community_poll(ui.ctx());
        match self.library.tab {
            Tab::Mine => self.my_library(ui),
            Tab::Community => self.community_tab(ui),
        }
    }

    /// The Community tab (ADR-022: off by default; while off nothing connects).
    pub fn community_tab(&mut self, ui: &mut Ui) {
        if self.cfg.app.community_enabled {
            self.community_view(ui);
            return;
        }
        Frame::new()
            .fill(RAISED)
            .corner_radius(14)
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(
                    RichText::new("Community library is off. Turn it on in Settings.")
                        .font(desk::strong(13.5))
                        .color(TEXT),
                );
                widgets::caption(
                    ui,
                    "Until you turn it on, OpenChroma makes no network connection at all.",
                );
            });
    }

    fn my_library(&mut self, ui: &mut Ui) {
        let mut act: Option<Act> = None;
        // Import.
        Frame::new()
            .fill(RAISED)
            .corner_radius(14)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(
                    RichText::new("Add an effect")
                        .font(desk::strong(13.5))
                        .color(TEXT),
                );
                let edit = egui::TextEdit::multiline(&mut self.library.paste)
                    .hint_text("Paste code or file")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .char_limit(super::MAX_FILE_BYTES)
                    .font(desk::regular(12.5));
                if ui.add(edit).changed() {
                    self.library.paste_error = None;
                }
                ui.horizontal(|ui| {
                    let ready = !self.library.paste.trim().is_empty();
                    if ui
                        .add_enabled_ui(ready, |ui| widgets::primary(ui, "Add to library"))
                        .inner
                        .clicked()
                    {
                        act = Some(Act::Import);
                    }
                    if ready && widgets::ghost(ui, "Clear").clicked() {
                        self.library.paste.clear();
                        self.library.paste_error = None;
                    }
                });
                if let Some(e) = &self.library.paste_error {
                    ui.label(RichText::new(e).font(desk::regular(12.5)).color(CORAL));
                }
                widgets::caption(
                    ui,
                    "Share codes start with OC1-. You can also drop a .ocfx.json file onto this window.",
                );
            });
        widgets::row(ui, "Use the effect's own colours", |ui| {
            widgets::toggle(ui, &mut self.library.use_colours)
        });
        widgets::caption(
            ui,
            "Off: applied effects keep your current colours and speed.",
        );
        ui.add_space(2.0);
        if self.library.items.is_empty() {
            widgets::body(
                ui,
                "Your library is empty. Save an effect from the layer editor, or paste a share code above.",
            );
        }
        let t = crate::app::effect_time();
        let count = self.library.items.len();
        for i in 0..count {
            self.library_card(ui, i, t, &mut act);
        }
        ui.add_space(4.0);
        widgets::caption(
            ui,
            format!(
                "{count} of {} effects{}",
                super::store::MAX_ITEMS,
                match self.library.skipped {
                    0 => String::new(),
                    1 => "  ·  1 damaged file skipped".into(),
                    n => format!("  ·  {n} damaged files skipped"),
                }
            ),
        );
        widgets::caption(
            ui,
            format!("Stored in {}", self.library.store.dir().display()),
        );
        if let Some(a) = act {
            self.library_act(a, ui.ctx());
        }
    }

    fn library_card(&mut self, ui: &mut Ui, i: usize, t: f32, act: &mut Option<Act>) {
        let item = self.library.items[i].clone();
        Frame::new()
            .fill(RAISED)
            .corner_radius(14)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
                let live = resp.hovered();
                if live && self.cfg.enabled {
                    self.animating = true;
                }
                let s = &self.cfg.scene;
                let (color, accent, speed) = if self.library.use_colours {
                    (
                        item.defaults.color,
                        item.defaults.accent,
                        item.defaults.speed,
                    )
                } else {
                    (s.color, s.accent, s.speed)
                };
                let scene = Scene {
                    effect: chroma_core::Effect::Custom,
                    color,
                    accent,
                    speed,
                    brightness: 1.0,
                    custom: Some(item.effect.clone()),
                    ..Scene::default()
                };
                self.preview_scene(
                    ui.painter(),
                    rect,
                    &scene,
                    if live { t } else { 1.3 },
                    RAISED,
                );
                ui.add_space(2.0);
                let renaming = self
                    .library
                    .rename
                    .as_ref()
                    .is_some_and(|(id, _)| *id == item.id);
                if renaming {
                    if let Some((_, buf)) = self.library.rename.as_mut() {
                        let out = ui.add(
                            egui::TextEdit::singleline(buf)
                                .char_limit(MAX_NAME)
                                .desired_width(f32::INFINITY),
                        );
                        out.request_focus();
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.horizontal(|ui| {
                            if widgets::primary(ui, "Rename").clicked() || enter {
                                *act = Some(Act::Rename);
                            }
                            if widgets::ghost(ui, "Cancel").clicked() {
                                *act = Some(Act::CancelRename);
                            }
                        });
                    }
                } else {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 140.0).max(60.0);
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
                        ui.painter().galley(
                            pos2(r.left(), r.center().y - g.size().y / 2.0),
                            g,
                            TEXT,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if widgets::ghost(ui, "Delete").clicked() {
                                *act = Some(Act::AskDelete(i));
                            }
                            if widgets::ghost(ui, "Rename").clicked() {
                                *act = Some(Act::StartRename(i));
                            }
                        });
                    });
                }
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
                ui.add_space(2.0);
                let confirming = self.library.confirm_delete.as_deref() == Some(&item.id);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if confirming {
                        let del = ui.add(
                            egui::Button::new(
                                RichText::new(format!("Delete \"{}\"", item.name)).color(CORAL),
                            )
                            .fill(alpha(CORAL, 0.12))
                            .corner_radius(10)
                            .min_size(vec2(0.0, 30.0)),
                        );
                        if del.clicked() {
                            *act = Some(Act::Delete);
                        }
                        if widgets::ghost(ui, "Keep it").clicked() {
                            *act = Some(Act::CancelDelete);
                        }
                        return;
                    }
                    if widgets::primary(ui, "Apply")
                        .on_hover_text("Use this effect on your devices")
                        .clicked()
                    {
                        *act = Some(Act::Apply(i));
                    }
                    if widgets::soft(ui, "Copy code")
                        .on_hover_text("Copy a share code to the clipboard")
                        .clicked()
                    {
                        *act = Some(Act::Copy(i));
                    }
                    if widgets::ghost(ui, "Export")
                        .on_hover_text("Save as a .ocfx.json file in your Downloads folder")
                        .clicked()
                    {
                        *act = Some(Act::Export(i));
                    }
                });
            });
    }

    fn library_act(&mut self, act: Act, ctx: &egui::Context) {
        let item = |s: &Self, i: usize| s.library.items.get(i).cloned();
        match act {
            Act::Apply(i) => {
                if let Some(f) = item(self, i) {
                    apply(&mut self.cfg.scene, &f, self.library.use_colours);
                    self.changed();
                    self.toast(format!("Applied \"{}\"", f.name), Tone::Good);
                }
            }
            Act::Copy(i) => {
                if let Some(f) = item(self, i) {
                    match share_code(&f) {
                        Ok(code) => {
                            ctx.copy_text(code);
                            self.toast("Share code copied to the clipboard", Tone::Good);
                        }
                        Err(e) => self.toast(e, Tone::Warn),
                    }
                }
            }
            Act::Export(i) => {
                if let Some(f) = item(self, i) {
                    match export_to(&downloads_dir(), &f) {
                        Ok(path) => self.toast(format!("Saved to {}", path.display()), Tone::Good),
                        Err(e) => self.toast(format!("Couldn't export: {e}"), Tone::Warn),
                    }
                }
            }
            Act::StartRename(i) => {
                if let Some(f) = item(self, i) {
                    self.library.confirm_delete = None;
                    self.library.rename = Some((f.id, f.name));
                }
            }
            Act::Rename => {
                if let Some((id, name)) = self.library.rename.take() {
                    match self.library.store.rename(&id, &name) {
                        Ok(_) => self.library.reload(),
                        Err(e) => {
                            self.toast(format!("Couldn't rename: {e}"), Tone::Warn);
                            self.library.rename = Some((id, name));
                        }
                    }
                }
            }
            Act::CancelRename => self.library.rename = None,
            Act::AskDelete(i) => {
                if let Some(f) = item(self, i) {
                    self.library.rename = None;
                    self.library.confirm_delete = Some(f.id);
                }
            }
            Act::Delete => {
                if let Some(id) = self.library.confirm_delete.take() {
                    match self.library.store.delete(&id) {
                        Ok(()) => {
                            self.library.reload();
                            self.toast("Deleted from your library", Tone::Info);
                        }
                        Err(e) => self.toast(format!("Couldn't delete: {e}"), Tone::Warn),
                    }
                }
            }
            Act::CancelDelete => self.library.confirm_delete = None,
            Act::Import => match from_text(&self.library.paste) {
                Ok(f) => {
                    if self.add_to_library(f) {
                        self.library.paste.clear();
                    }
                }
                Err(e) => self.library.paste_error = Some(e),
            },
        }
    }

    /// Stores an imported effect and reports the result. Returns whether it was added.
    fn add_to_library(&mut self, file: EffectFile) -> bool {
        match self.library.store.save(file) {
            Ok(f) => {
                self.library.reload();
                self.library.paste_error = None;
                self.toast(format!("Added \"{}\" to My library", f.name), Tone::Good);
                true
            }
            Err(e) => {
                self.library.paste_error = Some(e.clone());
                self.toast(format!("Couldn't add the effect: {e}"), Tone::Warn);
                false
            }
        }
    }

    /// Effect files dropped onto the window go into My library. While a file hovers,
    /// a hint shows where it will go.
    pub fn library_drop(&mut self, ctx: &egui::Context) {
        let (hovering, dropped) =
            ctx.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.clone()));
        if hovering {
            let screen = ctx.content_rect();
            let painter =
                ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::new("drop-hint")));
            painter.rect_filled(screen, 0, Color32::from_black_alpha(140));
            let card = Rect::from_center_size(screen.center(), vec2(420.0, 96.0));
            painter.rect_filled(card, 18, desk::SURFACE);
            painter.rect_stroke(
                card,
                18,
                desk::line(1.6, alpha(MINT, 0.8)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                card.center() - vec2(0.0, 12.0),
                Align2::CENTER_CENTER,
                "Drop to add to My library",
                desk::strong(16.0),
                TEXT,
            );
            painter.text(
                card.center() + vec2(0.0, 14.0),
                Align2::CENTER_CENTER,
                "OpenChroma effect files (.ocfx.json)",
                desk::regular(12.5),
                FAINT,
            );
            self.animating = true;
        }
        if dropped.is_empty() {
            return;
        }
        if !self.library.loaded {
            self.library.reload();
        }
        let mut added = false;
        for f in dropped {
            let name = f
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.name.clone());
            if !name.to_ascii_lowercase().ends_with(".json") {
                self.toast(
                    format!("\"{name}\" isn't an OpenChroma effect file (.ocfx.json)"),
                    Tone::Warn,
                );
                continue;
            }
            let bytes = match (&f.bytes, &f.path) {
                (Some(b), _) => Ok(b.to_vec()),
                (None, Some(path)) => read_capped(path),
                (None, None) => Err("The file could not be read".to_string()),
            };
            match bytes.and_then(|b| parse(&b)) {
                Ok(file) => added |= self.add_to_library(file),
                Err(e) => self.toast(format!("\"{name}\" was not added: {e}"), Tone::Warn),
            }
        }
        if added {
            self.library.tab = Tab::Mine;
            if self.drawer != Some(Drawer::Library) {
                self.toggle_drawer(Drawer::Library);
            }
        }
    }
}

/// Reads at most 64 KiB plus one byte, so a huge file is refused without loading it.
fn read_capped(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(super::MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

fn tab_button(ui: &mut Ui, label: &str, on: bool) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        if on {
            desk::strong(13.0)
        } else {
            desk::regular(13.0)
        },
        TEXT,
    );
    let size = vec2(galley.size().x + 28.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    let fill = if on {
        desk::MINT_DEEP
    } else {
        mix(RAISED, CONTROL, hot)
    };
    p.rect_filled(rect, 15, fill);
    p.galley(
        pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0),
        galley,
        if on { MINT } else { mix(MUTED, TEXT, hot) },
    );
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Defaults, EffectFile};
    use chroma_core::{Effect, effect::builtin};

    #[test]
    fn export_names_come_from_the_id_only() {
        let dir = std::env::temp_dir().join(format!(
            "openchroma-test-export-{}-{}",
            std::process::id(),
            chroma_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let f = EffectFile::new(
            "../../Evil name",
            builtin(Effect::Wave).unwrap(),
            Defaults::default(),
        );
        let a = export_to(&dir, &f).unwrap();
        let b = export_to(&dir, &f).unwrap();
        assert_eq!(a.file_name().unwrap(), "evil-name.ocfx.json");
        assert_eq!(b.file_name().unwrap(), "evil-name-2.ocfx.json");
        assert_eq!(a.parent(), Some(dir.as_path()));
        assert_eq!(parse(&std::fs::read(&a).unwrap()).unwrap(), f);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
