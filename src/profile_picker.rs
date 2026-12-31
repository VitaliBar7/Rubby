//! Tabby-inspired profile picker overlay.

use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Vec2};

use crate::icons::{self, Icon};
use crate::profiles::{IconType, Profile};

const CARD_WIDTH: f32 = 540.0;
const ROW_HEIGHT: f32 = 36.0;
const BG: Color32 = Color32::from_rgb(0x1E, 0x22, 0x2E);
const HEADER_BG: Color32 = Color32::from_rgb(0x22, 0x26, 0x34);
const BORDER: Color32 = Color32::from_rgb(0x33, 0x3A, 0x4D);
const DIVIDER: Color32 = Color32::from_rgb(0x2E, 0x34, 0x46);
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x92, 0xA5);
const PATH: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);
const SELECTED: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);
const PILL: Color32 = Color32::from_rgb(0x35, 0x93, 0x7A);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplitTarget {
    #[default]
    NewTab,
    SplitRight {
        target_pane_id: u64,
    },
    SplitDown {
        target_pane_id: u64,
    },
}

impl SplitTarget {
    fn hint(self) -> &'static str {
        match self {
            Self::NewTab => "Select profile or enter an address",
            Self::SplitRight { .. } => "Split right — select a profile",
            Self::SplitDown { .. } => "Split down — select a profile",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::NewTab => "Built-in",
            Self::SplitRight { .. } => "Split right",
            Self::SplitDown { .. } => "Split down",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerAction {
    None,
    Close,
    Launch(Profile),
}

pub struct PickerState {
    pub query: String,
    pub selected: usize,
    pub request_focus: bool,
    pub target: SplitTarget,
    pub anchor: Option<Rect>,
    pub ignore_dim_close: bool,
}

impl PickerState {
    pub fn new() -> Self {
        Self::for_target(SplitTarget::NewTab, None)
    }

    pub fn for_target(target: SplitTarget, anchor: Option<Rect>) -> Self {
        Self {
            query: String::new(),
            selected: 0,
            request_focus: true,
            target,
            anchor,
            ignore_dim_close: true,
        }
    }
}

pub fn show(ui: &mut egui::Ui, state: &mut PickerState, profiles: &[Profile]) -> PickerAction {
    let filtered: Vec<&Profile> = profiles
        .iter()
        .filter(|profile| profile.matches_query(state.query.trim()))
        .collect();
    if state.selected >= filtered.len() {
        state.selected = filtered.len().saturating_sub(1);
    }

    let mut action = PickerAction::None;
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let layer_id = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("profile-picker"));

    // CentralPanel consumes the root Ui, so its leftover clip rect is empty.
    // Expand it before painting the overlay, otherwise the picker stays invisible
    // while still capturing clicks.
    ui.set_clip_rect(screen);
    ui.set_max_size(screen.size());

    let mut overlay = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("profile-picker-overlay")
            .layer_id(layer_id)
            .max_rect(screen)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    overlay.set_clip_rect(screen);

    let dim = overlay.interact(screen, overlay.scope_id().with("dim"), Sense::click());
    overlay
        .painter()
        .rect_filled(screen, 0.0, Color32::from_black_alpha(140));
    if dim.clicked() && !state.ignore_dim_close {
        action = PickerAction::Close;
    }

    let card_height = card_height(filtered.len());
    let card_pos = picker_pos(screen, state.anchor, card_height);
    let card_rect = Rect::from_min_size(card_pos, Vec2::new(CARD_WIDTH, card_height));
    overlay.interact(card_rect, overlay.scope_id().with("card"), Sense::click());

    let mut card_ui = overlay.new_child(
        egui::UiBuilder::new()
            .id_salt("profile-picker-card")
            .layer_id(layer_id)
            .max_rect(card_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    card_ui.set_clip_rect(screen);
    card_ui.set_width(CARD_WIDTH);
    let frame = egui::Frame::NONE
        .fill(BG)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(10.0)
        .inner_margin(0.0);
    frame.show(&mut card_ui, |ui| {
        ui.set_width(CARD_WIDTH);
        draw_search(ui, state);
        ui.painter().hline(
            ui.max_rect().x_range(),
            ui.cursor().top(),
            Stroke::new(1.0, DIVIDER),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(
                egui::RichText::new(state.target.heading())
                    .strong()
                    .color(Color32::WHITE)
                    .size(14.0),
            );
        });
        ui.add_space(6.0);

        if filtered.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(egui::RichText::new("No matching profiles").color(MUTED));
            });
            ui.add_space(12.0);
        } else {
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (index, profile) in filtered.iter().enumerate() {
                        if draw_row(ui, profile, index == state.selected) {
                            action = PickerAction::Launch((*profile).clone());
                        }
                    }
                });
            ui.add_space(8.0);
        }
    });

    if action == PickerAction::None {
        action = handle_keys(&ctx, state, &filtered);
    }
    if !ctx.input(|input| input.pointer.any_down()) {
        state.ignore_dim_close = false;
    }
    action
}

fn picker_pos(screen: Rect, anchor: Option<Rect>, card_height: f32) -> Pos2 {
    let mut x = screen.center().x - CARD_WIDTH * 0.5;
    let mut y = (screen.center().y - card_height * 0.5).max(screen.top() + 24.0);
    if let Some(anchor) = anchor {
        x = anchor.center().x - CARD_WIDTH * 0.5;
        y = anchor.center().y - card_height * 0.5;
    }
    let max_x = (screen.right() - CARD_WIDTH - 12.0).max(screen.left() + 12.0);
    let max_y = (screen.bottom() - card_height - 12.0).max(screen.top() + 12.0);
    Pos2::new(
        x.clamp(screen.left() + 12.0, max_x),
        y.clamp(screen.top() + 12.0, max_y),
    )
}

