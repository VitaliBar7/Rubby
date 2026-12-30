//! Multi-tab sessions and split-pane layouts.

use eframe::egui::{Pos2, Rect};
use rubby_protocol::{
    LayoutNode, LayoutSnapshot, PaneActivity, PaneLayout, SplitDirWire, TabSnapshot,
};

use crate::config::{AppConfig, CursorStyle, ThemePreset};
use crate::terminal::{Terminal, TerminalNotice};

const SPLIT_GAP: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDir {
    /// Panes sit side by side.
    Horizontal,
    /// Panes stack top to bottom.
    Vertical,
}

#[derive(Debug, Clone)]
pub enum Layout {
    Leaf(u64),
    Split {
        dir: SplitDir,
        ratio: f32,
        first: Box<Layout>,
        second: Box<Layout>,
    },
}

impl Layout {
    pub fn split_leaf(&mut self, target: u64, dir: SplitDir, new_id: u64) -> bool {
        self.split_leaf_at(target, dir, new_id, false)
    }

    pub fn split_leaf_at(
        &mut self,
        target: u64,
        dir: SplitDir,
        new_id: u64,
        new_first: bool,
    ) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let existing = Self::Leaf(target);
                let incoming = Self::Leaf(new_id);
                let (first, second) = if new_first {
                    (incoming, existing)
                } else {
                    (existing, incoming)
                };
                *self = Self::Split {
                    dir,
                    ratio: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_leaf_at(target, dir, new_id, new_first)
                    || second.split_leaf_at(target, dir, new_id, new_first)
            }
        }
    }

    pub fn contains_leaf(&self, target: u64) -> bool {
        match self {
            Self::Leaf(id) => *id == target,
            Self::Split { first, second, .. } => {
                first.contains_leaf(target) || second.contains_leaf(target)
            }
        }
    }

    pub fn swap_leaves(&mut self, a: u64, b: u64) -> bool {
        if a == b || !self.contains_leaf(a) || !self.contains_leaf(b) {
            return false;
        }
        self.remap_leaf_ids(a, b);
        true
    }

    fn remap_leaf_ids(&mut self, a: u64, b: u64) {
        match self {
            Self::Leaf(id) if *id == a => *id = b,
            Self::Leaf(id) if *id == b => *id = a,
            Self::Leaf(_) => {}
            Self::Split { first, second, .. } => {
                first.remap_leaf_ids(a, b);
                second.remap_leaf_ids(a, b);
            }
        }
    }

    pub fn remove_leaf(&mut self, target: u64) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                if matches!(first.as_ref(), Self::Leaf(id) if *id == target) {
                    *self = (**second).clone();
                    true
                } else if matches!(second.as_ref(), Self::Leaf(id) if *id == target) {
                    *self = (**first).clone();
                    true
                } else {
                    first.remove_leaf(target) || second.remove_leaf(target)
                }
            }
        }
    }

    pub fn pane_rects(&self, rect: Rect, out: &mut Vec<(u64, Rect)>) {
        match self {
            Self::Leaf(id) => out.push((*id, rect)),
            Self::Split {
                dir,
                ratio,
                first,
                second,
            } => {
                let ratio = ratio.clamp(0.15, 0.85);
                match dir {
                    SplitDir::Horizontal => {
                        let split = rect.left() + (rect.width() - SPLIT_GAP) * ratio;
                        let left = Rect::from_min_max(rect.min, Pos2::new(split, rect.bottom()));
                        let right =
                            Rect::from_min_max(Pos2::new(split + SPLIT_GAP, rect.top()), rect.max);
                        first.pane_rects(left, out);
                        second.pane_rects(right, out);
                    }
                    SplitDir::Vertical => {
                        let split = rect.top() + (rect.height() - SPLIT_GAP) * ratio;
                        let top = Rect::from_min_max(rect.min, Pos2::new(rect.right(), split));
                        let bottom =
                            Rect::from_min_max(Pos2::new(rect.left(), split + SPLIT_GAP), rect.max);
                        first.pane_rects(top, out);
                        second.pane_rects(bottom, out);
                    }
                }
            }
        }
    }

    pub(crate) fn to_node(&self) -> LayoutNode {
        match self {
            Self::Leaf(pane_id) => LayoutNode::Leaf { pane_id: *pane_id },
            Self::Split {
                dir,
                ratio,
                first,
                second,
            } => LayoutNode::Split {
                dir: match dir {
                    SplitDir::Horizontal => SplitDirWire::Horizontal,
                    SplitDir::Vertical => SplitDirWire::Vertical,
                },
                ratio: *ratio,
                first: Box::new(first.to_node()),
                second: Box::new(second.to_node()),
            },
        }
    }

    fn from_node(node: &LayoutNode) -> Self {
        match node {
            LayoutNode::Leaf { pane_id } => Self::Leaf(*pane_id),
            LayoutNode::Split {
                dir,
                ratio,
                first,
                second,
            } => Self::Split {
                dir: match dir {
                    SplitDirWire::Horizontal => SplitDir::Horizontal,
                    SplitDirWire::Vertical => SplitDir::Vertical,
                },
                ratio: *ratio,
                first: Box::new(Self::from_node(first)),
                second: Box::new(Self::from_node(second)),
            },
        }
    }
}

