//! Custom controls in the studio's visual language: soft, rounded, borderless.

use crate::desk::{self, CONTROL, CONTROL_HI, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix};
use chroma_core::Rgb;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Margin, Popup, PopupCloseBehavior, Pos2, Rect,
    Response, RichText, Sense, Shadow, Ui, Vec2, pos2, vec2,
};
use std::ops::RangeInclusive;

/// Curated colours that look good on LEDs (saturated, distinct hues).
pub const SWATCHES: [Rgb; 9] = [
    [49, 231, 205],
    [56, 182, 255],
    [72, 96, 255],
    [150, 92, 255],
    [255, 72, 196],
    [255, 70, 84],
    [255, 140, 40],
    [255, 214, 90],
    [255, 244, 230],
];

pub fn card_frame() -> Frame {
    Frame::new()
        .fill(desk::SURFACE)
        .corner_radius(16)
        .inner_margin(Margin::same(16))
        .shadow(Shadow {
            offset: [0, 6],
            blur: 22,
            spread: 0,
            color: Color32::from_black_alpha(70),
        })
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(desk::strong(20.0)).color(TEXT));
}

pub fn section(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(desk::strong(14.0)).color(TEXT));
}

pub fn caption(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(
        RichText::new(text.into())
            .font(desk::regular(12.0))
            .color(FAINT),
    )
}

pub fn body(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(
        RichText::new(text.into())
            .font(desk::regular(13.5))
            .color(MUTED),
    )
}

/// iOS-style switch with an animated knob.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let hover = ui
        .ctx()
        .animate_bool_responsive(resp.id.with("h"), resp.hovered());
    let track = mix(mix(CONTROL, CONTROL_HI, hover), desk::MINT_DEEP, t);
    let p = ui.painter();
    p.rect_filled(rect, 11, track);
    if t > 0.0 {
        p.rect_stroke(
            rect,
            11,
            desk::line(1.0, alpha(MINT, 0.35 * t)),
            egui::StrokeKind::Inside,
        );
    }
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    let knob = pos2(x, rect.center().y);
    p.circle_filled(knob + vec2(0.0, 1.0), 8.5, Color32::from_black_alpha(60));
    p.circle_filled(knob, 8.0, mix(MUTED, MINT, t));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, ""));
    resp
}

/// A labelled row: text left, widget right.
pub fn row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).font(desk::regular(13.5)).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    })
    .inner
}

/// Full-width slider: label and value above a slim rail with a soft knob.
pub fn slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    format: impl Fn(f32) -> String,
) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let rail = Rect::from_min_max(
        pos2(rect.left() + 8.0, rect.top() + 30.0),
        pos2(rect.right() - 8.0, rect.top() + 34.0),
    );
    let mut changed = false;
    // A quick tap can press and release within one frame: handle the click too.
    if (resp.is_pointer_button_down_on() || resp.clicked())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let t = ((p.x - rail.left()) / rail.width()).clamp(0.0, 1.0);
        let next = lo + t * (hi - lo);
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            changed = true;
        }
    }
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let hot = ui
        .ctx()
        .animate_bool_responsive(resp.id, resp.hovered() || resp.dragged());
    let p = ui.painter();
    p.text(
        rect.left_top() + vec2(0.0, 2.0),
        Align2::LEFT_TOP,
        label,
        desk::regular(13.5),
        TEXT,
    );
    p.text(
        rect.right_top() + vec2(0.0, 2.0),
        Align2::RIGHT_TOP,
        format(*value),
        desk::regular(12.5),
        mix(MUTED, MINT, hot),
    );
    p.rect_filled(rail, 2, CONTROL);
    let x = rail.left() + t * rail.width();
    p.rect_filled(
        Rect::from_min_max(rail.min, pos2(x, rail.max.y)),
        2,
        mix(alpha(MINT, 0.75), MINT, hot),
    );
    let knob = pos2(x, rail.center().y);
    p.circle_filled(
        knob + vec2(0.0, 1.5),
        8.0 + hot,
        Color32::from_black_alpha(80),
    );
    p.circle_filled(knob, 7.0 + hot * 1.5, TEXT);
    changed
}

/// A rounded colour well that opens a picker. Returns true when the colour changed.
pub fn color_well(ui: &mut Ui, color: &mut Rgb) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 28.0), Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(rect, 10, desk::rgb(*color));
    p.rect_stroke(
        rect,
        10,
        desk::line(
            1.0 + hot,
            Color32::from_white_alpha(40 + (60.0 * hot) as u8),
        ),
        egui::StrokeKind::Inside,
    );
    let mut changed = false;
    Popup::from_toggle_button_response(&resp)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .gap(6.0)
        .show(|ui| {
            ui.spacing_mut().slider_width = 220.0;
            let mut c = desk::rgb(*color);
            if egui::color_picker::color_picker_color32(
                ui,
                &mut c,
                egui::color_picker::Alpha::Opaque,
            ) {
                *color = [c.r(), c.g(), c.b()];
                changed = true;
            }
        });
    changed
}

/// Row of curated swatches. Returns true when one was picked.
pub fn swatches(ui: &mut Ui, current: &mut Rgb) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let size = ((ui.available_width() - 6.0 * (SWATCHES.len() - 1) as f32)
            / SWATCHES.len() as f32)
            .clamp(16.0, 24.0);
        for c in SWATCHES {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
            let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
            let selected = *current == c;
            let p = ui.painter();
            let r = size / 2.0 - 2.0 + hot;
            p.circle_filled(rect.center(), r, desk::rgb(c));
            if selected {
                p.circle_stroke(rect.center(), size / 2.0 + 1.0, desk::line(1.5, TEXT));
            }
            if resp.clicked() {
                *current = c;
                changed = true;
            }
        }
    });
    changed
}

