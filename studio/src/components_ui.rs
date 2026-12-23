//! Editing what is plugged into an adjustable header (fans and strips).

use crate::{
    desk::{self, FAINT, MUTED, RAISED, TEXT},
    widgets,
};
use chroma_core::{
    ColorOrder, DeviceSettings,
    components::{self, Component, ComponentShape, MAX_COMPONENT_LEDS, MAX_COMPONENTS, PRESETS},
};
use eframe::egui::{self, Frame, Margin, RichText, Ui};

/// LEDs one header drives (the Aura limit; the chain is cut there).
const HEADER_MAX: u16 = 120;

fn describe(c: &Component) -> String {
    match c.shape {
        ComponentShape::Fan => format!("Fan · {}", c.leds),
        ComponentShape::Strip => format!("Strip · {}", c.leds),
    }
}

/// One header: its chain of fans and strips, or a plain LED count.
/// `current` is the LED count the engine drives now (a default when never set).
pub fn header(ui: &mut Ui, key: &str, name: &str, current: u16, settings: &mut DeviceSettings) {
    Frame::new()
        .fill(RAISED)
        .corner_radius(12)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let mut chain = settings.components.get(key).cloned().unwrap_or_default();
            let total = components::chain_length(&chain);
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).font(desk::strong(13.5)).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chain.is_empty() {
                        let mut n = settings.strip_lengths.get(key).copied().unwrap_or(current);
                        if widgets::stepper(ui, &mut n, 0..=HEADER_MAX) {
                            settings.strip_lengths.insert(key.to_string(), n);
                        }
                    } else {
                        let text = if total > HEADER_MAX {
                            format!("{total} LEDs, first {HEADER_MAX} lit")
                        } else {
                            format!("{total} LEDs")
                        };
                        ui.label(RichText::new(text).font(desk::regular(12.5)).color(MUTED));
                    }
                });
            });
            let mut remove = None;
            if !chain.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for (i, c) in chain.iter().enumerate() {
                        if ui
                            .add(egui::Button::new(
                                RichText::new(format!("{}  ×", describe(c)))
                                    .font(desk::regular(12.5))
                                    .color(TEXT),
                            ))
                            .on_hover_text("Remove")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    }
                });
            } else {
                let text = match settings.strip_lengths.get(key) {
                    Some(0) => Some("Off: OpenChroma stops driving this header."),
                    None => Some("Not set up yet: the first LEDs light as one strip. Add your fans for real rings."),
                    Some(_) => None,
                };
                if let Some(text) = text {
                    ui.label(RichText::new(text).font(desk::regular(12.0)).color(FAINT));
                }
            }
            color_order_row(ui, key, settings);
            let mut changed = remove.is_some();
            if let Some(i) = remove {
                chain.remove(i);
            }
            if chain.len() < MAX_COMPONENTS {
                ui.horizontal(|ui| {
                    let mut options: Vec<String> = vec!["Add a fan or strip...".to_string()];
                    options.extend(PRESETS.iter().map(|p| p.0.to_string()));
                    let mut pick = 0usize;
                    if widgets::select(ui, &format!("add-{key}"), &options, &mut pick) && pick > 0 {
                        let (_, shape, leds) = PRESETS[pick - 1];
                        chain.push(Component { shape, leds });
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    // Any other count: type it, then add a fan or strip with it.
                    let id = egui::Id::unique(("custom-count", key));
                    let mut n: u16 = ui.data(|d| d.get_temp(id)).unwrap_or(10);
                    ui.add(
                        egui::DragValue::new(&mut n)
                            .range(1..=MAX_COMPONENT_LEDS)
                            .suffix(" LEDs"),
                    );
                    ui.data_mut(|d| d.insert_temp(id, n));
                    if widgets::ghost(ui, &format!("Add fan ({n})")).clicked() {
                        chain.push(Component {
                            shape: ComponentShape::Fan,
                            leds: n,
                        });
                        changed = true;
                    }
                    if widgets::ghost(ui, &format!("Add strip ({n})")).clicked() {
                        chain.push(Component {
                            shape: ComponentShape::Strip,
                            leds: n,
                        });
                        changed = true;
                    }
                });
            }
            if changed {
                if chain.is_empty() {
                    // Back to "not set up": the header drives its default length.
                    settings.components.remove(key);
                    settings.strip_lengths.remove(key);
                } else {
                    settings.strip_lengths.insert(
                        key.to_string(),
                        components::chain_length(&chain).min(HEADER_MAX),
                    );
                    settings.components.insert(key.to_string(), chain);
                }
            }
        });
}

/// Output fixes for one header: colour order (fans that read their colour bytes in
/// another order), a power limit (long chains that sag and lose blue at full load) and
/// a colour balance (fans that tint differently from the others).
pub fn color_order_row(ui: &mut Ui, key: &str, settings: &mut DeviceSettings) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Colour order")
                .font(desk::regular(12.5))
                .color(MUTED),
        )
        .on_hover_text(
            "If these lights show the wrong colours (green or orange instead of blue or purple), try the orders until they match the rest.",
        );
        let order = settings.color_order.get(key).copied().unwrap_or_default();
        let options: Vec<String> = ColorOrder::ALL
            .iter()
            .map(|o| o.label().to_string())
            .collect();
        let mut pick = ColorOrder::ALL
            .iter()
            .position(|o| *o == order)
            .unwrap_or(0);
        if widgets::select(ui, &format!("order-{key}"), &options, &mut pick) {
            match ColorOrder::ALL[pick] {
                ColorOrder::Rgb => settings.color_order.remove(key),
                o => settings.color_order.insert(key.to_string(), o),
            };
        }
    });
    let mut limit = settings.power_limit.get(key).copied().unwrap_or(1.0) * 100.0;
    let limit_resp = widgets::slider(ui, "Power limit", &mut limit, 10.0..=100.0, |v| {
        if v >= 99.5 {
            "Off".to_string()
        } else {
            format!("{v:.0}%")
        }
    });
    if limit_resp {
        let v = (limit / 100.0).clamp(0.1, 1.0);
        if v >= 0.995 {
            settings.power_limit.remove(key);
        } else {
            settings.power_limit.insert(key.to_string(), v);
        }
    }
    let id = egui::Id::unique(("part-balance-open", key));
    let mut open: bool =
        ui.data(|d| d.get_temp(id)).unwrap_or(false) || settings.part_balance.contains_key(key);
    if !open && widgets::ghost(ui, "Colour balance...").on_hover_text(
        "Fans that tint differently from your others: lower the colour they show too much of.",
    ).clicked()
    {
        open = true;
    }
    ui.data_mut(|d| d.insert_temp(id, open));
    if open {
        let mut gains = settings
            .part_balance
            .get(key)
            .copied()
            .unwrap_or(chroma_core::NEUTRAL_BALANCE);
        let mut changed = false;
        for (gain, label) in gains.iter_mut().zip(["Red", "Green", "Blue"]) {
            let mut percent = *gain * 100.0;
            if widgets::slider(ui, label, &mut percent, 0.0..=100.0, |v| format!("{v:.0}%")) {
                *gain = (percent / 100.0).clamp(0.0, 1.0);
                changed = true;
            }
        }
        if changed {
            if gains == chroma_core::NEUTRAL_BALANCE {
                settings.part_balance.remove(key);
            } else {
                settings.part_balance.insert(key.to_string(), gains);
            }
        }
        if settings.part_balance.contains_key(key)
            && widgets::ghost(ui, "Reset colour balance").clicked()
        {
            settings.part_balance.remove(key);
            ui.data_mut(|d| d.insert_temp(id, false));
        }
    }
}
