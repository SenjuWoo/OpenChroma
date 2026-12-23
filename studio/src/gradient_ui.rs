//! Gradient editor: a colour bar with markers. Click the bar to add a colour, drag a
//! marker to move it, right-click one to remove it, and pick a marker to change its
//! colour. Ready-made gradients and the user's saved ones are one click away.

use crate::{
    desk::{self, CONTROL, CORAL, MINT, TEXT, alpha},
    editor, widgets,
};
use chroma_core::{
    MAX_GRADIENT_NAME, Rgb, SavedGradient,
    effect::{MAX_STOPS, Paint, Stop, gradient_at},
};
use eframe::egui::{
    self, Color32, CornerRadius, Id, Mesh, Popup, PopupCloseBehavior, Rect, Sense, Shape,
    StrokeKind, Ui, pos2, vec2,
};

/// What the gradient controls need besides the stops: the scene colours (for Primary
/// and Accent stops) and the user's saved gradients.
pub struct Palette<'a> {
    pub scene: (Rgb, Rgb),
    pub saved: &'a mut Vec<SavedGradient>,
    /// Set when `saved` changed, so the settings get written.
    pub saved_changed: bool,
}

impl Palette<'_> {
    pub fn resolve(&self, paint: Paint) -> Rgb {
        match paint {
            Paint::Primary => self.scene.0,
            Paint::Accent => self.scene.1,
            Paint::Rgb(c) => c,
        }
    }

    fn at(&self, stops: &[Stop], p: f32) -> Rgb {
        gradient_at(stops, |c| self.resolve(c), p)
    }
}

/// Ready-made gradients, in fixed colours so they look the same with any scene colours.
pub const PRESETS: [(&str, &[(f32, Rgb)]); 12] = [
    (
        "Fire",
        &[
            (0.0, [255, 240, 170]),
            (0.3, [255, 150, 0]),
            (0.65, [230, 30, 0]),
            (1.0, [90, 0, 10]),
        ],
    ),
    (
        "Ocean",
        &[
            (0.0, [190, 255, 250]),
            (0.45, [0, 170, 255]),
            (1.0, [10, 30, 150]),
        ],
    ),
    (
        "Sunset",
        &[
            (0.0, [255, 205, 70]),
            (0.4, [255, 90, 70]),
            (0.75, [220, 40, 140]),
            (1.0, [110, 40, 200]),
        ],
    ),
    (
        "Synthwave",
        &[
            (0.0, [255, 0, 140]),
            (0.5, [130, 0, 255]),
            (1.0, [0, 210, 255]),
        ],
    ),
    ("Neon", &[(0.0, [0, 255, 190]), (1.0, [255, 0, 210])]),
    (
        "Ice",
        &[
            (0.0, [255, 255, 255]),
            (0.5, [120, 215, 255]),
            (1.0, [40, 70, 255]),
        ],
    ),
    (
        "Toxic",
        &[
            (0.0, [210, 255, 0]),
            (0.5, [0, 255, 70]),
            (1.0, [0, 110, 50]),
        ],
    ),
    (
        "Lava",
        &[
            (0.0, [255, 220, 0]),
            (0.45, [255, 60, 0]),
            (1.0, [130, 0, 0]),
        ],
    ),
    (
        "Forest",
        &[
            (0.0, [190, 255, 110]),
            (0.5, [40, 200, 60]),
            (1.0, [0, 90, 50]),
        ],
    ),
    (
        "Candy",
        &[
            (0.0, [255, 110, 200]),
            (0.5, [255, 255, 255]),
            (1.0, [110, 200, 255]),
        ],
    ),
    (
        "Equalizer",
        &[
            (0.0, [0, 255, 60]),
            (0.6, [255, 230, 0]),
            (1.0, [255, 20, 0]),
        ],
    ),
    (
        "Rainbow",
        &[
            (0.0, [255, 0, 0]),
            (0.17, [255, 140, 0]),
            (0.33, [255, 240, 0]),
            (0.5, [0, 255, 60]),
            (0.67, [0, 200, 255]),
            (0.83, [40, 60, 255]),
            (1.0, [200, 0, 255]),
        ],
    ),
];

/// The stops of a ready-made gradient.
pub fn preset(name: &str) -> Vec<Stop> {
    PRESETS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or_else(your_colours, |(_, stops)| fixed(stops))
}