/// Quiet text button (no fill until hovered).
pub fn ghost(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).font(desk::regular(13.0)).color(MUTED))
            .fill(Color32::TRANSPARENT)
            .corner_radius(10),
    )
}

/// Soft filled button.
pub fn soft(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).font(desk::regular(13.0)).color(TEXT))
            .fill(CONTROL)
            .corner_radius(10)
            .min_size(vec2(0.0, 30.0)),
    )
}

/// Primary (mint) button.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).font(desk::strong(13.0)).color(desk::BG))
            .fill(MINT)
            .corner_radius(10)
            .min_size(vec2(0.0, 30.0)),
    )
}

/// Round icon button; `paint` draws the glyph at the given centre.
pub fn icon_button(
    ui: &mut Ui,
    size: f32,
    active: bool,
    paint: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    let fill = if active {
        desk::MINT_DEEP
    } else {
        alpha(CONTROL, hot)
    };
    p.rect_filled(rect, CornerRadius::same((size / 2.0) as u8), fill);
    paint(
        p,
        rect.center(),
        if active { MINT } else { mix(MUTED, TEXT, hot) },
    );
    resp
}

/// `[-] value [+]` stepper for LED counts. Meant for a right-to-left row (see `row`),
/// so the widgets are added plus first.
pub fn stepper(ui: &mut Ui, value: &mut u16, range: RangeInclusive<u16>) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let plus = icon_button(ui, 26.0, false, |p, c, col| {
            desk::icon::plus(p, c, 18.0, col)
        });
        let mut v = *value as i32;
        ui.add_sized(
            vec2(40.0, 26.0),
            egui::DragValue::new(&mut v)
                .range(*range.start() as i32..=*range.end() as i32)
                .speed(0.25),
        );
        let minus = icon_button(ui, 26.0, false, |p, c, col| {
            desk::icon::minus(p, c, 18.0, col)
        });
        if plus.clicked() {
            v += 1;
        }
        if minus.clicked() {
            v -= 1;
        }
        let v = v.clamp(*range.start() as i32, *range.end() as i32) as u16;
        if v != *value {
            *value = v;
            changed = true;
        }
    });
    changed
}

/// Small status dot with a soft halo.
pub fn status_dot(p: &egui::Painter, center: Pos2, color: Color32) {
    desk::glow(p, center, 9.0, color, 0.45);
    p.circle_filled(center, 3.5, color);
}

/// Pill-shaped chip with a label, used for engine state in the top bar.
pub fn chip(ui: &mut Ui, dot: Option<Color32>, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), desk::regular(12.5), MUTED);
    let pad = if dot.is_some() { 26.0 } else { 12.0 };
    let size = vec2(galley.size().x + pad + 12.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 14, RAISED);
    if let Some(c) = dot {
        status_dot(p, pos2(rect.left() + 14.0, rect.center().y), c);
    }
    p.galley(
        pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0),
        galley,
        MUTED,
    );
    resp
}

/// Clickable pill: a quick-add choice. Lights up on hover.
pub fn pill_button(ui: &mut Ui, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), desk::regular(12.5), desk::TEXT);
    let size = vec2(galley.size().x + 24.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(rect, 14, desk::mix(RAISED, desk::CONTROL_HI, hot));
    p.galley(
        pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        desk::TEXT,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Small amber pill such as "Experimental", right-aligned at `right_top`. Returns its
/// rectangle.
pub fn badge(p: &egui::Painter, right_top: Pos2, text: &str) -> Rect {
    let galley = p.layout_no_wrap(text.to_string(), desk::strong(10.5), desk::AMBER);
    let size = galley.size() + vec2(14.0, 4.0);
    let rect = Rect::from_min_size(right_top - vec2(size.x, 0.0), size);
    p.rect_filled(rect, 9, alpha(desk::AMBER, 0.14));
    p.galley(rect.center() - galley.size() / 2.0, galley, desk::AMBER);
    rect
}

/// [`badge`] as a widget in the layout.
pub fn badge_ui(ui: &mut Ui, text: &str) -> Response {
    let width = ui
        .painter()
        .layout_no_wrap(text.to_string(), desk::strong(10.5), desk::AMBER)
        .size()
        .x
        + 14.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    badge(ui.painter(), rect.right_top(), text);
    resp
}

/// Simple select: a soft button showing the current option that opens a list.
pub fn select(ui: &mut Ui, id: &str, options: &[String], selected: &mut usize) -> bool {
    let current = options
        .get(*selected)
        .cloned()
        .unwrap_or_else(|| "None available".into());
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(rect, 10, mix(CONTROL, CONTROL_HI, hot));
    p.text(
        rect.left_center() + vec2(12.0, 0.0),
        Align2::LEFT_CENTER,
        &current,
        desk::regular(13.0),
        TEXT,
    );
    desk::icon::chevron_down(p, rect.right_center() - vec2(16.0, 0.0), 16.0, MUTED);
    let mut changed = false;
    Popup::menu(&resp)
        .id(egui::Id::new(id))
        .width(width)
        .show(|ui| {
            for (i, name) in options.iter().enumerate() {
                if ui.selectable_label(i == *selected, name).clicked() {
                    *selected = i;
                    changed = true;
                }
            }
        });
    changed
}

/// Single-line text that ends in an ellipsis when it does not fit.
pub fn one_line(
    p: &egui::Painter,
    text: String,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width);
    p.layout_job(job)
}
