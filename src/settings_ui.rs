//! Settings tab: two-column appearance, terminal, profile, and shortcut options.

use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, RichText, Sense, Stroke, Vec2};

use crate::config::{
    AppConfig, CursorStyle, MAX_FONT_SIZE, MAX_SCROLLBACK, MIN_FONT_SIZE, MIN_OPACITY, ThemePreset,
    config_path, shell_choices,
};

const SIDEBAR_W: f32 = 180.0;
const SIDEBAR_COMPACT_W: f32 = 128.0;
const FOOTER_H: f32 = 62.0;
const CONTROL_W: f32 = 220.0;
const NAV_H: f32 = 32.0;
const STACK_BELOW: f32 = 680.0;
const NAV_STRIP_BELOW: f32 = 640.0;
const COMPACT_NAV_BELOW: f32 = 760.0;
const CARD_PAD_X: i8 = 16;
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
            Self::Terminal => "History, editor, and session behavior for every pane.",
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
    ui.set_max_width(full.width());

    let footer_h = if full.width() < STACK_BELOW {
        FOOTER_H + 18.0
    } else {
        FOOTER_H
    };
    let body_h = (full.height() - footer_h).max(140.0);
    let body_w = full.width();
    let nav_strip = body_w < NAV_STRIP_BELOW;
    let nav_w = if body_w < COMPACT_NAV_BELOW {
        SIDEBAR_COMPACT_W
    } else {
        SIDEBAR_W
    };

    if nav_strip {
        ui.allocate_ui_with_layout(
            Vec2::new(body_w, body_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(body_w, body_h));
                ui.set_max_width(body_w);
                paint_nav_strip(ui, &mut section, body_w);
                ui.add_space(10.0);
                let content_h = ui.available_height().max(80.0);
                paint_content(ui, section, draft, body_w, content_h);
            },
        );
    } else {
        ui.allocate_ui_with_layout(
            Vec2::new(body_w, body_h),
            Layout::left_to_right(Align::Min),
            |ui| {
                ui.set_min_size(Vec2::new(body_w, body_h));
                ui.set_max_width(body_w);
                paint_sidebar(ui, &mut section, nav_w, body_h);
                ui.add_space(12.0);
                let content_w = ui.available_width().min(body_w - nav_w - 12.0).max(120.0);
                paint_content(ui, section, draft, content_w, body_h);
            },
        );
    }

    ui.ctx()
        .data_mut(|data| data.insert_temp(section_id, section));

    paint_footer(ui, status, &mut action, full.width());
    action
}

fn paint_content(
    ui: &mut egui::Ui,
    section: Section,
    draft: &mut AppConfig,
    width: f32,
    height: f32,
) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(width, height));
            ui.set_max_width(width);
            egui::ScrollArea::vertical()
                .id_salt("settings-content")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let content_w = ui.available_width().min(width);
                    ui.set_max_width(content_w);
                    ui.set_min_width(content_w);
                    paint_section(ui, section, draft);
                    ui.add_space(12.0);
                });
        },
    );
}

fn paint_sidebar(ui: &mut egui::Ui, section: &mut Section, width: f32, height: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::top_down(Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(width, height));
            ui.set_max_width(width);
            ui.add_space(4.0);
            ui.label(RichText::new("Settings").strong().size(18.0));
            ui.add_space(10.0);
            for item in Section::ALL {
                nav_item(ui, section, item, width);
                ui.add_space(4.0);
            }
        },
    );
}

fn paint_nav_strip(ui: &mut egui::Ui, section: &mut Section, width: f32) {
    ui.label(RichText::new("Settings").strong().size(18.0));
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(width);
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for item in Section::ALL {
            nav_chip(ui, section, item);
        }
    });
}

fn nav_item(ui: &mut egui::Ui, section: &mut Section, item: Section, width: f32) {
    let selected = *section == item;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, NAV_H), Sense::click());
    paint_nav_fill(ui, rect, selected, response.hovered());
    let color = nav_text_color(ui, selected);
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

fn nav_chip(ui: &mut egui::Ui, section: &mut Section, item: Section) {
    let selected = *section == item;
    let galley = ui.painter().layout_no_wrap(
        item.label().to_owned(),
        FontId::proportional(13.0),
        nav_text_color(ui, selected),
    );
    let size = Vec2::new(galley.size().x + 20.0, NAV_H);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    paint_nav_fill(ui, rect, selected, response.hovered());
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        nav_text_color(ui, selected),
    );
    if response.clicked() {
        *section = item;
    }
}