pub struct Pane {
    pub id: u64,
    pub terminal: Terminal,
    pub title: String,
    pub badge: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub exited: bool,
    pub error: Option<String>,
    pub last_grid: (u16, u16),
    pub status: PaneActivity,
    pub last_seq: u64,
}

impl Pane {
    pub fn local(
        id: u64,
        cols: u16,
        rows: u16,
        badge: String,
        command: String,
        args: Vec<String>,
        config: &AppConfig,
    ) -> Self {
        Self {
            id,
            terminal: Terminal::new(
                cols as usize,
                rows as usize,
                config.scrollback_lines,
                config.cursor_style,
                config.theme,
            ),
            title: badge.clone(),
            badge,
            command,
            args,
            cwd: None,
            exited: false,
            error: None,
            last_grid: (cols, rows),
            status: PaneActivity::Running,
            last_seq: 0,
        }
    }

    pub fn apply_output(&mut self, seq: u64, bytes: &[u8]) -> Vec<u8> {
        if seq != 0 && seq <= self.last_seq {
            return Vec::new();
        }
        if seq != 0 {
            self.last_seq = seq;
        }
        self.terminal.process(bytes)
    }

    pub fn rehydrate(&mut self, output: &[u8], seq: u64, config: &AppConfig) -> Vec<u8> {
        let (cols, rows) = self.last_grid;
        self.terminal = Terminal::new(
            cols as usize,
            rows as usize,
            config.scrollback_lines,
            config.cursor_style,
            config.theme,
        );
        let replies = self.terminal.process(output);
        self.last_seq = seq;
        let _ = self.terminal.take_notices();
        replies
    }

    pub fn take_notices(&mut self) -> Vec<TerminalNotice> {
        let notices = self.terminal.take_notices();
        for notice in &notices {
            if let TerminalNotice::Title(title) = notice {
                self.title = if title.trim().is_empty() {
                    self.badge.clone()
                } else {
                    title.clone()
                };
            } else if matches!(notice, TerminalNotice::ResetTitle) {
                self.title = self.badge.clone();
            }
        }
        notices
    }

    pub fn scroll_to_bottom(&mut self) {
        self.terminal
            .scroll(alacritty_terminal::grid::Scroll::Bottom);
    }

    pub fn sync_size(&mut self, cols: u16, rows: u16) -> bool {
        if cols == self.last_grid.0 && rows == self.last_grid.1 {
            return false;
        }
        self.last_grid = (cols, rows);
        self.terminal.resize(cols as usize, rows as usize);
        true
    }

    pub fn apply_theme(&mut self, theme: ThemePreset) {
        self.terminal.set_theme(theme);
    }