fn fixed(stops: &[(f32, Rgb)]) -> Vec<Stop> {
    stops
        .iter()
        .map(|&(at, c)| Stop {
            at,
            color: Paint::Rgb(c),
        })
        .collect()
}

/// Primary to accent: follows the scene's colour pickers.
fn your_colours() -> Vec<Stop> {
    vec![
        Stop {
            at: 0.0,
            color: Paint::Primary,
        },
        Stop {
            at: 1.0,
            color: Paint::Accent,
        },
    ]
}

const BAR_H: f32 = 26.0;
const PAD: f32 = 9.0;
const SWATCH: f32 = 14.0;
/// Width of a row in the gradient list.
const GALLERY_W: f32 = 236.0;

/// Paints `stops` left to right into `rect`, exactly as the renderer blends them.
fn paint_ramp(p: &egui::Painter, rect: Rect, stops: &[Stop], pal: &Palette) {
    let mut xs: Vec<f32> = stops.iter().map(|s| s.at.clamp(0.0, 1.0)).collect();
    xs.extend([0.0, 1.0]);
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    let mut mesh = Mesh::default();
    for (i, &u) in xs.iter().enumerate() {
        let c = desk::rgb(pal.at(stops, u));
        let x = rect.left() + u * rect.width();
        mesh.colored_vertex(pos2(x, rect.top()), c);
        mesh.colored_vertex(pos2(x, rect.bottom()), c);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// The bar with its markers, the selected marker's colour and position, and the
/// gradient tools. Returns whether `stops` changed.
pub fn editor(ui: &mut Ui, stops: &mut Vec<Stop>, pal: &mut Palette) -> bool {
    let before = stops.clone();
    let id = ui.scope_id().with("gradient");
    let sel_id = id.with("selected");
    let mut sel: Option<usize> = ui
        .data(|d| d.get_temp::<usize>(sel_id))
        .filter(|&j| j < stops.len());

    let width = ui.available_width();
    let (outer, bar_resp) =
        ui.allocate_exact_size(vec2(width, BAR_H + SWATCH + 10.0), Sense::click());
    let bar = Rect::from_min_max(
        pos2(outer.left() + PAD, outer.top()),
        pos2(outer.right() - PAD, outer.top() + BAR_H),
    );
    let x_of = |at: f32| bar.left() + at.clamp(0.0, 1.0) * bar.width();
    let swatch_of = |at: f32| {
        Rect::from_center_size(
            pos2(x_of(at), bar.bottom() + 6.0 + SWATCH / 2.0),
            vec2(SWATCH, SWATCH),
        )
    };

    // Markers first, so a click on one is not also a click on the bar.
    let mut remove = None;
    let mut on_marker = false;
    let mut hovered = None;
    for j in 0..stops.len() {
        let hit = swatch_of(stops[j].at).expand(3.0);
        let resp = ui
            .interact(hit, id.with(("stop", j)), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        if resp.hovered() || resp.dragged() {
            hovered = Some(j);
            on_marker = true;
        }
        if resp.clicked() || resp.drag_started() {
            sel = Some(j);
        }
        if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            stops[j].at = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        }
        if resp.secondary_clicked() && stops.len() > 2 {
            remove = Some(j);
        }
    }
    if let Some(j) = remove {
        stops.remove(j);
        sel = None;
    }
    if bar_resp.clicked()
        && !on_marker
        && stops.len() < MAX_STOPS
        && let Some(pos) = bar_resp.interact_pointer_pos()
    {
        let at = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        let color = Paint::Rgb(pal.at(stops, at));
        stops.push(Stop { at, color });
        sel = Some(stops.len() - 1);
    }
    let bar_resp = bar_resp.on_hover_text(if stops.len() < MAX_STOPS {
        "Click to add a colour here. Drag a marker to move it; right-click it to remove it."
    } else {
        "Drag a marker to move it; right-click it to remove it."
    });
    if bar_resp.hovered() && !on_marker {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let p = ui.painter();
    p.rect_filled(bar, 4, CONTROL);
    paint_ramp(p, bar, stops, pal);
    p.rect_stroke(
        bar,
        4,
        desk::line(1.0, Color32::from_white_alpha(36)),
        StrokeKind::Outside,
    );
    if let Some(j) = sel {
        let x = x_of(stops[j].at);
        p.line_segment(
            [pos2(x, bar.top()), pos2(x, bar.bottom())],
            desk::line(1.5, Color32::from_white_alpha(200)),
        );
    }
    // Draw the selected marker last so it sits on top.
    let order: Vec<usize> = (0..stops.len())
        .filter(|&j| Some(j) != sel)
        .chain(sel)
        .collect();
    for j in order {
        let s = swatch_of(stops[j].at);
        let x = s.center().x;
        let (stroke, width) = if Some(j) == sel {
            (MINT, 2.0)
        } else if Some(j) == hovered {
            (TEXT, 1.5)
        } else {
            (Color32::from_white_alpha(150), 1.0)
        };
        p.add(Shape::convex_polygon(
            vec![
                pos2(x, bar.bottom() + 1.0),
                pos2(x + 5.0, s.top() + 0.5),
                pos2(x - 5.0, s.top() + 0.5),
            ],
            stroke,
            egui::Stroke::NONE,
        ));
        p.rect_filled(s, 4, desk::rgb(pal.resolve(stops[j].color)));
        p.rect_stroke(s, 4, desk::line(width, stroke), StrokeKind::Outside);
    }

    // The selected marker's colour and place.
    match sel {
        Some(j) => {
            ui.horizontal(|ui| {
                widgets::caption(ui, format!("Colour {} of {}", j + 1, stops.len()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if stops.len() > 2
                        && widgets::icon_button(ui, 24.0, false, |p, c, col| {
                            desk::icon::close(p, c, 16.0, col)
                        })
                        .on_hover_text("Remove this colour")
                        .clicked()
                    {
                        remove = Some(j);
                    }
                });
            });
            if let Some(j) = remove.filter(|_| stops.len() > 2) {
                stops.remove(j);
                sel = None;
            } else {
                editor::paint_row(ui, "Colour", &mut stops[j].color, pal.scene);
                let mut pct = stops[j].at * 100.0;
                if widgets::slider(ui, "Position", &mut pct, 0.0..=100.0, |v| {
                    format!("{v:.0}%")
                }) {
                    stops[j].at = (pct / 100.0).clamp(0.0, 1.0);
                }
            }
        }
        None => {
            widgets::caption(
                ui,
                "Click the bar to add a colour, drag the markers, click one to change it.",
            );
        }
    }

    tools(ui, id, stops, &mut sel, pal);

    match sel {
        Some(j) => {
            ui.data_mut(|d| d.insert_temp(sel_id, j));
        }
        None => ui.data_mut(|d| d.remove::<usize>(sel_id)),
    }
    *stops != before
}

/// Ready-made and saved gradients, reverse, spread evenly, save.
fn tools(ui: &mut Ui, id: Id, stops: &mut Vec<Stop>, sel: &mut Option<usize>, pal: &mut Palette) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let open = widgets::pill_button(ui, "Gradients…")
            .on_hover_text("Ready-made gradients and the ones you saved");
        Popup::from_toggle_button_response(&open)
            .id(id.with("presets"))
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .width(GALLERY_W + 16.0)
            .show(|ui| {
                ui.set_width(GALLERY_W);
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .show(ui, |ui| {
                        if let Some(chosen) = gallery(ui, stops, pal) {
                            *stops = chosen;
                            *sel = None;
                            ui.close();
                        }
                    });
            });
        if widgets::pill_button(ui, "Reverse")
            .on_hover_text("Flip the gradient end to end")
            .clicked()
        {
            for s in stops.iter_mut() {
                s.at = 1.0 - s.at;
            }
        }
        if widgets::pill_button(ui, "Spread evenly")
            .on_hover_text("Same distance between every colour, in their current order")
            .clicked()
        {
            let mut order: Vec<usize> = (0..stops.len()).collect();
            order.sort_by(|&a, &b| stops[a].at.total_cmp(&stops[b].at));
            let last = (stops.len().max(2) - 1) as f32;
            for (k, j) in order.into_iter().enumerate() {
                stops[j].at = k as f32 / last;
            }
        }
        let save = widgets::pill_button(ui, "Save…").on_hover_text("Keep this gradient by name");
        Popup::from_toggle_button_response(&save)
            .id(id.with("save"))
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(6.0)
            .width(240.0)
            .show(|ui| save_form(ui, id, stops, pal));
    });
}

