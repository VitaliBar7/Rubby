//! Settings tab: two-column appearance, terminal, profile, and shortcut options.

use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Stroke, Vec2};

use crate::config::{
    AppConfig, CursorStyle, MAX_FONT_SIZE, MAX_SCROLLBACK, MIN_FONT_SIZE, MIN_OPACITY, ThemePreset,
    config_path, shell_choices,
};

const SIDEBAR_W: f32 = 180.0;
const FOOTER_H: f32 = 62.0;
const CONTROL_W: f32 = 220.0;
const NAV_H: f32 = 32.0;
const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    Save,
    Reset,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    #[default]
    Appearance,
    Terminal,
    Profiles,
    Shortcuts,
}

impl Section {
    const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Terminal,
        Self::Profiles,
        Self::Shortcuts,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Terminal => "Terminal",
            Self::Profiles => "Profiles",
            Self::Shortcuts => "Shortcuts",
        }
    }

    fn heading(self) -> &'static str {
        self.label()
    }

    fn blurb(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, type, cursor, and window transparency.",
            Self::Terminal => "History and session behavior for every pane.",
            Self::Profiles => "Default shell for new sessions.",
            Self::Shortcuts => "Keyboard shortcuts available in Rubby.",
        }
    }
}

pub fn show(ui: &mut egui::Ui, draft: &mut AppConfig, status: Option<&str>) -> SettingsAction {
    let mut action = SettingsAction::None;
    let section_id = egui::Id::unique("rubby_settings_section");
    let mut section = ui
        .ctx()
        .data_mut(|data| *data.get_temp_mut_or_default::<Section>(section_id));

    let full = ui.available_rect_before_wrap();
    ui.set_min_size(full.size());

    let body_h = (full.height() - FOOTER_H).max(180.0);
    let body_w = full.width();

    ui.allocate_ui_with_layout(
        Vec2::new(body_w, body_h),
        Layout::left_to_right(Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(body_w, body_h));
            paint_sidebar(ui, &mut section, body_h);
            ui.add_space(16.0);
            let content_w = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(content_w, body_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_min_size(Vec2::new(content_w, body_h));
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            paint_section(ui, section, draft);
                            ui.add_space(12.0);
                        });
                },
            );
        },
    );

    ui.ctx()
        .data_mut(|data| data.insert_temp(section_id, section));

    paint_footer(ui, status, &mut action);
    action
}

fn paint_sidebar(ui: &mut egui::Ui, section: &mut Section, height: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(SIDEBAR_W, height),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(SIDEBAR_W, height));
            ui.add_space(4.0);
            ui.label(RichText::new("Settings").strong().size(18.0));
            ui.add_space(10.0);
            for item in Section::ALL {
                nav_item(ui, section, item);
                ui.add_space(4.0);
            }
        },
    );
}

fn nav_item(ui: &mut egui::Ui, section: &mut Section, item: Section) {
    let selected = *section == item;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, NAV_H), Sense::click());
    let fill = if selected {
        ACCENT
    } else if response.hovered() {
        hover_fill(ui)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    let color = if selected {
        Color32::WHITE
    } else {
        ui.visuals().text_color()
    };
    ui.painter().text(
        rect.left_center() + Vec2::new(12.0, 0.0),
        Align2::LEFT_CENTER,
        item.label(),
        FontId::proportional(13.0),
        color,
    );
    if response.clicked() {
        *section = item;
    }
}

fn paint_section(ui: &mut egui::Ui, section: Section, draft: &mut AppConfig) {
    ui.label(RichText::new(section.heading()).strong().size(18.0));
    ui.label(
        RichText::new(section.blurb())
            .small()
            .color(ui.visuals().weak_text_color()),
    );
    ui.add_space(12.0);

    match section {
        Section::Appearance => paint_appearance(ui, draft),
        Section::Terminal => paint_terminal(ui, draft),
        Section::Profiles => paint_profiles(ui, draft),
        Section::Shortcuts => paint_shortcuts(ui),
    }
}