    pub fn apply_scrollback(&mut self, lines: usize) {
        self.terminal.set_scrollback(lines);
    }

    pub fn apply_cursor(&mut self, style: CursorStyle) {
        self.terminal.set_cursor_style(style);
    }

    pub(crate) fn layout_meta(&self) -> PaneLayout {
        PaneLayout {
            id: self.id,
            command: self.command.clone(),
            args: self.args.clone(),
            cwd: self.cwd.clone(),
            badge: self.badge.clone(),
            title: self.title.clone(),
            last_status: self.status,
        }
    }
}

pub enum TabKind {
    Terminal(TerminalTab),
    Settings,
}

pub struct TerminalTab {
    pub badge: String,
    pub layout: Layout,
    pub focused: u64,
    pub panes: Vec<Pane>,
}

impl TerminalTab {
    pub fn new(pane: Pane) -> Self {
        let pane_id = pane.id;
        let badge = pane.badge.clone();
        Self {
            badge,
            layout: Layout::Leaf(pane_id),
            focused: pane_id,
            panes: vec![pane],
        }
    }

    pub fn pane(&self, id: u64) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.id == id)
    }

    pub fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.id == id)
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.pane(self.focused).or_else(|| self.panes.first())
    }

    pub fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focused;
        if self.panes.iter().any(|pane| pane.id == id) {
            self.pane_mut(id)
        } else {
            self.panes.first_mut()
        }
    }
}

pub struct Tab {
    pub id: u64,
    pub kind: TabKind,
}

impl Tab {
    pub fn terminal(id: u64, pane: Pane) -> Self {
        Self {
            id,
            kind: TabKind::Terminal(TerminalTab::new(pane)),
        }
    }

    pub fn settings(id: u64) -> Self {
        Self {
            id,
            kind: TabKind::Settings,
        }
    }

    pub fn is_settings(&self) -> bool {
        matches!(self.kind, TabKind::Settings)
    }

    pub fn label(&self) -> &str {
        match &self.kind {
            TabKind::Terminal(tab) => &tab.badge,
            TabKind::Settings => "Settings",
        }
    }

    pub fn terminal_tab(&self) -> Option<&TerminalTab> {
        match &self.kind {
            TabKind::Terminal(tab) => Some(tab),
            TabKind::Settings => None,
        }
    }

    pub fn terminal_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        match &mut self.kind {
            TabKind::Terminal(tab) => Some(tab),
            TabKind::Settings => None,
        }
    }

    pub fn pane_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.terminal_tab_mut()?.pane_mut(id)
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.terminal_tab()?.focused_pane()
    }

    pub fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        self.terminal_tab_mut()?.focused_pane_mut()
    }

    pub fn focused_pane_id(&self) -> u64 {
        self.terminal_tab().map(|tab| tab.focused).unwrap_or(0)
    }

    fn pane_ids(&self) -> Vec<u64> {
        self.terminal_tab()
            .map(|tab| tab.panes.iter().map(|pane| pane.id).collect())
            .unwrap_or_default()
    }
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub tile_all: bool,
    next_id: u64,
    settings_return_id: Option<u64>,
}

impl Workspace {
    pub fn empty() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            tile_all: false,
            next_id: 1,
            settings_return_id: None,
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn set_next_id(&mut self, next_id: u64) {
        self.next_id = self.next_id.max(next_id);
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        self.active_tab_mut()?.focused_pane_mut()
    }

    pub fn add_tab(&mut self, pane: Pane) {
        let tab_id = self.alloc_id();
        self.tabs.push(Tab::terminal(tab_id, pane));
        self.active = self.tabs.len() - 1;
        self.tile_all = false;
    }

    pub fn settings_index(&self) -> Option<usize> {
        self.tabs.iter().position(Tab::is_settings)
    }

    pub fn settings_active(&self) -> bool {
        self.active_tab().is_some_and(Tab::is_settings)
    }