fn paint_nav_fill(ui: &egui::Ui, rect: egui::Rect, selected: bool, hovered: bool) {
    let fill = if selected {
        ACCENT
    } else if hovered {
        hover_fill(ui)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6.0, fill);
}

fn nav_text_color(ui: &egui::Ui, selected: bool) -> Color32 {
    if selected {
        Color32::WHITE
    } else {
        ui.visuals().text_color()
    }
}

fn paint_section(ui: &mut egui::Ui, section: Section, draft: &mut AppConfig) {
    ui.label(RichText::new(section.heading()).strong().size(18.0));
    ui.add(
        egui::Label::new(
            RichText::new(section.blurb())
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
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
        setting_list(ui, |ui| {
            setting_row(
                ui,
                "Theme",
                Some("ANSI, 256-color, and TrueColor palette for open terminals."),
                |ui| {
                    egui::ComboBox::from_id_salt("theme")
                        .width(control_width(ui))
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
                    paint_slider(
                        ui,
                        &mut draft.font_size,
                        MIN_FONT_SIZE..=MAX_FONT_SIZE,
                        |value| format!("{value:.1} px"),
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
                            .desired_width(control_width(ui)),
                    );
                },
            );
            setting_row(
                ui,
                "Cursor style",
                Some("Shape of the caret in the focused pane."),
                |ui| {
                    egui::ComboBox::from_id_salt("cursor-style")
                        .width(control_width(ui))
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
                    paint_slider(ui, &mut draft.opacity, MIN_OPACITY..=1.0, |value| {
                        format!("{value:.2}")
                    });
                },
            );
        });
    });
}

fn paint_terminal(ui: &mut egui::Ui, draft: &mut AppConfig) {
    card(ui, |ui| {
        setting_list(ui, |ui| {
            let mut scrollback = draft.scrollback_lines as i32;
            setting_row(
                ui,
                "Scrollback lines",
                Some("History buffer length: lines kept above the live screen."),
                |ui| {
                    if paint_slider(ui, &mut scrollback, 0..=MAX_SCROLLBACK as i32, |value| {
                        value.to_string()
                    })
                    .changed()
                    {
                        draft.scrollback_lines = scrollback.max(0) as usize;
                    }
                },
            );
            setting_row(
                ui,
                "Editor command",
                Some(
                    "CLI used for Ctrl+click file links and Open in Editor. Default is cursor. Use code or another editor if you prefer.",
                ),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.editor_command)
                            .hint_text("cursor")
                            .desired_width(control_width(ui)),
                    );
                },
            );
        });
    });
}

fn paint_profiles(ui: &mut egui::Ui, draft: &mut AppConfig) {
    card(ui, |ui| {
        setting_list(ui, |ui| {
            let current_shell = shell_label(&draft.default_shell);
            setting_row(
                ui,
                "Default shell",
                Some("Shell used for new sessions after the next start."),
                |ui| {
                    egui::ComboBox::from_id_salt("default-shell")
                        .width(control_width(ui))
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
                                .desired_width(control_width(ui)),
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
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "Open other detected profiles from New session ({new_session})."
            ))
            .small()
            .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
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
        (
            "Ctrl+C".into(),
            "Copy the terminal selection, or interrupt if nothing is selected",
        ),
        (
            "Ctrl+V".into(),
            "Paste clipboard text into the focused pane",
        ),
        (
            "Ctrl+Shift+V".into(),
            "Paste clipboard text into the focused pane",
        ),
        ("Ctrl+F".into(), "Search the focused pane scrollback"),
        ("F3 / Shift+F3".into(), "Next or previous search match"),
        ("Ctrl+Shift+P".into(), "Open the command palette"),
        (
            "Ctrl+click".into(),
            "Open a URL or file:line link in the configured editor",
        ),
        (
            "Split link".into(),
            "Link a pane to Claude or Cursor and share context",
        ),
        ("Drag split".into(), "Resize panes by dragging the divider"),
        ("Ctrl+Tab".into(), "Next tab"),
        ("Ctrl+Shift+Tab".into(), "Previous tab"),
        ("Ctrl+Shift+D".into(), "Split right — choose a profile"),
        ("Ctrl+Shift+E".into(), "Split down — choose a profile"),
        ("Ctrl+Shift+W".into(), "Close focused pane or tab"),
        ("Ctrl+Shift+Delete".into(), "Close focused pane"),
        ("Alt+Delete".into(), "Close focused pane"),
        ("Detach".into(), "Move the current tab into a new window"),
        (
            "Esc".into(),
            "Close Settings, search, palette, or the profile picker",
        ),
    ];

    let stacked = ui.available_width() < STACK_BELOW;
    ui.data_mut(|data| data.insert_temp(stacked_id(), stacked));
    card(ui, |ui| {
        if stacked {
            for (keys, action) in rows {
                ui.label(RichText::new(keys).monospace().strong());
                ui.add(
                    egui::Label::new(RichText::new(action).color(ui.visuals().weak_text_color()))
                        .wrap(),
                );
                ui.add_space(8.0);
            }
        } else {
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
        }
    });
}

fn paint_footer(ui: &mut egui::Ui, status: Option<&str>, action: &mut SettingsAction, width: f32) {
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.set_max_width(width);
        if ui.button("Save").clicked() {
            *action = SettingsAction::Save;
        }
        if ui.button("Reset to Defaults").clicked() {
            *action = SettingsAction::Reset;
        }
        if ui.button("Close").clicked() {
            *action = SettingsAction::Close;
        }
    });
    ui.add(
        egui::Label::new(
            RichText::new(format!("Saved to {}", config_path().display()))
                .small()
                .color(ui.visuals().weak_text_color()),
        )
        .wrap(),
    );
    if let Some(status) = status {
        ui.add(egui::Label::new(RichText::new(status).small()).wrap());
    }
}

fn card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    ui.set_max_width(width);
    egui::Frame::NONE
        .fill(card_fill(ui))
        .stroke(Stroke::new(1.0, card_stroke(ui)))
        .inner_margin(egui::Margin::symmetric(CARD_PAD_X, 14))
        .outer_margin(egui::Margin::symmetric(0, 0))
        .corner_radius(8.0)
        .show(ui, |ui| {
            let inner = (width - f32::from(CARD_PAD_X) * 2.0 - 2.0).max(80.0);
            ui.set_max_width(inner);
            ui.set_min_width(inner);
            add_contents(ui);
        });
}