fn paint_appearance(ui: &mut egui::Ui, draft: &mut AppConfig) {
    card(ui, |ui| {
        setting_grid(ui, "appearance-grid", |ui| {
            setting_row(
                ui,
                "Theme",
                Some("Color palette for the window and terminal."),
                |ui| {
                    egui::ComboBox::from_id_salt("theme")
                        .width(CONTROL_W)
                        .selected_text(draft.theme.label())
                        .show_ui(ui, |ui| {
                            for theme in ThemePreset::ALL {
                                ui.selectable_value(&mut draft.theme, theme, theme.label());
                            }
                        });
                },
            );
            setting_row(
                ui,
                "Font size",
                Some("Size of terminal text, in pixels."),
                |ui| {
                    ui.add(
                        egui::Slider::new(&mut draft.font_size, MIN_FONT_SIZE..=MAX_FONT_SIZE)
                            .suffix(" px")
                            .show_value(true),
                    );
                },
            );
            setting_row(
                ui,
                "Font family",
                Some("Leave blank for the built-in monospace font."),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.font_family)
                            .hint_text("Built-in monospace")
                            .desired_width(CONTROL_W),
                    );
                },
            );
            setting_row(
                ui,
                "Cursor style",
                Some("Shape of the caret in the focused pane."),
                |ui| {
                    egui::ComboBox::from_id_salt("cursor-style")
                        .width(CONTROL_W)
                        .selected_text(draft.cursor_style.label())
                        .show_ui(ui, |ui| {
                            for style in CursorStyle::ALL {
                                ui.selectable_value(&mut draft.cursor_style, style, style.label());
                            }
                        });
                },
            );
            setting_row(
                ui,
                "Blink cursor",
                Some("Flash the caret while the pane is idle."),
                |ui| {
                    ui.add(egui::Checkbox::without_text(&mut draft.cursor_blink));
                },
            );
            setting_row(
                ui,
                "Opacity",
                Some("Window background transparency."),
                |ui| {
                    ui.add(
                        egui::Slider::new(&mut draft.opacity, MIN_OPACITY..=1.0)
                            .fixed_decimals(2)
                            .show_value(true),
                    );
                },
            );
        });
    });
}

fn paint_terminal(ui: &mut egui::Ui, draft: &mut AppConfig) {
    card(ui, |ui| {
        setting_grid(ui, "terminal-grid", |ui| {
            let mut scrollback = draft.scrollback_lines as i32;
            setting_row(
                ui,
                "Scrollback lines",
                Some("History buffer length: lines kept above the live screen."),
                |ui| {
                    if ui
                        .add(
                            egui::Slider::new(&mut scrollback, 0..=MAX_SCROLLBACK as i32)
                                .show_value(true),
                        )
                        .changed()
                    {
                        draft.scrollback_lines = scrollback.max(0) as usize;
                    }
                },
            );
        });
    });
}

fn paint_profiles(ui: &mut egui::Ui, draft: &mut AppConfig) {
    card(ui, |ui| {
        setting_grid(ui, "profiles-grid", |ui| {
            let current_shell = shell_label(&draft.default_shell);
            setting_row(
                ui,
                "Default shell",
                Some("Shell used for new sessions after the next start."),
                |ui| {
                    egui::ComboBox::from_id_salt("default-shell")
                        .width(CONTROL_W)
                        .selected_text(current_shell)
                        .show_ui(ui, |ui| {
                            for (label, command) in shell_choices() {
                                ui.selectable_value(
                                    &mut draft.default_shell,
                                    (*command).to_string(),
                                    *label,
                                );
                            }
                            let custom = custom_shell_value(&draft.default_shell);
                            ui.selectable_value(&mut draft.default_shell, custom, "Custom");
                        });
                },
            );
            if !is_known_shell(&draft.default_shell) {
                setting_row(
                    ui,
                    "Custom path",
                    Some("Executable used when Default shell is set to Custom."),
                    |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.default_shell)
                                .desired_width(CONTROL_W),
                        );
                    },
                );
            }
        });
    });

    ui.add_space(10.0);
    let new_session = if cfg!(target_os = "macos") {
        "Cmd+Shift+T"
    } else {
        "Ctrl+Shift+T"
    };
    ui.label(
        RichText::new(format!(
            "Open other detected profiles from New session ({new_session})."
        ))
        .small()
        .color(ui.visuals().weak_text_color()),
    );
}