/// One row per gradient: swatch and name. Returns the chosen stops.
fn gallery(ui: &mut Ui, current: &[Stop], pal: &mut Palette) -> Option<Vec<Stop>> {
    let mut chosen = None;
    let mut entries: Vec<(String, Vec<Stop>, bool)> =
        vec![("Your colours".into(), your_colours(), false)];
    entries.extend(
        PRESETS
            .iter()
            .map(|(n, s)| (n.to_string(), fixed(s), false)),
    );
    if !pal.saved.is_empty() {
        entries.extend(
            pal.saved
                .iter()
                .map(|g| (g.name.clone(), g.stops.clone(), true)),
        );
    }
    let mut delete = None;
    let mut saved_header = false;
    for (name, stops, saved) in &entries {
        if *saved && !saved_header {
            saved_header = true;
            ui.add_space(4.0);
            widgets::caption(ui, "Saved");
        }
        ui.horizontal(|ui| {
            let w = GALLERY_W - if *saved { 30.0 } else { 0.0 };
            let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
            let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
            let p = ui.painter();
            let active = stops.as_slice() == current;
            p.rect_filled(
                rect,
                6,
                if active {
                    desk::MINT_DEEP
                } else {
                    alpha(desk::CONTROL_HI, hot)
                },
            );
            let swatch = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(86.0, 14.0));
            paint_ramp(p, swatch, stops, pal);
            p.rect_stroke(
                swatch,
                CornerRadius::same(3),
                desk::line(1.0, Color32::from_white_alpha(30)),
                StrokeKind::Outside,
            );
            let text = widgets::one_line(
                p,
                name.clone(),
                desk::regular(12.5),
                if active { MINT } else { TEXT },
                rect.width() - 108.0,
            );
            p.galley(
                pos2(swatch.right() + 10.0, rect.center().y - text.size().y / 2.0),
                text,
                TEXT,
            );
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                chosen = Some(stops.clone());
            }
            if *saved
                && widgets::icon_button(ui, 24.0, false, |p, c, col| {
                    desk::icon::close(p, c, 14.0, col)
                })
                .on_hover_text("Delete this saved gradient")
                .clicked()
            {
                delete = Some(name.clone());
            }
        });
    }
    if let Some(name) = delete {
        pal.saved.retain(|g| g.name != name);
        pal.saved_changed = true;
    }
    chosen
}