fn setting_list(ui: &mut egui::Ui, add_rows: impl FnOnce(&mut egui::Ui)) {
    let stacked = ui.available_width() < STACK_BELOW;
    ui.data_mut(|data| data.insert_temp(stacked_id(), stacked));
    ui.spacing_mut().item_spacing.y = 16.0;
    add_rows(ui);
}

fn stacked_id() -> egui::Id {
    egui::Id::unique("rubby_settings_stacked")
}

fn settings_stacked(ui: &egui::Ui) -> bool {
    ui.data(|data| data.get_temp(stacked_id()).unwrap_or(true))
}

fn setting_row(
    ui: &mut egui::Ui,
    label: &str,
    description: Option<&str>,
    add_control: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    if settings_stacked(ui) {
        ui.vertical(|ui| {
            ui.set_max_width(width);
            paint_setting_label(ui, label, description);
            ui.add_space(6.0);
            add_control(ui);
        });
        return;
    }

    let control_w = CONTROL_W.min(width);
    let gap = 24.0;
    let label_w = (width - control_w - gap).max(140.0);
    ui.horizontal(|ui| {
        ui.set_max_width(width);
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            Vec2::new(label_w, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_width(label_w);
                ui.set_max_width(label_w);
                paint_setting_label(ui, label, description);
            },
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            Vec2::new(control_w, 0.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(control_w);
                ui.set_max_width(control_w);
                add_control(ui);
            },
        );
    });
}

fn paint_slider<Num: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut Num,
    range: std::ops::RangeInclusive<Num>,
    format_value: impl Fn(Num) -> String,
) -> egui::Response {
    let width = control_width(ui);
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.x = 8.0;
            let shown = format_value(*value);
            let badge_w = ui
                .painter()
                .layout_no_wrap(
                    shown.clone(),
                    FontId::monospace(13.0),
                    ui.visuals().text_color(),
                )
                .size()
                .x;
            ui.spacing_mut().slider_width = (width - badge_w - 8.0).max(96.0);
            let response = ui.add(egui::Slider::new(value, range).show_value(false));
            let shown = format_value(*value);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(shown).monospace());
            });
            response
        },
    )
    .inner
}

fn paint_setting_label(ui: &mut egui::Ui, label: &str, description: Option<&str>) {
    ui.label(RichText::new(label).strong());
    if let Some(description) = description {
        ui.add(
            egui::Label::new(
                RichText::new(description)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            )
            .wrap(),
        );
    }
}

fn control_width(ui: &egui::Ui) -> f32 {
    ui.available_width().clamp(120.0, CONTROL_W)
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
