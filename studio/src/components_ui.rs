//! Editing what is plugged into an adjustable header (fans and strips).

use crate::{
    desk::{self, FAINT, MUTED, RAISED, TEXT},
    widgets,
};
use chroma_core::{
    DeviceSettings,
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
                    let id = egui::Id::new(("custom-count", key));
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