fn save_form(ui: &mut Ui, id: Id, stops: &[Stop], pal: &mut Palette) {
    let name_id = id.with("save-name");
    let err_id = id.with("save-error");
    let mut name: String = ui.data(|d| d.get_temp(name_id)).unwrap_or_default();
    ui.label(
        egui::RichText::new("Save gradient")
            .font(desk::strong(13.0))
            .color(TEXT),
    );
    let edit = ui.add(
        egui::TextEdit::singleline(&mut name)
            .hint_text("Name")
            .char_limit(MAX_GRADIENT_NAME)
            .desired_width(f32::INFINITY),
    );
    if edit.changed() {
        ui.data_mut(|d| d.remove::<String>(err_id));
    }
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let replaces = pal
        .saved
        .iter()
        .any(|g| g.name.eq_ignore_ascii_case(name.trim()));
    if replaces {
        widgets::caption(ui, "Replaces the saved gradient with this name.");
    }
    if widgets::primary(ui, "Save").clicked() || enter {
        match chroma_core::save_gradient(pal.saved, &name, stops) {
            Ok(()) => {
                pal.saved_changed = true;
                name.clear();
                ui.data_mut(|d| d.remove::<String>(err_id));
                ui.close();
            }
            Err(e) => {
                ui.data_mut(|d| d.insert_temp(err_id, e));
            }
        }
    }
    if let Some(e) = ui.data(|d| d.get_temp::<String>(err_id)) {
        ui.label(
            egui::RichText::new(e)
                .font(desk::regular(12.0))
                .color(CORAL),
        );
    }
    widgets::caption(
        ui,
        "Saved gradients show under Gradients… everywhere, in every profile.",
    );
    ui.data_mut(|d| d.insert_temp(name_id, name));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::effect::check_stops;

    #[test]
    fn presets_are_valid_and_sorted() {
        for (name, stops) in PRESETS {
            check_stops(&fixed(stops)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(stops.windows(2).all(|w| w[0].0 < w[1].0), "{name}");
            assert_eq!(stops.first().unwrap().0, 0.0, "{name}");
            assert_eq!(stops.last().unwrap().0, 1.0, "{name}");
        }
        assert_eq!(preset("Fire").len(), 4);
        assert_eq!(preset("unknown"), your_colours());
    }
}