    pub fn terminal_tab_count(&self) -> usize {
        self.tabs.iter().filter(|tab| !tab.is_settings()).count()
    }

    pub fn open_or_focus_settings(&mut self) {
        if let Some(index) = self.settings_index() {
            self.active = index;
            self.tile_all = false;
            return;
        }
        if let Some(tab) = self.active_tab()
            && !tab.is_settings()
        {
            self.settings_return_id = Some(tab.id);
        }
        let tab_id = self.alloc_id();
        self.tabs.push(Tab::settings(tab_id));
        self.active = self.tabs.len() - 1;
        self.tile_all = false;
    }

    pub fn restore_after_settings(&mut self) {
        if let Some(id) = self.settings_return_id.take()
            && let Some(index) = self.tabs.iter().position(|tab| tab.id == id)
        {
            self.active = index;
            return;
        }
        if let Some(index) = self.tabs.iter().position(|tab| !tab.is_settings()) {
            self.active = index;
        } else if !self.tabs.is_empty() {
            self.active = self.active.min(self.tabs.len() - 1);
        }
    }

    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    pub fn cycle(&mut self, reverse: bool) {
        if self.tabs.is_empty() {
            return;
        }
        let len = self.tabs.len();
        self.active = if reverse {
            (self.active + len - 1) % len
        } else {
            (self.active + 1) % len
        };
    }

    pub fn take_terminal_tab(&mut self, index: usize) -> Option<Tab> {
        if index >= self.tabs.len() || self.tabs[index].is_settings() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
            self.tile_all = false;
            self.settings_return_id = None;
            return Some(tab);
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        if self.terminal_tab_count() <= 1 {
            self.tile_all = false;
        }
        Some(tab)
    }

    pub fn restore_tab(&mut self, tab: Tab) {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.tile_all = false;
    }

    pub fn close_tab(&mut self, index: usize) -> Vec<u64> {
        if index >= self.tabs.len() {
            return Vec::new();
        }
        let ids = self.tabs[index].pane_ids();
        let closing_settings = self.tabs[index].is_settings();
        let was_active = self.active == index;
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
            self.tile_all = false;
            self.settings_return_id = None;
            return ids;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        if closing_settings && was_active {
            self.restore_after_settings();
        }
        if self.terminal_tab_count() <= 1 {
            self.tile_all = false;
        }
        ids
    }