fn card_height(rows: usize) -> f32 {
    let list = if rows == 0 {
        48.0
    } else {
        (rows as f32 * ROW_HEIGHT).min(320.0)
    };
    52.0 + 28.0 + list + 16.0
}

fn draw_search(ui: &mut egui::Ui, state: &mut PickerState) {
    let header = Rect::from_min_size(ui.cursor().min, Vec2::new(CARD_WIDTH, 48.0));
    ui.painter().rect_filled(
        header,
        egui::CornerRadius {
            nw: 10,
            ne: 10,
            sw: 0,
            se: 0,
        },
        HEADER_BG,
    );
    let inner = ui
        .allocate_ui_with_layout(
            Vec2::new(CARD_WIDTH, 48.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(14.0);
                let edit = egui::TextEdit::singleline(&mut state.query)
                    .hint_text(egui::RichText::new(state.target.hint()).color(MUTED))
                    .desired_width(CARD_WIDTH - 28.0)
                    .frame(egui::Frame::NONE)
                    .text_color(Color32::WHITE)
                    .font(FontId::proportional(15.0));
                ui.add(edit)
            },
        )
        .inner;
    if state.request_focus {
        inner.request_focus();
        state.request_focus = false;
    }
    if inner.changed() {
        state.selected = 0;
    }
}

fn draw_row(ui: &mut egui::Ui, profile: &Profile, selected: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(CARD_WIDTH, ROW_HEIGHT), Sense::click());
    let row = rect.shrink2(Vec2::new(10.0, 3.0));
    if selected {
        ui.painter().rect_filled(row, 6.0, SELECTED);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(row, 6.0, Color32::from_rgb(0x27, 0x2C, 0x3B));
    }

    let icon_rect = Rect::from_center_size(
        Pos2::new(row.left() + 18.0, row.center().y),
        Vec2::splat(18.0),
    );
    let icon_color = if selected {
        Color32::WHITE
    } else if response.hovered() {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgb(0xd4, 0xd4, 0xd8)
    };
    icons::paint(ui, icon_rect, profile_icon(profile.icon_type), icon_color);

    let name_color = Color32::WHITE;
    let path_color = if selected {
        Color32::from_rgb(0xD7, 0xF3, 0xEA)
    } else {
        PATH
    };
    let name_pos = Pos2::new(row.left() + 36.0, row.center().y);
    let name_font = FontId::proportional(14.0);
    let name_rect = ui.painter().text(
        name_pos,
        Align2::LEFT_CENTER,
        &profile.name,
        name_font.clone(),
        name_color,
    );
    ui.painter().text(
        name_pos + Vec2::new(0.45, 0.0),
        Align2::LEFT_CENTER,
        &profile.name,
        name_font,
        name_color,
    );
    let label = profile.command_label();
    if !label.is_empty() {
        let path_right = if selected {
            row.right() - 80.0
        } else {
            row.right() - 8.0
        };
        let path_clip = Rect::from_min_max(
            Pos2::new(name_rect.right() + 8.0, row.top()),
            Pos2::new(path_right, row.bottom()),
        );
        ui.painter().with_clip_rect(path_clip).text(
            Pos2::new(name_rect.right() + 10.0, row.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.0),
            path_color,
        );
    }

    if selected {
        let pill = Rect::from_center_size(
            Pos2::new(row.right() - 42.0, row.center().y),
            Vec2::new(68.0, 18.0),
        );
        ui.painter().rect_filled(pill, 9.0, PILL);
        let badge_font = FontId::proportional(10.0);
        ui.painter().text(
            pill.center(),
            Align2::CENTER_CENTER,
            "ENTER →",
            badge_font.clone(),
            Color32::WHITE,
        );
        ui.painter().text(
            pill.center() + Vec2::new(0.4, 0.0),
            Align2::CENTER_CENTER,
            "ENTER →",
            badge_font,
            Color32::WHITE,
        );
    }

    response.clicked()
}

fn handle_keys(
    ctx: &egui::Context,
    state: &mut PickerState,
    filtered: &[&Profile],
) -> PickerAction {
    let mut action = PickerAction::None;
    ctx.input(|input| {
        if input.key_pressed(Key::Escape) {
            action = PickerAction::Close;
        } else if input.key_pressed(Key::ArrowDown) && !filtered.is_empty() {
            state.selected = (state.selected + 1) % filtered.len();
        } else if input.key_pressed(Key::ArrowUp) && !filtered.is_empty() {
            state.selected = if state.selected == 0 {
                filtered.len() - 1
            } else {
                state.selected - 1
            };
        } else if input.key_pressed(Key::Enter)
            && let Some(profile) = filtered.get(state.selected)
        {
            action = PickerAction::Launch((*profile).clone());
        }
    });
    action
}

fn profile_icon(icon: IconType) -> Icon {
    match icon {
        IconType::PowerShell => Icon::SquareTerminal,
        IconType::Cmd => Icon::Terminal,
        IconType::GitBash => Icon::GitBranch,
        IconType::Wsl => Icon::Terminal,
        IconType::VisualStudio => Icon::Code,
        IconType::Serial => Icon::Usb,
        #[cfg(not(windows))]
        IconType::UnixShell => Icon::Terminal,
        IconType::Ssh => Icon::Server,
    }
}