fn paint_shortcuts(ui: &mut egui::Ui) {
    let command = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    let rows = [
        (format!("{command}+,"), "Open or focus Settings"),
        (format!("{command}+Shift+T"), "New session"),
        ("Ctrl+B".into(), "Toggle the projects sidebar"),
        ("Ctrl+Tab".into(), "Next tab"),
        ("Ctrl+Shift+Tab".into(), "Previous tab"),
        ("Ctrl+Shift+D".into(), "Split right — choose a profile"),
        ("Ctrl+Shift+E".into(), "Split down — choose a profile"),
        ("Ctrl+Shift+W".into(), "Close focused pane or tab"),
        ("Ctrl+Shift+Delete".into(), "Close focused pane"),
        ("Alt+Delete".into(), "Close focused pane"),
        ("Detach".into(), "Move the current tab into a new window"),
        ("Esc".into(), "Close Settings or the profile picker"),
    ];

    card(ui, |ui| {
        egui::Grid::new("shortcuts-grid")
            .num_columns(2)
            .spacing([28.0, 10.0])
            .striped(false)
            .show(ui, |ui| {
                for (keys, action) in rows {
                    ui.label(RichText::new(keys).monospace().strong());
                    ui.label(action);
                    ui.end_row();
                }
            });
    });
}

fn paint_footer(ui: &mut egui::Ui, status: Option<&str>, action: &mut SettingsAction) {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            *action = SettingsAction::Save;
        }
        if ui.button("Reset to Defaults").clicked() {
            *action = SettingsAction::Reset;
        }
        if ui.button("Close").clicked() {
            *action = SettingsAction::Close;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.vertical(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.label(
                        RichText::new(format!("Saved to {}", config_path().display()))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                });
                if let Some(status) = status {
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        ui.label(RichText::new(status).small());
                    });
                }
            });
        });
    });
}

fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(card_fill(ui))
        .stroke(Stroke::new(1.0, card_stroke(ui)))
        .inner_margin(egui::Margin::symmetric(16, 14))
        .corner_radius(8.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        });
}

fn setting_grid(ui: &mut egui::Ui, id: &str, add_rows: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([28.0, 16.0])
        .min_col_width(320.0)
        .show(ui, add_rows);
}

fn setting_row(
    ui: &mut egui::Ui,
    label: &str,
    description: Option<&str>,
    add_control: impl FnOnce(&mut egui::Ui),
) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).strong());
        if let Some(description) = description {
            ui.label(
                RichText::new(description)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
        }
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_width(CONTROL_W);
        ui.spacing_mut().slider_width = 148.0;
        add_control(ui);
    });
    ui.end_row();
}

fn card_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x1C, 0x20, 0x2C)
    } else {
        Color32::from_rgb(0xF4, 0xF5, 0xF7)
    }
}

fn card_stroke(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x2E, 0x34, 0x46)
    } else {
        Color32::from_rgb(0xD4, 0xD4, 0xD8)
    }
}

fn hover_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(0x27, 0x2C, 0x3B)
    } else {
        Color32::from_rgb(0xE4, 0xE6, 0xEB)
    }
}

fn is_known_shell(shell: &str) -> bool {
    shell_choices()
        .iter()
        .any(|(_, command)| command.eq_ignore_ascii_case(shell))
}

fn shell_label(shell: &str) -> String {
    shell_choices()
        .iter()
        .find(|(_, command)| command.eq_ignore_ascii_case(shell))
        .map(|(label, _)| (*label).to_string())
        .unwrap_or_else(|| "Custom".into())
}

fn custom_shell_value(current: &str) -> String {
    if is_known_shell(current) {
        String::new()
    } else {
        current.to_string()
    }
}