    pub fn close_focused(&mut self) -> Vec<u64> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        if tab.is_settings() {
            let index = self.active;
            return self.close_tab(index);
        }
        let tab_index = self.active;
        let pane_id = tab.focused_pane_id();
        self.close_pane(tab_index, pane_id)
    }

    pub fn close_pane(&mut self, tab_index: usize, pane_id: u64) -> Vec<u64> {
        let Some(tab) = self.tabs.get(tab_index) else {
            return Vec::new();
        };
        if tab.is_settings() {
            return self.close_tab(tab_index);
        }
        let Some(term) = tab.terminal_tab() else {
            return Vec::new();
        };
        if term.pane(pane_id).is_none() {
            return Vec::new();
        }
        if term.panes.len() <= 1 {
            return self.close_tab(tab_index);
        }
        let Some(term) = self.tabs.get_mut(tab_index).and_then(Tab::terminal_tab_mut) else {
            return Vec::new();
        };
        term.layout.remove_leaf(pane_id);
        term.panes.retain(|pane| pane.id != pane_id);
        if term.focused == pane_id
            && let Some(next) = term.panes.first()
        {
            term.focused = next.id;
        }
        self.active = tab_index;
        self.tile_all = false;
        vec![pane_id]
    }

    pub fn split_pane(&mut self, target: u64, dir: SplitDir, pane: Pane) {
        let Some(tab_index) = self.tabs.iter().position(|tab| {
            tab.terminal_tab()
                .is_some_and(|term| term.panes.iter().any(|item| item.id == target))
        }) else {
            return;
        };
        let new_id = pane.id;
        let Some(term) = self.tabs[tab_index].terminal_tab_mut() else {
            return;
        };
        if term.layout.split_leaf(target, dir, new_id) {
            term.panes.push(pane);
            term.focused = new_id;
            self.active = tab_index;
            self.tile_all = false;
        }
    }

    pub fn swap_panes(&mut self, a: u64, b: u64) -> bool {
        let Some(tab_index) = self.tab_index_for_panes(a, b) else {
            return false;
        };
        let Some(term) = self.tabs[tab_index].terminal_tab_mut() else {
            return false;
        };
        if !term.layout.swap_leaves(a, b) {
            return false;
        }
        for pane in &mut term.panes {
            pane.last_grid = (0, 0);
        }
        term.focused = a;
        self.active = tab_index;
        self.tile_all = false;
        true
    }

    pub fn dock_pane(
        &mut self,
        source: u64,
        target: u64,
        dir: SplitDir,
        source_first: bool,
    ) -> bool {
        if source == target {
            return false;
        }
        let Some(tab_index) = self.tab_index_for_panes(source, target) else {
            return false;
        };
        let Some(term) = self.tabs[tab_index].terminal_tab_mut() else {
            return false;
        };
        if term.panes.len() < 2 {
            return false;
        }
        let backup = term.layout.clone();
        if !term.layout.remove_leaf(source) {
            return false;
        }
        if !term.layout.split_leaf_at(target, dir, source, source_first) {
            term.layout = backup;
            return false;
        }
        for pane in &mut term.panes {
            pane.last_grid = (0, 0);
        }
        term.focused = source;
        self.active = tab_index;
        self.tile_all = false;
        true
    }

    fn tab_index_for_panes(&self, a: u64, b: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.terminal_tab()
                .is_some_and(|term| term.layout.contains_leaf(a) && term.layout.contains_leaf(b))
        })
    }

    pub fn pane_grid(&self, pane_id: u64) -> Option<(u16, u16)> {
        for tab in &self.tabs {
            if let Some(pane) = tab.terminal_tab().and_then(|term| term.pane(pane_id)) {
                return Some(pane.last_grid);
            }
        }
        None
    }

    pub fn pane_mut(&mut self, pane_id: u64) -> Option<&mut Pane> {
        for tab in &mut self.tabs {
            if let Some(pane) = tab.pane_mut(pane_id) {
                return Some(pane);
            }
        }
        None
    }

    pub fn tab_index_for_pane(&self, pane_id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.terminal_tab()
                .is_some_and(|term| term.panes.iter().any(|pane| pane.id == pane_id))
        })
    }

    pub fn find_pane_in_cwd(&self, cwd: &str) -> Option<(usize, u64)> {
        for (index, tab) in self.tabs.iter().enumerate() {
            let Some(term) = tab.terminal_tab() else {
                continue;
            };
            if let Some(pane) = term.focused_pane().filter(|pane| {
                pane.cwd
                    .as_deref()
                    .is_some_and(|value| crate::sidebar::cwd_eq(value, cwd))
            }) {
                return Some((index, pane.id));
            }
            if let Some(pane) = term.panes.iter().find(|pane| {
                pane.cwd
                    .as_deref()
                    .is_some_and(|value| crate::sidebar::cwd_eq(value, cwd))
            }) {
                return Some((index, pane.id));
            }
        }
        None
    }

    pub fn focus_pane(&mut self, tab_index: usize, pane_id: u64) {
        if let Some(term) = self.tabs.get_mut(tab_index).and_then(Tab::terminal_tab_mut)
            && term.panes.iter().any(|pane| pane.id == pane_id)
        {
            self.active = tab_index;
            term.focused = pane_id;
        }
    }

    pub fn for_each_pane_mut(&mut self, mut f: impl FnMut(&mut Pane)) {
        for tab in &mut self.tabs {
            if let Some(term) = tab.terminal_tab_mut() {
                for pane in &mut term.panes {
                    f(pane);
                }
            }
        }
    }

    pub fn visible_layout(&self, content: Rect) -> Vec<(usize, u64, Rect)> {
        let mut out = Vec::new();
        if self.settings_active() {
            return out;
        }
        if let Some(term) = self.active_tab().and_then(Tab::terminal_tab) {
            let mut rects = Vec::new();
            term.layout.pane_rects(content, &mut rects);
            for (pane_id, rect) in rects {
                out.push((self.active, pane_id, rect));
            }
        }
        out
    }

    pub fn snapshot_layout(&self) -> LayoutSnapshot {
        let mut tabs = Vec::new();
        let mut active_tab_id = 0;
        for (index, tab) in self.tabs.iter().enumerate() {
            let Some(term) = tab.terminal_tab() else {
                continue;
            };
            if index == self.active {
                active_tab_id = tab.id;
            }
            tabs.push(TabSnapshot {
                id: tab.id,
                badge: term.badge.clone(),
                focused_pane_id: term.focused,
                layout: term.layout.to_node(),
                panes: term.panes.iter().map(Pane::layout_meta).collect(),
            });
        }
        if active_tab_id == 0
            && let Some(tab) = tabs.first()
        {
            active_tab_id = tab.id;
        }
        LayoutSnapshot {
            version: rubby_protocol::LAYOUT_VERSION,
            next_id: self.next_id,
            active_tab_id,
            tile_all: self.tile_all,
            tabs,
        }
    }

    pub fn restore_layout(&mut self, layout: &LayoutSnapshot, mut panes: Vec<Pane>) {
        self.tabs.clear();
        self.tile_all = false;
        self.next_id = layout.next_id.max(1);
        for tab in &layout.tabs {
            let mut tab_panes = Vec::new();
            for meta in &tab.panes {
                if let Some(index) = panes.iter().position(|pane| pane.id == meta.id) {
                    tab_panes.push(panes.remove(index));
                }
            }
            if tab_panes.is_empty() {
                continue;
            }
            self.tabs.push(Tab {
                id: tab.id,
                kind: TabKind::Terminal(TerminalTab {
                    badge: tab.badge.clone(),
                    layout: Layout::from_node(&tab.layout),
                    focused: tab.focused_pane_id,
                    panes: tab_panes,
                }),
            });
            self.next_id = self.next_id.max(tab.id + 1);
        }
        for pane in panes {
            self.add_tab(pane);
        }
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id == layout.active_tab_id)
        {
            self.active = index;
        } else {
            self.active = 0;
        }
    }
}

