//! Display-only BiDi reordering for terminal rows.
//!
//! The alacritty grid stays in logical order. This module only maps logical
//! columns to visual columns so Hebrew/Arabic rows can be painted correctly.

use alacritty_terminal::term::cell::Flags;
use unicode_bidi::{BidiClass, BidiInfo, bidi_class};

use crate::terminal::{CellSnapshot, TerminalSnapshot};

#[derive(Clone, Debug)]
pub struct RowMap {
    logical_to_visual: Vec<usize>,
    visual_to_logical: Vec<usize>,
}

impl RowMap {
    pub fn identity(cols: usize) -> Self {
        let order: Vec<usize> = (0..cols).collect();
        Self {
            logical_to_visual: order.clone(),
            visual_to_logical: order,
        }
    }

    pub fn for_cells(cells: &[CellSnapshot]) -> Self {
        let cols = cells.len();
        if cols == 0 || !row_has_rtl(cells) {
            return Self::identity(cols);
        }

        let clusters = clusters_for_row(cells);
        if clusters.is_empty() {
            return Self::identity(cols);
        }

        let text: String = clusters.iter().map(|cluster| cluster.ch).collect();
        let bidi = BidiInfo::new(&text, None);
        let Some(para) = bidi.paragraphs.first() else {
            return Self::identity(cols);
        };
        let levels = bidi.reordered_levels_per_char(para, 0..text.len());
        if levels.len() != clusters.len() {
            return Self::identity(cols);
        }
        let visual_order = BidiInfo::reorder_visual(&levels);

        let mut logical_to_visual = vec![0; cols];
        let mut visual_to_logical = vec![0; cols];
        let mut visual_col = 0;
        for logical_index in visual_order {
            let Some(cluster) = clusters.get(logical_index) else {
                return Self::identity(cols);
            };
            for offset in 0..cluster.width {
                let logical_col = cluster.col + offset;
                let mapped_visual = visual_col + offset;
                if logical_col >= cols || mapped_visual >= cols {
                    return Self::identity(cols);
                }
                logical_to_visual[logical_col] = mapped_visual;
                visual_to_logical[mapped_visual] = logical_col;
            }
            visual_col += cluster.width;
        }
        while visual_col < cols {
            logical_to_visual[visual_col] = visual_col;
            visual_to_logical[visual_col] = visual_col;
            visual_col += 1;
        }

        Self {
            logical_to_visual,
            visual_to_logical,
        }
    }

    pub fn visual_col(&self, logical_col: usize) -> usize {
        self.logical_to_visual
            .get(logical_col)
            .copied()
            .unwrap_or(logical_col)
    }

    pub fn logical_col(&self, visual_col: usize) -> usize {
        self.visual_to_logical
            .get(visual_col)
            .copied()
            .unwrap_or(visual_col)
    }
}

pub fn maps_for_snapshot(snapshot: &TerminalSnapshot) -> Vec<RowMap> {
    (0..snapshot.rows)
        .map(|row| {
            let start = row * snapshot.cols;
            let end = start + snapshot.cols;
            snapshot
                .cells
                .get(start..end)
                .map(RowMap::for_cells)
                .unwrap_or_else(|| RowMap::identity(snapshot.cols))
        })
        .collect()
}

pub fn logical_col_for_snapshot(
    snapshot: &TerminalSnapshot,
    row: usize,
    visual_col: usize,
) -> usize {
    let start = row.saturating_mul(snapshot.cols);
    let end = start + snapshot.cols;
    snapshot
        .cells
        .get(start..end)
        .map(|cells| RowMap::for_cells(cells).logical_col(visual_col))
        .unwrap_or(visual_col)
}

pub fn row_has_rtl(cells: &[CellSnapshot]) -> bool {
    cells
        .iter()
        .any(|cell| is_rtl_char(cell.ch) || cell.zerowidth.iter().copied().any(is_rtl_char))
}

fn is_rtl_char(ch: char) -> bool {
    matches!(
        bidi_class(ch),
        BidiClass::R | BidiClass::AL | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI
    )
}

#[derive(Clone, Copy, Debug)]
struct Cluster {
    col: usize,
    width: usize,
    ch: char,
}

fn clusters_for_row(cells: &[CellSnapshot]) -> Vec<Cluster> {
    let mut clusters = Vec::with_capacity(cells.len());
    let mut col = 0;
    while col < cells.len() {
        let cell = &cells[col];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
            || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            clusters.push(Cluster {
                col,
                width: 1,
                ch: ' ',
            });
            col += 1;
            continue;
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) && col + 1 < cells.len() {
            2
        } else {
            1
        };
        clusters.push(Cluster {
            col,
            width,
            ch: display_char(cell.ch),
        });
        col += width;
    }
    clusters
}

fn display_char(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::{Color, NamedColor};

    fn cell(ch: char) -> CellSnapshot {
        CellSnapshot {
            ch,
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
            zerowidth: Vec::new(),
            selected: false,
        }
    }

    fn row(text: &str, cols: usize) -> Vec<CellSnapshot> {
        let mut cells: Vec<CellSnapshot> = text.chars().map(cell).collect();
        cells.resize(cols, cell(' '));
        cells
    }

    fn visual_text(text: &str, cols: usize) -> String {
        let cells = row(text, cols);
        let map = RowMap::for_cells(&cells);
        let mut visual = vec![' '; cols];
        for (logical, cell) in cells.iter().enumerate() {
            visual[map.visual_col(logical)] = cell.ch;
        }
        visual.into_iter().collect::<String>().trim_end().to_string()
    }

    #[test]
    fn ltr_rows_keep_identity_mapping() {
        let cells = row("hello 123", 12);
        let map = RowMap::for_cells(&cells);
        for col in 0..cells.len() {
            assert_eq!(map.visual_col(col), col);
            assert_eq!(map.logical_col(col), col);
        }
        assert!(!row_has_rtl(&cells));
    }

    #[test]
    fn hebrew_letters_are_reordered_for_display() {
        assert!(row_has_rtl(&row("כן", 8)));
        assert_eq!(visual_text("כן", 8), "      ןכ");
        let map = RowMap::for_cells(&row("כן", 8));
        assert_eq!(map.logical_col(map.visual_col(0)), 0);
        assert_eq!(map.logical_col(map.visual_col(1)), 1);
    }

    #[test]
    fn mixed_hebrew_keeps_english_and_numbers_readable() {
        let visual = visual_text("ab שלום 12", 16);
        assert!(visual.contains("ab"));
        assert!(visual.contains("12"));
        assert!(visual.contains("םולש"));
        assert!(!visual.contains("שלום"));
    }

    #[test]
    fn user_example_is_not_left_in_logical_ltr_order() {
        let logical = "כן, אני יודע עברית.";
        let visual = visual_text(logical, 32);
        assert_ne!(visual, logical);
        assert!(visual.contains("ןכ"));
        assert!(visual.contains("עדוי"));
        assert!(visual.contains("תירבע"));
    }
}
