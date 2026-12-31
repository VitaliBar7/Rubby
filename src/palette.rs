//! Keyboard-driven command palette for tabs, layouts, themes, and session actions.

use eframe::egui::{self, Color32, FontId, Key, RichText};

use crate::config::ThemePreset;

const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);
const MUTED: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteCommand {
    SwitchTab { tab_id: u64 },
    LoadLayout { id: String },
    SetTheme(ThemePreset),
    ToggleBroadcast,
    DetachTab,
    OpenSettings,
    ToggleSidebar,
    NewSession,
    SearchScrollback,
    CopyTail,
    ExportScrollback,
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub label: String,
    pub hint: String,
    pub command: PaletteCommand,
}

#[derive(Clone, Debug, Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub focus: bool,
}

impl PaletteState {
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.focus = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.focus = false;
        self.query.clear();
        self.selected = 0;
    }
}

pub fn filter_items(items: &[PaletteItem], query: &str) -> Vec<PaletteItem> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return items.to_vec();
    }
    items
        .iter()
        .filter(|item| {
            item.label.to_lowercase().contains(&needle)
                || item.hint.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

pub fn show(
    ui: &mut egui::Ui,
    state: &mut PaletteState,
    items: &[PaletteItem],
) -> Option<PaletteCommand> {
    if !state.open {
        return None;
    }

    let filtered = filter_items(items, &state.query);
    if state.selected >= filtered.len() {
        state.selected = filtered.len().saturating_sub(1);
    }

    let mut chosen = None;
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("command-palette-modal")).show(ui.ctx(), |ui| {
        ui.set_min_width(420.0);
        ui.set_max_width(520.0);
        ui.label(
            RichText::new("Command palette")
                .size(16.0)
                .color(Color32::from_rgb(0xF4, 0xF4, 0xF5)),
        );
        ui.add_space(6.0);
        let response = ui.add(
            egui::TextEdit::singleline(&mut state.query)
                .id(egui::Id::unique("command-palette-query"))
                .desired_width(480.0)
                .hint_text("Type a command, tab, layout, or theme")
                .font(FontId::proportional(14.0)),
        );
        if state.focus || (!response.has_focus() && !ui.input(|i| i.pointer.any_down())) {
            response.request_focus();
            state.focus = false;
        }
        if response.changed() {
            state.selected = 0;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowDown)) && !filtered.is_empty() {
            state.selected = (state.selected + 1) % filtered.len();
        }
        if ui.input(|i| i.key_pressed(Key::ArrowUp)) && !filtered.is_empty() {
            state.selected = (state.selected + filtered.len() - 1) % filtered.len();
        }
        if ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(item) = filtered.get(state.selected)
        {
            chosen = Some(item.command.clone());
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }

        ui.add_space(8.0);
        if filtered.is_empty() {
            ui.label(RichText::new("No matching commands").color(MUTED));
        } else {
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for (index, item) in filtered.iter().enumerate() {
                        let selected = index == state.selected;
                        let fill = if selected {
                            ACCENT
                        } else {
                            Color32::TRANSPARENT
                        };
                        let response = ui.add(
                            egui::Button::new(
                                RichText::new(format!("{}    {}", item.label, item.hint))
                                    .color(Color32::from_rgb(0xE5, 0xE7, 0xEB)),
                            )
                            .fill(fill)
                            .min_size(egui::vec2(ui.available_width(), 26.0)),
                        );
                        if response.clicked() {
                            chosen = Some(item.command.clone());
                        }
                        if response.hovered() {
                            state.selected = index;
                        }
                    }
                });
        }
    });
    if modal.backdrop_response.clicked() {
        close = true;
    }
    if close {
        state.close();
        None
    } else {
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_commands_case_insensitively() {
        let items = vec![
            PaletteItem {
                label: "Open Settings".into(),
                hint: "Ctrl+,".into(),
                command: PaletteCommand::OpenSettings,
            },
            PaletteItem {
                label: "Theme: Tokyo Night".into(),
                hint: "Appearance".into(),
                command: PaletteCommand::SetTheme(ThemePreset::TokyoNight),
            },
        ];
        let filtered = filter_items(&items, "tokyo");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].label, "Theme: Tokyo Night");
    }
}