pub fn badge_for_shell(shell: &str) -> String {
    let lower = shell.to_ascii_lowercase();
    if lower.contains("pwsh") || lower.contains("powershell") {
        "PowerShell".into()
    } else if lower.contains("cmd") {
        "CMD".into()
    } else if lower.contains("wsl") {
        "WSL".into()
    } else if lower.contains("bash") {
        "Bash".into()
    } else if lower.contains("zsh") {
        "Zsh".into()
    } else if lower.contains("fish") {
        "fish".into()
    } else {
        "Shell".into()
    }
}

pub fn badge_for_profile(name: &str, command: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.contains("cmd") || lower.contains("command prompt") {
        "CMD".into()
    } else if lower.contains("powershell") || lower.contains("pwsh") {
        "PowerShell".into()
    } else if lower.contains("wsl") {
        "WSL".into()
    } else if lower.contains("git bash") {
        "Git Bash".into()
    } else if lower.contains("developer") {
        "VS".into()
    } else {
        badge_for_shell(command)
    }
}

pub fn default_shell_args(program: &str) -> Vec<String> {
    let lower = program.to_ascii_lowercase();
    if lower.ends_with("powershell.exe")
        || lower.ends_with("pwsh.exe")
        || lower == "powershell"
        || lower == "pwsh"
    {
        vec!["-NoLogo".into()]
    } else {
        Vec::new()
    }
}
