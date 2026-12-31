//! Compact scrollback search bar for the focused pane.

use eframe::egui::{self, Color32, FontId, Key, Pos2, Rect, Stroke, Vec2};

use crate::bidi::RowMap;
use crate::terminal::SearchMatch;

const BAR_H: f32 = 28.0;
const BAR_W: f32 = 340.0;
const BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x22);
const BORDER: Color32 = Color32::from_rgb(0x2E, 0x34, 0x46);
const MUTED: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);

#[derive(Clone, Debug, Default)]
pub struct SearchState {
    pub open: bool,
    pub pane_id: u64,
    pub query: String,
    pub focus: bool,
    pub matches: Vec<SearchMatch>,
    pub current: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchAction {
    None,
    QueryChanged,
    Next,
    Prev,
    Close,
}

impl SearchState {
    pub fn open_for(&mut self, pane_id: u64) {
        self.open = true;
        self.pane_id = pane_id;
        self.focus = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.focus = false;
    }

    pub fn match_label(&self) -> String {
        if self.query.trim().is_empty() {
            "0/0".into()
        } else if self.matches.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.current + 1, self.matches.len())
        }
    }

    pub fn current_match(&self) -> Option<SearchMatch> {
        self.matches.get(self.current).copied()
    }
}

pub fn show(ui: &mut egui::Ui, pane_rect: Rect, state: &mut SearchState) -> SearchAction {
    if !state.open {
        return SearchAction::None;
    }

    let width = BAR_W.min((pane_rect.width() - 16.0).max(180.0));
    let rect = Rect::from_min_size(
        Pos2::new(pane_rect.right() - width - 8.0, pane_rect.top() + 24.0),
        Vec2::new(width, BAR_H),
    );
    ui.painter().rect_filled(rect, 4.0, BG);
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );

    let mut action = SearchAction::None;
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(6.0, 3.0))),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .id(egui::Id::unique("pane-scrollback-search"))
                        .desired_width((width - 132.0).max(72.0))
                        .hint_text("Find")
                        .font(FontId::proportional(13.0)),
                );
                if state.focus || (!response.has_focus() && !ui.input(|i| i.pointer.any_down())) {
                    response.request_focus();
                    state.focus = false;
                }
                if response.changed() {
                    action = SearchAction::QueryChanged;
                }
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    action = if ui.input(|i| i.modifiers.shift) {
                        SearchAction::Prev
                    } else {
                        SearchAction::Next
                    };
                }
                ui.label(
                    egui::RichText::new(state.match_label())
                        .size(12.0)
                        .color(MUTED),
                );
                if ui
                    .small_button("↑")
                    .on_hover_text("Previous match")
                    .clicked()
                {
                    action = SearchAction::Prev;
                }
                if ui.small_button("↓").on_hover_text("Next match").clicked() {
                    action = SearchAction::Next;
                }
                if ui.small_button("×").on_hover_text("Close search").clicked() {
                    action = SearchAction::Close;
                }
            });
        },
    );

    action
}

pub fn paint_highlights(
    ui: &egui::Ui,
    pane_rect: Rect,
    cell: Vec2,
    origin: Pos2,
    display_offset: usize,
    matches: &[SearchMatch],
    current: Option<SearchMatch>,
    row_maps: &[RowMap],
) {
    let painter = ui.painter_at(pane_rect);
    for item in matches {
        let is_current = current.is_some_and(|active| active == *item);
        let color = if is_current {
            Color32::from_rgba_unmultiplied(0xF5, 0xB9, 0x4A, 110)
        } else {
            Color32::from_rgba_unmultiplied(0x1F, 0x7A, 0x63, 80)
        };
        let mut line = item.start_line;
        while line <= item.end_line {
            let row = line + display_offset as i32;
            if row >= 0 {
                let start_col = if line == item.start_line {
                    item.start_col
                } else {
                    0
                };
                let end_col = if line == item.end_line {
                    item.end_col
                } else {
                    start_col + 80
                };
                let y = origin.y + row as f32 * cell.y;
                let map = row_maps.get(row as usize);
                for col in start_col..=end_col {
                    let visual_col = map.map(|row_map| row_map.visual_col(col)).unwrap_or(col);
                    let x = origin.x + visual_col as f32 * cell.x;
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell.x, cell.y)),
                        0.0,
                        color,
                    );
                }
            }
            line += 1;
        }
    }
}

pub fn paint_link_underline(
    ui: &egui::Ui,
    pane_rect: Rect,
    cell: Vec2,
    origin: Pos2,
    display_offset: usize,
    cells: &[(i32, usize)],
    row_maps: &[RowMap],
) {
    let painter = ui.painter_at(pane_rect);
    for (line, col) in cells {
        let row = *line + display_offset as i32;
        if row < 0 {
            continue;
        }
        let visual_col = row_maps
            .get(row as usize)
            .map(|map| map.visual_col(*col))
            .unwrap_or(*col);
        let x = origin.x + visual_col as f32 * cell.x;
        let y = origin.y + row as f32 * cell.y + cell.y - 1.5;
        painter.line_segment(
            [Pos2::new(x, y), Pos2::new(x + cell.x, y)],
            Stroke::new(1.0, Color32::from_rgb(0x7E, 0xE0, 0xC6)),
        );
    }
}
