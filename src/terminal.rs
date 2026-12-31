//! Terminal grid and VT parser. Incoming PTY bytes are applied here; keyboard
//! events are encoded back into the byte sequences a PTY expects.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb};

use crate::config::{CursorStyle as ConfigCursorStyle, ThemePreset};

/// Side-channel events produced while parsing VT sequences.
#[derive(Debug, Clone)]
pub enum TerminalNotice {
    Title(String),
    ResetTitle,
    Bell,
    ClipboardStore(String),
}

#[derive(Clone)]
struct EventProxy {
    notices: Sender<TerminalNotice>,
    pty_writes: Sender<Vec<u8>>,
    palette: Arc<Mutex<Palette>>,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => {
                let _ = self.pty_writes.send(text.into_bytes());
            }
            Event::Title(title) => {
                let _ = self.notices.send(TerminalNotice::Title(title));
            }
            Event::ResetTitle => {
                let _ = self.notices.send(TerminalNotice::ResetTitle);
            }
            Event::ClipboardStore(_, text) => {
                let _ = self.notices.send(TerminalNotice::ClipboardStore(text));
            }
            Event::ClipboardLoad(_, formatter) => {
                let text = formatter("");
                let _ = self.pty_writes.send(text.into_bytes());
            }
            Event::ColorRequest(index, formatter) => {
                let rgb = self
                    .palette
                    .lock()
                    .map(|palette| {
                        palette
                            .colors
                            .get(index)
                            .copied()
                            .unwrap_or(Rgb { r: 0, g: 0, b: 0 })
                    })
                    .unwrap_or(Rgb { r: 0, g: 0, b: 0 });
                let _ = self.pty_writes.send(formatter(rgb).into_bytes());
            }
            Event::Bell => {
                let _ = self.notices.send(TerminalNotice::Bell);
            }
            Event::MouseCursorDirty
            | Event::TextAreaSizeRequest(_)
            | Event::CursorBlinkingChange
            | Event::Wakeup
            | Event::Exit
            | Event::ChildExit(_) => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TermSize {
    pub cols: usize,
    pub rows: usize,
}

impl TermSize {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.max(2),
            rows: rows.max(1),
        }
    }
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Logical keys the terminal encoder understands. Mapped from the UI layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKey {
    Escape,
    Enter,
    Tab,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    F(u8),
    Char(char),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

pub struct Terminal {
    term: Term<EventProxy>,
    parser: Processor,
    size: TermSize,
    notices: Receiver<TerminalNotice>,
    pty_writes: Receiver<Vec<u8>>,
    palette: Arc<Mutex<Palette>>,
    scrollback: usize,
    cursor_style: ConfigCursorStyle,
}

impl Terminal {
    pub fn new(
        cols: usize,
        rows: usize,
        scrollback: usize,
        cursor_style: ConfigCursorStyle,
        theme: ThemePreset,
    ) -> Self {
        let size = TermSize::new(cols, rows);
        let (notice_tx, notices) = mpsc::channel();
        let (pty_tx, pty_writes) = mpsc::channel();
        let palette = Arc::new(Mutex::new(Palette::for_theme(theme)));
        let proxy = EventProxy {
            notices: notice_tx,
            pty_writes: pty_tx,
            palette: Arc::clone(&palette),
        };
        let config = Config {
            scrolling_history: scrollback,
            default_cursor_style: alacritty_cursor(cursor_style),
            ..Config::default()
        };
        let term = Term::new(config, &size, proxy);

        Self {
            term,
            parser: Processor::new(),
            size,
            notices,
            pty_writes,
            palette,
            scrollback,
            cursor_style,
        }
    }

    pub fn set_theme(&mut self, theme: ThemePreset) {
        if let Ok(mut palette) = self.palette.lock() {
            *palette = Palette::for_theme(theme);
        }
    }

    pub fn set_scrollback(&mut self, lines: usize) {
        if self.scrollback == lines {
            return;
        }
        self.scrollback = lines;
        self.term.set_options(Config {
            scrolling_history: lines,
            default_cursor_style: alacritty_cursor(self.cursor_style),
            ..Config::default()
        });
    }

    pub fn set_cursor_style(&mut self, style: ConfigCursorStyle) {
        if self.cursor_style == style {
            return;
        }
        self.cursor_style = style;
        self.term.set_options(Config {
            scrolling_history: self.scrollback,
            default_cursor_style: alacritty_cursor(style),
            ..Config::default()
        });
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Feed PTY output through the VT parser. Returns bytes the terminal wants
    /// written back (DSR replies, color queries, and similar).
    pub fn process(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.advance(&mut self.term, bytes);
        self.take_pty_writes()
    }

    pub fn take_pty_writes(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(chunk) = self.pty_writes.try_recv() {
            out.extend(chunk);
        }
        out
    }

    pub fn take_notices(&mut self) -> Vec<TerminalNotice> {
        let mut notices = Vec::new();
        while let Ok(notice) = self.notices.try_recv() {
            notices.push(notice);
        }
        notices
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let size = TermSize::new(cols, rows);
        if size.cols == self.size.cols && size.rows == self.size.rows {
            return;
        }
        self.size = size;
        self.term.resize(size);
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.term.scroll_display(scroll);
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn reveal_line(&mut self, line: i32) {
        let history = self.term.history_size() as i32;
        let rows = self.size.rows as i32;
        let offset = self.display_offset() as i32;
        let view_top = -offset;
        let view_bottom = view_top + rows - 1;
        if line >= view_top && line <= view_bottom {
            return;
        }
        let target = (-line + rows / 3).clamp(0, history);
        let delta = target - offset;
        if delta != 0 {
            self.scroll(Scroll::Delta(delta));
        }
    }

    pub fn visual_lines(&self) -> Vec<GridTextLine> {
        extract_visual_lines(&self.term)
    }

    pub fn logical_lines(&self) -> Vec<LogicalLine> {
        join_wrapped_lines(&self.visual_lines())
    }

    pub fn find_matches(&self, query: &str) -> Vec<SearchMatch> {
        find_text_matches(&self.logical_lines(), query)
    }

    pub fn scrollback_text(&self) -> String {
        lines_to_text(&self.visual_lines(), None)
    }

    pub fn tail_text(&self, count: usize) -> String {
        lines_to_text(&self.visual_lines(), Some(count.max(1)))
    }

    pub fn link_at(&self, col: usize, row: usize) -> Option<LinkHit> {
        let offset = self.display_offset() as i32;
        let line = row as i32 - offset;
        crate::links::link_at_grid(&self.visible_logical_lines(), line, col)
    }

    fn visible_logical_lines(&self) -> Vec<LogicalLine> {
        let offset = self.display_offset() as i32;
        let rows = self.size.rows as i32;
        let grid = self.term.grid();
        let cols = grid.columns();
        let grid_top = grid.topmost_line().0;
        let grid_bottom = grid.bottommost_line().0;
        let mut top = (-offset).clamp(grid_top, grid_bottom);
        let mut bottom = (top + rows - 1).clamp(grid_top, grid_bottom);
        while top > grid_top {
            let prev = &grid[Line(top - 1)];
            if cols > 0 && prev[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                top -= 1;
            } else {
                break;
            }
        }
        while bottom < grid_bottom {
            let row = &grid[Line(bottom)];
            if cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                bottom += 1;
            } else {
                break;
            }
        }
        join_wrapped_lines(&extract_visual_lines_between(&self.term, top, bottom))
    }

    pub fn has_selection(&self) -> bool {
        self.term
            .selection_to_string()
            .is_some_and(|text| !text.is_empty())
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn begin_selection(&mut self, col: usize, row: usize, right_half: bool) {
        let point = self.viewport_point(col, row);
        let side = if right_half { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(SelectionType::Simple, point, side));
    }

    pub fn update_selection(&mut self, col: usize, row: usize, right_half: bool) {
        let point = self.viewport_point(col, row);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
        } else {
            self.begin_selection(col, row, right_half);
        }
    }

    fn viewport_point(&self, col: usize, row: usize) -> Point {
        let cols = self.size.cols.max(1);
        let rows = self.size.rows.max(1);
        let col = col.min(cols - 1);
        let row = row.min(rows - 1);
        let offset = self.term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col))
    }

    pub fn encode_text(&self, text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            let mut out = b"\x1b[200~".to_vec();
            out.extend(normalized.as_bytes());
            out.extend(b"\x1b[201~");
            out
        } else {
            normalized.into_bytes()
        }
    }

    pub fn encode_key(&self, key: TerminalKey, mods: KeyModifiers) -> Option<Vec<u8>> {
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        let encoded = match key {
            TerminalKey::Escape => vec![0x1b],
            TerminalKey::Enter => vec![b'\r'],
            TerminalKey::Tab if mods.shift => b"\x1b[Z".to_vec(),
            TerminalKey::Tab => vec![b'\t'],
            TerminalKey::Backspace if mods.ctrl => vec![0x08],
            TerminalKey::Backspace => vec![0x7f],
            TerminalKey::Insert => csi_tilde(2, mods),
            TerminalKey::Delete => csi_tilde(3, mods),
            TerminalKey::PageUp => csi_tilde(5, mods),
            TerminalKey::PageDown => csi_tilde(6, mods),
            TerminalKey::Home => cursor_key(b'H', app_cursor, mods),
            TerminalKey::End => cursor_key(b'F', app_cursor, mods),
            TerminalKey::ArrowUp => cursor_key(b'A', app_cursor, mods),
            TerminalKey::ArrowDown => cursor_key(b'B', app_cursor, mods),
            TerminalKey::ArrowRight => cursor_key(b'C', app_cursor, mods),
            TerminalKey::ArrowLeft => cursor_key(b'D', app_cursor, mods),
            TerminalKey::F(n) => function_key(n, mods)?,
            TerminalKey::Char(ch) => encode_char(ch, mods)?,
        };
        Some(encoded)
    }

    pub fn visible_row_maps(&self) -> Vec<crate::bidi::RowMap> {
        (0..self.size.rows)
            .map(|row| crate::bidi::RowMap::for_cells(&self.visible_row_cells(row)))
            .collect()
    }

    /// Snapshot of visible cells for the renderer. Cheap enough for Phase 1.
    pub fn visible_row_cells(&self, row: usize) -> Vec<CellSnapshot> {
        let cols = self.size.cols;
        let mut cells = vec![CellSnapshot::blank(); cols];
        if row >= self.size.rows {
            return cells;
        }
        let content = self.term.renderable_content();
        for indexed in content.display_iter {
            let Some(point) = point_to_viewport(content.display_offset, indexed.point) else {
                continue;
            };
            if point.line == row && point.column.0 < cols {
                cells[point.column.0] = CellSnapshot::from_cell(indexed.cell);
            }
        }
        cells
    }

    /// Snapshot of visible cells for the renderer. Cheap enough for Phase 1.
    pub fn snapshot(&self) -> TerminalSnapshot {
        let content = self.term.renderable_content();
        let cols = self.size.cols;
        let rows = self.size.rows;
        let mut cells = vec![CellSnapshot::blank(); cols * rows];

        for indexed in content.display_iter {
            let Some(point) = point_to_viewport(content.display_offset, indexed.point) else {
                continue;
            };
            if point.line >= rows || point.column.0 >= cols {
                continue;
            }
            cells[point.line * cols + point.column.0] = CellSnapshot::from_cell(indexed.cell);
        }

        if let Some(selection) = content.selection {
            for row in 0..rows {
                for col in 0..cols {
                    let point = Point::new(
                        Line(row as i32 - content.display_offset as i32),
                        Column(col),
                    );
                    if selection.contains(point) {
                        cells[row * cols + col].selected = true;
                    }
                }
            }
        }

        let cursor =
            point_to_viewport(content.display_offset, content.cursor.point).and_then(|point| {
                if point.line < rows && point.column.0 < cols {
                    Some(CursorSnapshot {
                        col: point.column.0,
                        row: point.line,
                    })
                } else {
                    None
                }
            });

        let mut palette = self
            .palette
            .lock()
            .map(|palette| palette.clone())
            .unwrap_or_else(|_| Palette::for_theme(ThemePreset::Dark));
        for i in 0..palette.colors.len() {
            if let Some(rgb) = content.colors[i] {
                palette.colors[i] = rgb;
            }
        }

        TerminalSnapshot {
            cols,
            rows,
            cells,
            cursor,
            show_cursor: content.mode.contains(TermMode::SHOW_CURSOR),
            palette,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CellSnapshot {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub zerowidth: Vec<char>,
    pub selected: bool,
}

impl CellSnapshot {
    fn blank() -> Self {
        Self {
            ch: ' ',
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            zerowidth: Vec::new(),
            selected: false,
        }
    }

    fn from_cell(cell: &Cell) -> Self {
        Self {
            ch: cell.c,
            fg: cell.fg,
            bg: cell.bg,
            flags: cell.flags,
            zerowidth: cell.zerowidth().unwrap_or(&[]).to_vec(),
            selected: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CursorSnapshot {
    pub col: usize,
    pub row: usize,
}

#[derive(Clone, Debug)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<CellSnapshot>,
    pub cursor: Option<CursorSnapshot>,
    pub show_cursor: bool,
    pub palette: Palette,
}

/// Terminal palette: default foreground/background, cursor, selection, and ANSI 0-15.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorTheme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub cursor_text: Rgb,
    pub selection_background: Rgb,
    pub selection_foreground: Rgb,
    pub ansi: [Rgb; 16],
}

impl ColorTheme {
    pub fn from_preset(theme: ThemePreset) -> Self {
        match theme {
            ThemePreset::Dark => Self {
                foreground: rgb(0xd6, 0xd8, 0xde),
                background: rgb(0x10, 0x12, 0x16),
                cursor: rgb(0x7e, 0xe0, 0xc6),
                cursor_text: rgb(0x10, 0x12, 0x16),
                selection_background: rgb(0x1f, 0x7a, 0x63),
                selection_foreground: rgb(0xf4, 0xf7, 0xf6),
                ansi: [
                    rgb(0x1a, 0x1c, 0x22),
                    rgb(0xf4, 0x71, 0x71),
                    rgb(0x4a, 0xde, 0x80),
                    rgb(0xfa, 0xcc, 0x15),
                    rgb(0x60, 0xa5, 0xfa),
                    rgb(0xc0, 0x84, 0xfc),
                    rgb(0x22, 0xd3, 0xee),
                    rgb(0xd6, 0xd8, 0xde),
                    rgb(0x6b, 0x72, 0x80),
                    rgb(0xfb, 0x71, 0x85),
                    rgb(0x86, 0xef, 0xac),
                    rgb(0xfd, 0xe0, 0x47),
                    rgb(0x93, 0xc5, 0xfd),
                    rgb(0xd8, 0xb4, 0xfe),
                    rgb(0x67, 0xe8, 0xf9),
                    rgb(0xfa, 0xfa, 0xfa),
                ],
            },
            ThemePreset::CatppuccinMocha => Self {
                foreground: rgb(0xcd, 0xd6, 0xf4),
                background: rgb(0x1e, 0x1e, 0x2e),
                cursor: rgb(0xf5, 0xe0, 0xdc),
                cursor_text: rgb(0x1e, 0x1e, 0x2e),
                selection_background: rgb(0x58, 0x5b, 0x70),
                selection_foreground: rgb(0xcd, 0xd6, 0xf4),
                ansi: [
                    rgb(0x45, 0x47, 0x5a),
                    rgb(0xf3, 0x8b, 0xa8),
                    rgb(0xa6, 0xe3, 0xa1),
                    rgb(0xf9, 0xe2, 0xaf),
                    rgb(0x89, 0xb4, 0xfa),
                    rgb(0xf5, 0xc2, 0xe7),
                    rgb(0x94, 0xe2, 0xd5),
                    rgb(0xba, 0xc2, 0xde),
                    rgb(0x58, 0x5b, 0x70),
                    rgb(0xf3, 0x8b, 0xa8),
                    rgb(0xa6, 0xe3, 0xa1),
                    rgb(0xf9, 0xe2, 0xaf),
                    rgb(0x89, 0xb4, 0xfa),
                    rgb(0xf5, 0xc2, 0xe7),
                    rgb(0x94, 0xe2, 0xd5),
                    rgb(0xa6, 0xad, 0xc8),
                ],
            },
            ThemePreset::TokyoNight => Self {
                foreground: rgb(0xc0, 0xca, 0xf5),
                background: rgb(0x1a, 0x1b, 0x26),
                cursor: rgb(0xc0, 0xca, 0xf5),
                cursor_text: rgb(0x1a, 0x1b, 0x26),
                selection_background: rgb(0x33, 0x46, 0x7c),
                selection_foreground: rgb(0xc0, 0xca, 0xf5),
                ansi: [
                    rgb(0x15, 0x16, 0x1e),
                    rgb(0xf7, 0x76, 0x8e),
                    rgb(0x9e, 0xce, 0x6a),
                    rgb(0xe0, 0xaf, 0x68),
                    rgb(0x7a, 0xa2, 0xf7),
                    rgb(0xbb, 0x9a, 0xf7),
                    rgb(0x7d, 0xcf, 0xff),
                    rgb(0xa9, 0xb1, 0xd6),
                    rgb(0x41, 0x48, 0x68),
                    rgb(0xf7, 0x76, 0x8e),
                    rgb(0x9e, 0xce, 0x6a),
                    rgb(0xe0, 0xaf, 0x68),
                    rgb(0x7a, 0xa2, 0xf7),
                    rgb(0xbb, 0x9a, 0xf7),
                    rgb(0x7d, 0xcf, 0xff),
                    rgb(0xc0, 0xca, 0xf5),
                ],
            },
            ThemePreset::Dracula => Self {
                foreground: rgb(0xf8, 0xf8, 0xf2),
                background: rgb(0x28, 0x2a, 0x36),
                cursor: rgb(0xf8, 0xf8, 0xf2),
                cursor_text: rgb(0x28, 0x2a, 0x36),
                selection_background: rgb(0x44, 0x47, 0x5a),
                selection_foreground: rgb(0xf8, 0xf8, 0xf2),
                ansi: [
                    rgb(0x21, 0x22, 0x2c),
                    rgb(0xff, 0x55, 0x55),
                    rgb(0x50, 0xfa, 0x7b),
                    rgb(0xf1, 0xfa, 0x8c),
                    rgb(0xbd, 0x93, 0xf9),
                    rgb(0xff, 0x79, 0xc6),
                    rgb(0x8b, 0xe9, 0xfd),
                    rgb(0xf8, 0xf8, 0xf2),
                    rgb(0x62, 0x72, 0xa4),
                    rgb(0xff, 0x6e, 0x6e),
                    rgb(0x69, 0xff, 0x94),
                    rgb(0xff, 0xff, 0xa5),
                    rgb(0xd6, 0xac, 0xff),
                    rgb(0xff, 0x92, 0xdf),
                    rgb(0xa4, 0xff, 0xff),
                    rgb(0xff, 0xff, 0xff),
                ],
            },
            ThemePreset::OneDark => Self {
                foreground: rgb(0xab, 0xb2, 0xbf),
                background: rgb(0x28, 0x2c, 0x34),
                cursor: rgb(0x52, 0x8b, 0xff),
                cursor_text: rgb(0x28, 0x2c, 0x34),
                selection_background: rgb(0x3e, 0x44, 0x51),
                selection_foreground: rgb(0xab, 0xb2, 0xbf),
                ansi: [
                    rgb(0x28, 0x2c, 0x34),
                    rgb(0xe0, 0x6c, 0x75),
                    rgb(0x98, 0xc3, 0x79),
                    rgb(0xe5, 0xc0, 0x7b),
                    rgb(0x61, 0xaf, 0xef),
                    rgb(0xc6, 0x78, 0xdd),
                    rgb(0x56, 0xb6, 0xc2),
                    rgb(0xab, 0xb2, 0xbf),
                    rgb(0x5c, 0x63, 0x70),
                    rgb(0xe0, 0x6c, 0x75),
                    rgb(0x98, 0xc3, 0x79),
                    rgb(0xe5, 0xc0, 0x7b),
                    rgb(0x61, 0xaf, 0xef),
                    rgb(0xc6, 0x78, 0xdd),
                    rgb(0x56, 0xb6, 0xc2),
                    rgb(0xff, 0xff, 0xff),
                ],
            },
            ThemePreset::Light => Self {
                foreground: rgb(0x38, 0x3a, 0x42),
                background: rgb(0xfa, 0xfa, 0xfa),
                cursor: rgb(0x38, 0x3a, 0x42),
                cursor_text: rgb(0xfa, 0xfa, 0xfa),
                selection_background: rgb(0xbf, 0xd7, 0xff),
                selection_foreground: rgb(0x38, 0x3a, 0x42),
                ansi: [
                    rgb(0x38, 0x3a, 0x42),
                    rgb(0xe4, 0x56, 0x49),
                    rgb(0x50, 0xa1, 0x4f),
                    rgb(0xc1, 0x84, 0x01),
                    rgb(0x01, 0x84, 0xbc),
                    rgb(0xa6, 0x26, 0xa4),
                    rgb(0x09, 0x97, 0xb3),
                    rgb(0xfa, 0xfa, 0xfa),
                    rgb(0x4f, 0x52, 0x5e),
                    rgb(0xe4, 0x56, 0x49),
                    rgb(0x50, 0xa1, 0x4f),
                    rgb(0xc1, 0x84, 0x01),
                    rgb(0x40, 0x78, 0xf2),
                    rgb(0xa6, 0x26, 0xa4),
                    rgb(0x09, 0x97, 0xb3),
                    rgb(0xff, 0xff, 0xff),
                ],
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub colors: [Rgb; 269],
    pub selection_background: Rgb,
    pub selection_foreground: Rgb,
    pub cursor_text: Rgb,
}

impl Palette {
    pub fn for_theme(theme: ThemePreset) -> Self {
        Self::from_color_theme(ColorTheme::from_preset(theme))
    }

    pub fn from_color_theme(theme: ColorTheme) -> Self {
        let mut colors = [Rgb { r: 0, g: 0, b: 0 }; 269];
        for (i, slot) in colors.iter_mut().enumerate() {
            *slot = theme_rgb(i, &theme);
        }
        Self {
            colors,
            selection_background: theme.selection_background,
            selection_foreground: theme.selection_foreground,
            cursor_text: theme.cursor_text,
        }
    }

    pub fn resolve(&self, color: Color, bold: bool, dim: bool) -> Rgb {
        let mut rgb = match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(index) => {
                let index = if bold && index < 8 { index + 8 } else { index };
                self.colors[index as usize]
            }
            Color::Named(named) => {
                let named = if bold {
                    named.to_bright()
                } else if dim {
                    named.to_dim()
                } else {
                    named
                };
                self.colors[named as usize]
            }
        };
        if dim && !matches!(color, Color::Named(_)) {
            rgb = dim_rgb(rgb);
        }
        rgb
    }

    pub fn foreground(&self) -> Rgb {
        self.colors[NamedColor::Foreground as usize]
    }

    pub fn background(&self) -> Rgb {
        self.colors[NamedColor::Background as usize]
    }

    pub fn cursor(&self) -> Rgb {
        self.colors[NamedColor::Cursor as usize]
    }
}

fn encode_char(ch: char, mods: KeyModifiers) -> Option<Vec<u8>> {
    if mods.ctrl {
        let ctrl = match ch {
            ' ' | '@' | '2' => 0x00,
            'a'..='z' => (ch as u8) - b'a' + 1,
            'A'..='Z' => (ch as u8) - b'A' + 1,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '7' | '/' => 0x1f,
            '8' | '?' => 0x7f,
            _ => return None,
        };
        let mut out = Vec::new();
        if mods.alt {
            out.push(0x1b);
        }
        out.push(ctrl);
        return Some(out);
    }

    if mods.alt {
        let mut out = vec![0x1b];
        let mut buf = [0u8; 4];
        out.extend(ch.encode_utf8(&mut buf).as_bytes());
        return Some(out);
    }

    None
}

fn cursor_key(code: u8, app_cursor: bool, mods: KeyModifiers) -> Vec<u8> {
    if mods.ctrl || mods.alt || mods.shift {
        let modifier = modifier_param(mods);
        format!("\x1b[1;{modifier}{}", code as char).into_bytes()
    } else if app_cursor {
        vec![0x1b, b'O', code]
    } else {
        vec![0x1b, b'[', code]
    }
}

fn csi_tilde(code: u8, mods: KeyModifiers) -> Vec<u8> {
    if mods.ctrl || mods.alt || mods.shift {
        format!("\x1b[{code};{}~", modifier_param(mods)).into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

fn function_key(n: u8, mods: KeyModifiers) -> Option<Vec<u8>> {
    let unmodified = match n {
        1 => b"\x1bOP".as_slice(),
        2 => b"\x1bOQ".as_slice(),
        3 => b"\x1bOR".as_slice(),
        4 => b"\x1bOS".as_slice(),
        5 => b"\x1b[15~".as_slice(),
        6 => b"\x1b[17~".as_slice(),
        7 => b"\x1b[18~".as_slice(),
        8 => b"\x1b[19~".as_slice(),
        9 => b"\x1b[20~".as_slice(),
        10 => b"\x1b[21~".as_slice(),
        11 => b"\x1b[23~".as_slice(),
        12 => b"\x1b[24~".as_slice(),
        _ => return None,
    };

    if !(mods.ctrl || mods.alt || mods.shift) {
        return Some(unmodified.to_vec());
    }

    let modifier = modifier_param(mods);
    let encoded = match n {
        1 => format!("\x1b[1;{modifier}P"),
        2 => format!("\x1b[1;{modifier}Q"),
        3 => format!("\x1b[1;{modifier}R"),
        4 => format!("\x1b[1;{modifier}S"),
        5 => format!("\x1b[15;{modifier}~"),
        6 => format!("\x1b[17;{modifier}~"),
        7 => format!("\x1b[18;{modifier}~"),
        8 => format!("\x1b[19;{modifier}~"),
        9 => format!("\x1b[20;{modifier}~"),
        10 => format!("\x1b[21;{modifier}~"),
        11 => format!("\x1b[23;{modifier}~"),
        12 => format!("\x1b[24;{modifier}~"),
        _ => return None,
    };
    Some(encoded.into_bytes())
}

fn modifier_param(mods: KeyModifiers) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl)
}

fn alacritty_cursor(style: ConfigCursorStyle) -> CursorStyle {
    CursorStyle {
        shape: match style {
            ConfigCursorStyle::Block => CursorShape::Block,
            ConfigCursorStyle::Underline => CursorShape::Underline,
            ConfigCursorStyle::Beam => CursorShape::Beam,
        },
        blinking: false,
    }
}

fn theme_rgb(index: usize, theme: &ColorTheme) -> Rgb {
    match index {
        0..=15 => theme.ansi[index],
        16..=231 => {
            let i = index - 16;
            let r = i / 36;
            let g = (i % 36) / 6;
            let b = i % 6;
            let conv = |v: usize| if v == 0 { 0 } else { (55 + 40 * v) as u8 };
            Rgb {
                r: conv(r),
                g: conv(g),
                b: conv(b),
            }
        }
        232..=255 => {
            let v = (8 + 10 * (index - 232)) as u8;
            Rgb { r: v, g: v, b: v }
        }
        256 => theme.foreground,
        257 => theme.background,
        258 => theme.cursor,
        259..=266 => dim_rgb(theme.ansi[index - 259]),
        267 => theme.foreground,
        268 => dim_rgb(theme.foreground),
        _ => rgb(0, 0, 0),
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

fn dim_rgb(rgb: Rgb) -> Rgb {
    Rgb {
        r: ((rgb.r as u16 * 2) / 3) as u8,
        g: ((rgb.g as u16 * 2) / 3) as u8,
        b: ((rgb.b as u16 * 2) / 3) as u8,
    }
}

#[derive(Clone, Debug)]
pub struct GridTextLine {
    pub line: i32,
    pub text: String,
    pub cols: Vec<usize>,
    pub wrapped: bool,
}

#[derive(Clone, Debug)]
pub struct LogicalLine {
    pub text: String,
    pub cells: Vec<(i32, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub start_line: i32,
    pub start_col: usize,
    pub end_line: i32,
    pub end_col: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectedLink {
    Url(String),
    File {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
}

#[derive(Clone, Debug)]
pub struct LinkHit {
    pub link: DetectedLink,
    pub cells: Vec<(i32, usize)>,
}

fn extract_visual_lines(term: &Term<EventProxy>) -> Vec<GridTextLine> {
    let grid = term.grid();
    extract_visual_lines_between(term, grid.topmost_line().0, grid.bottommost_line().0)
}

fn extract_visual_lines_between(term: &Term<EventProxy>, top: i32, bottom: i32) -> Vec<GridTextLine> {
    let grid = term.grid();
    let cols = grid.columns();
    let mut lines = Vec::with_capacity((bottom - top + 1).max(0) as usize);
    for line in top..=bottom {
        let row = &grid[Line(line)];
        let mut text = String::new();
        let mut colmap = Vec::new();
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                || cell.flags.contains(Flags::HIDDEN)
            {
                continue;
            }
            text.push(cell.c);
            colmap.push(col);
            if let Some(extra) = cell.zerowidth() {
                for ch in extra {
                    text.push(*ch);
                    colmap.push(col);
                }
            }
        }
        let wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        if !wrapped {
            while text.ends_with(' ') {
                text.pop();
                colmap.pop();
            }
        }
        lines.push(GridTextLine {
            line,
            text,
            cols: colmap,
            wrapped,
        });
    }
    lines
}

fn join_wrapped_lines(lines: &[GridTextLine]) -> Vec<LogicalLine> {
    let mut logical = Vec::new();
    let mut current = LogicalLine {
        text: String::new(),
        cells: Vec::new(),
    };
    for line in lines {
        for (index, ch) in line.text.chars().enumerate() {
            current.text.push(ch);
            current.cells.push((line.line, line.cols[index]));
        }
        if !line.wrapped {
            logical.push(current);
            current = LogicalLine {
                text: String::new(),
                cells: Vec::new(),
            };
        }
    }
    if !current.text.is_empty() || logical.is_empty() {
        logical.push(current);
    }
    logical
}

fn find_text_matches(lines: &[LogicalLine], query: &str) -> Vec<SearchMatch> {
    let needle = fold_chars(query);
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for line in lines {
        let hay = fold_chars(&line.text);
        if hay.len() < needle.len() || line.cells.len() != hay.len() {
            continue;
        }
        let mut start = 0;
        while start + needle.len() <= hay.len() {
            if hay[start..start + needle.len()] == needle {
                let (start_line, start_col) = line.cells[start];
                let (end_line, end_col) = line.cells[start + needle.len() - 1];
                matches.push(SearchMatch {
                    start_line,
                    start_col,
                    end_line,
                    end_col,
                });
                start += needle.len();
            } else {
                start += 1;
            }
        }
    }
    matches
}

fn fold_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn lines_to_text(lines: &[GridTextLine], tail: Option<usize>) -> String {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].text.is_empty() {
        end -= 1;
    }
    let start = tail.map(|count| end.saturating_sub(count)).unwrap_or(0);
    let mut out = String::new();
    for (index, line) in lines[start..end].iter().enumerate() {
        if index > 0 && !lines[start + index - 1].wrapped {
            out.push('\n');
        }
        out.push_str(&line.text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_bold_uses_bright_ansi_slot() {
        let palette = Palette::for_theme(ThemePreset::Dark);
        let normal = palette.resolve(Color::Named(NamedColor::Red), false, false);
        let bold = palette.resolve(Color::Named(NamedColor::Red), true, false);
        assert_eq!(normal, palette.colors[NamedColor::Red as usize]);
        assert_eq!(bold, palette.colors[NamedColor::BrightRed as usize]);
        assert_ne!(normal, bold);
    }

    #[test]
    fn indexed_bold_promotes_low_colors_and_keeps_truecolor() {
        let palette = Palette::for_theme(ThemePreset::TokyoNight);
        assert_eq!(
            palette.resolve(Color::Indexed(1), true, false),
            palette.colors[9]
        );
        assert_eq!(
            palette.resolve(Color::Indexed(196), false, false),
            palette.colors[196]
        );
        let spec = Rgb {
            r: 0x12,
            g: 0x34,
            b: 0x56,
        };
        assert_eq!(palette.resolve(Color::Spec(spec), true, false), spec);
    }

    #[test]
    fn search_is_case_insensitive_and_counts_matches() {
        let mut term = Terminal::new(40, 8, 100, ConfigCursorStyle::Block, ThemePreset::Dark);
        let _ = term.process(b"Hello KEEPME\r\nsecond keepme line\r\n");
        let matches = term.find_matches("keepme");
        assert_eq!(matches.len(), 2);
        assert!(
            term.scrollback_text()
                .to_ascii_lowercase()
                .contains("keepme")
        );
        assert!(term.tail_text(1).to_ascii_lowercase().contains("keepme"));
    }

    #[test]
    fn detects_url_on_visible_row() {
        let mut term = Terminal::new(40, 8, 100, ConfigCursorStyle::Block, ThemePreset::Dark);
        let _ = term.process(b"see https://example.com/rubby\r\n");
        let hit = term.link_at(6, 0);
        assert!(matches!(
            hit.map(|item| item.link),
            Some(DetectedLink::Url(url)) if url == "https://example.com/rubby"
        ));
    }

    #[test]
    fn cube_and_grayscale_indexes_follow_xterm() {
        let palette = Palette::for_theme(ThemePreset::CatppuccinMocha);
        assert_eq!(palette.colors[16], Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(
            palette.colors[231],
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(palette.colors[232], Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(
            palette.cursor(),
            ColorTheme::from_preset(ThemePreset::CatppuccinMocha).cursor
        );
    }
}
