//! Minimal eframe application: paint the terminal grid, forward input, and
//! repaint only when the PTY reader reports new output or the cursor blinks.

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor, Rgb};
use eframe::egui::{
    self, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Key, PointerButton, Pos2,
    Rect, Sense, Stroke, StrokeKind, Vec2, ViewportBuilder, ViewportClass, ViewportCommand,
    ViewportId,
};

use rubby_protocol::Message;

use crate::claude_link::{self, ClaudeLink, ClaudeMenu, ClaudeMenuAction};
use crate::clipboard;
use crate::config::{AppConfig, CursorStyle, ThemePreset, editor_label};
use crate::daemon_client::{AttachedSession, DaemonClient};
use crate::icons::{self, Icon};
use crate::links;
use crate::palette::{self, PaletteCommand, PaletteItem, PaletteState};
use crate::profile_picker::{self, PickerAction, PickerState, SplitTarget};
use crate::profiles::{self, Profile, ProfileKind};
use crate::saved_layouts::{self, SavedLayout, SavedLayouts, SavedPane, SavedTab};
use crate::search_ui::{self, SearchAction, SearchState};
use crate::settings_ui::{self, SettingsAction};
use crate::sidebar::{self, SidebarAction, SidebarState};
use crate::tabs::{self, Pane, SplitDir, SplitDivider, Tab, TerminalTab, Workspace};
use crate::terminal::{KeyModifiers, LinkHit, Palette, TerminalKey, TerminalNotice};
use rubby_protocol::{EnvTag, TabSnapshot};

const PAD: f32 = 8.0;
const PANE_TOP: f32 = 22.0;
const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 24;
const PLUS_SIZE: f32 = 22.0;
const TOP_BAR: f32 = 34.0;
const TOOL_SIZE: f32 = 22.0;
const SETTINGS_SEP_GAP: f32 = 8.0;
const TAB_HEIGHT: f32 = 24.0;
const PANE_BTN: f32 = 16.0;
const PANE_DRAG_H: f32 = 20.0;
const PANE_DRAG_W: f32 = 52.0;
const DROP_EDGE: f32 = 0.22;
const BLINK_MS: u64 = 530;
const FOCUS_BORDER: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);
const STATUS_BAR_H: f32 = 22.0;
const NOTICE_TTL: Duration = Duration::from_millis(3500);

pub struct RubbyApp {
    workspace: Workspace,
    title: String,
    cell_size: Vec2,
    saved: AppConfig,
    draft: AppConfig,
    settings_status: Option<String>,
    applied: AppConfig,
    picker_open: bool,
    picker: PickerState,
    profiles: Vec<Profile>,
    notice: Option<String>,
    notice_set_at: Option<Instant>,
    applied_title: String,
    content_rect: Rect,
    client: Option<DaemonClient>,
    connect_rx: Option<Receiver<Result<AttachedSession, String>>>,
    detached: bool,
    last_reconnect: Option<std::time::Instant>,
    pane_drag: Option<u64>,
    selecting_pane: Option<u64>,
    detached_sessions: Vec<DetachedSession>,
    sidebar_open: bool,
    sidebar: SidebarState,
    saved_layouts: SavedLayouts,
    layout_save_open: bool,
    layout_save_name: String,
    layout_save_focus: bool,
    layout_menu_open: bool,
    broadcast_input: bool,
    open_layouts: Vec<(String, Vec<u64>)>,
    active_layout_id: Option<String>,
    tab_rename: Option<TabRename>,
    rename_input_lock: bool,
    parked_sessions: Vec<ParkedSession>,
    layout_delete_confirm: Option<LayoutDeleteConfirm>,
    search: SearchState,
    palette: PaletteState,
    export_dialog: Option<ExportDialog>,
    copy_tail_dialog: Option<CopyTailDialog>,
    hovered_link: Option<(u64, LinkHit)>,
    claude_links: Vec<ClaudeLink>,
    claude_menu: Option<ClaudeMenu>,
    split_drag: Option<SplitDrag>,
}

#[derive(Clone)]
struct SplitDrag {
    detached: Option<usize>,
    path: Vec<bool>,
    dir: SplitDir,
    bounds: Rect,
}

struct TabRename {
    tab_id: u64,
    draft: String,
    focus: bool,
}

struct DetachedSession {
    viewport_id: ViewportId,
    tab: Tab,
}

struct ParkedSession {
    layout_id: String,
    tab: Tab,
}

#[derive(Clone)]
struct LayoutDeleteConfirm {
    id: String,
    name: String,
}

#[derive(Clone)]
struct ExportDialog {
    pane_id: u64,
    path: String,
    focus: bool,
}

#[derive(Clone)]
struct CopyTailDialog {
    pane_id: u64,
    count: String,
    focus: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct ParkedSessionsFile {
    #[serde(default)]
    sessions: Vec<ParkedSessionRef>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ParkedSessionRef {
    layout_id: String,
    tab_id: u64,
}

impl RubbyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let saved = AppConfig::load();
        icons::install(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, &saved);
        apply_font_family(&cc.egui_ctx, &saved.font_family);
        let sidebar_open = saved.sidebar_open;

        let mut app = Self {
            workspace: Workspace::empty(),
            title: "Rubby".into(),
            cell_size: Vec2::new(8.0, 16.0),
            draft: saved.clone(),
            applied: saved.clone(),
            saved,
            settings_status: None,
            picker_open: false,
            picker: PickerState::new(),
            profiles: Vec::new(),
            notice: None,
            notice_set_at: None,
            applied_title: String::new(),
            content_rect: Rect::NOTHING,
            client: None,
            connect_rx: None,
            detached: false,
            last_reconnect: None,
            pane_drag: None,
            selecting_pane: None,
            detached_sessions: Vec::new(),
            sidebar_open,
            sidebar: SidebarState::new(),
            saved_layouts: SavedLayouts::load(),
            layout_save_open: false,
            layout_save_name: String::new(),
            layout_save_focus: false,
            layout_menu_open: false,
            broadcast_input: false,
            open_layouts: Vec::new(),
            active_layout_id: None,
            tab_rename: None,
            rename_input_lock: false,
            parked_sessions: Vec::new(),
            layout_delete_confirm: None,
            search: SearchState::default(),
            palette: PaletteState::default(),
            export_dialog: None,
            copy_tail_dialog: None,
            hovered_link: None,
            claude_links: Vec::new(),
            claude_menu: None,
            split_drag: None,
        };
        app.profiles = profiles::detect_profiles();
        app.set_notice("Connecting to rubbyd…".into());
        app
    }

    fn sync_title(&mut self, ctx: &egui::Context) {
        if self.applied_title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(self.title.clone()));
            self.applied_title = self.title.clone();
        }
    }

    fn hydrate_from_daemon(
        &mut self,
        panes: Vec<rubby_protocol::PaneInfo>,
        layout: Option<rubby_protocol::LayoutSnapshot>,
        snapshots: Vec<rubby_protocol::PaneSnapshot>,
    ) {
        if panes.is_empty() {
            if layout.as_ref().is_some_and(|layout| layout.tabs.is_empty()) {
                self.workspace = Workspace::empty();
                return;
            }
            if self.workspace.terminal_tab_count() == 0 {
                self.spawn_default_pane();
            }
            return;
        }

        let mut local_panes = Vec::new();
        let mut snapshots: std::collections::HashMap<u64, rubby_protocol::PaneSnapshot> = snapshots
            .into_iter()
            .map(|snapshot| (snapshot.pane_id, snapshot))
            .collect();
        for info in panes {
            let (cols, rows) = (info.cols.max(2), info.rows.max(1));
            let mut pane = Pane::local(
                info.pane_id,
                cols,
                rows,
                info.badge.clone(),
                info.command.clone(),
                info.args.clone(),
                &self.applied,
            );
            pane.title = info.title;
            pane.cwd = info.cwd;
            pane.exited = info.exited;
            pane.error = info.error;
            pane.status = info.status;
            pane.foreground = info.foreground.clone();
            if let Some(snapshot) = snapshots.remove(&info.pane_id) {
                let replies = pane.rehydrate(&snapshot.output, snapshot.seq, &self.applied);
                pane.status = snapshot.status;
                pane.exited = snapshot.exited;
                if !snapshot.title.trim().is_empty() {
                    pane.title = snapshot.title;
                }
                if !replies.is_empty()
                    && let Some(client) = self.client.as_mut()
                {
                    client.send_input(info.pane_id, replies);
                }
            }
            local_panes.push(pane);
            self.workspace.set_next_id(info.pane_id + 1);
        }

        if let Some(layout) = layout.filter(|layout| !layout.tabs.is_empty()) {
            self.workspace.restore_layout(&layout, local_panes);
        } else {
            self.workspace = Workspace::empty();
            for pane in local_panes {
                self.workspace.add_tab(pane);
            }
        }
        self.restore_parked_sessions();
        self.sync_open_layouts_from_workspace();
    }

    fn spawn_default_pane(&mut self) {
        let badge = tabs::badge_for_shell(&self.saved.default_shell);
        let command = self.saved.default_shell.clone();
        let args = tabs::default_shell_args(&command);
        if let Err(err) = self.spawn_pane(
            SplitTarget::NewTab,
            DEFAULT_COLS,
            DEFAULT_ROWS,
            command,
            args,
            badge,
            None,
        ) {
            self.set_notice(err);
        }
    }

    fn spawn_pane(
        &mut self,
        target: SplitTarget,
        cols: u16,
        rows: u16,
        command: String,
        args: Vec<String>,
        badge: String,
        cwd: Option<String>,
    ) -> Result<u64, String> {
        self.spawn_pane_ex(target, cols, rows, command, args, badge, cwd, true)
    }

    fn spawn_pane_ex(
        &mut self,
        target: SplitTarget,
        cols: u16,
        rows: u16,
        command: String,
        args: Vec<String>,
        badge: String,
        cwd: Option<String>,
        persist: bool,
    ) -> Result<u64, String> {
        let id = self.workspace.alloc_id();
        let Some(client) = self.client.as_mut() else {
            return Err("rubbyd is not connected".into());
        };
        let created = client.create_pane(
            id,
            cols,
            rows,
            command.clone(),
            args.clone(),
            badge.clone(),
            self.applied.scrollback_lines,
            cwd.clone(),
        )?;
        let mut pane = Pane::local(id, cols, rows, badge, command, args, &self.applied);
        pane.cwd = created.cwd.or(cwd);
        match target {
            SplitTarget::NewTab => self.workspace.add_tab(pane),
            SplitTarget::SplitRight { target_pane_id } => {
                self.workspace
                    .split_pane(target_pane_id, SplitDir::Horizontal, pane);
            }
            SplitTarget::SplitDown { target_pane_id } => {
                self.workspace
                    .split_pane(target_pane_id, SplitDir::Vertical, pane);
            }
        }
        if persist {
            self.persist_layout();
        }
        Ok(id)
    }

    fn persist_layout(&mut self) {
        let mut layout = self.workspace.snapshot_layout();
        for session in &self.detached_sessions {
            if let Some(term) = session.tab.terminal_tab() {
                layout.tabs.push(tab_snapshot(&session.tab, term));
            }
        }
        for session in &self.parked_sessions {
            if let Some(term) = session.tab.terminal_tab() {
                layout.tabs.push(tab_snapshot(&session.tab, term));
            }
        }
        if let Some(client) = self.client.as_mut() {
            client.save_layout(layout);
        }
        self.save_parked_sessions();
    }

    fn pane_any(&self, pane_id: u64) -> Option<&Pane> {
        if let Some(pane) = self
            .workspace
            .tabs
            .iter()
            .find_map(|tab| tab.terminal_tab().and_then(|term| term.pane(pane_id)))
        {
            return Some(pane);
        }
        for session in &self.detached_sessions {
            if let Some(pane) = session
                .tab
                .terminal_tab()
                .and_then(|term| term.pane(pane_id))
            {
                return Some(pane);
            }
        }
        for session in &self.parked_sessions {
            if let Some(pane) = session
                .tab
                .terminal_tab()
                .and_then(|term| term.pane(pane_id))
            {
                return Some(pane);
            }
        }
        None
    }

    fn pane_any_mut(&mut self, pane_id: u64) -> Option<&mut Pane> {
        if self.workspace.pane_mut(pane_id).is_some() {
            return self.workspace.pane_mut(pane_id);
        }
        for session in &mut self.detached_sessions {
            if let Some(pane) = session.tab.pane_mut(pane_id) {
                return Some(pane);
            }
        }
        for session in &mut self.parked_sessions {
            if let Some(pane) = session.tab.pane_mut(pane_id) {
                return Some(pane);
            }
        }
        None
    }

    fn for_each_pane_any_mut(&mut self, mut f: impl FnMut(&mut Pane)) {
        self.workspace.for_each_pane_mut(&mut f);
        for session in &mut self.detached_sessions {
            if let Some(term) = session.tab.terminal_tab_mut() {
                for pane in &mut term.panes {
                    f(pane);
                }
            }
        }
        for session in &mut self.parked_sessions {
            if let Some(term) = session.tab.terminal_tab_mut() {
                for pane in &mut term.panes {
                    f(pane);
                }
            }
        }
    }

    fn close_remote_panes(&mut self, ids: Vec<u64>) {
        if let Some(client) = self.client.as_mut() {
            for id in ids {
                client.close_pane(id);
            }
        }
        self.persist_layout();
    }

    fn send_pane_input(&mut self, pane_id: u64, bytes: Vec<u8>) {
        if let Some(pane) = self.pane_any_mut(pane_id) {
            pane.scroll_to_bottom();
        }
        if let Some(client) = self.client.as_mut() {
            client.send_input(pane_id, bytes);
        }
    }

    fn active_input_pane_ids(&self) -> Vec<u64> {
        let Some(term) = self.workspace.active_tab().and_then(Tab::terminal_tab) else {
            return Vec::new();
        };
        if self.broadcast_input {
            term.panes.iter().map(|pane| pane.id).collect()
        } else {
            vec![term.focused]
        }
    }

    fn set_notice(&mut self, message: String) {
        self.notice = Some(message);
        self.notice_set_at = Some(Instant::now());
    }

    fn clear_notice(&mut self) {
        self.notice = None;
        self.notice_set_at = None;
    }

    fn expire_notice(&mut self, ctx: &egui::Context) {
        let Some(set_at) = self.notice_set_at else {
            return;
        };
        let elapsed = set_at.elapsed();
        if elapsed >= NOTICE_TTL {
            self.clear_notice();
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(NOTICE_TTL.saturating_sub(elapsed));
        }
    }

    fn copy_pane_selection(&mut self, ctx: &egui::Context, pane_id: u64) -> bool {
        let Some(text) = self.pane_any_mut(pane_id).and_then(|pane| {
            let selected = pane.terminal.selected_text()?;
            pane.terminal.clear_selection();
            Some(selected)
        }) else {
            return false;
        };
        ctx.copy_text(text);
        self.set_notice("Copied selection.".into());
        true
    }

    fn paste_clipboard_into(&mut self, ids: &[u64]) {
        let Some(text) = clipboard::text() else {
            return;
        };
        self.send_encoded_to_panes(ids, |pane| Some(pane.terminal.encode_paste(&text)));
    }

    fn detached_input_pane_ids(&self, index: usize) -> Vec<u64> {
        let Some(term) = self
            .detached_sessions
            .get(index)
            .and_then(|session| session.tab.terminal_tab())
        else {
            return Vec::new();
        };
        if self.broadcast_input {
            term.panes.iter().map(|pane| pane.id).collect()
        } else {
            vec![term.focused]
        }
    }

    fn send_encoded_to_panes(
        &mut self,
        pane_ids: &[u64],
        mut encode: impl FnMut(&mut Pane) -> Option<Vec<u8>>,
    ) {
        let mut payloads = Vec::new();
        for pane_id in pane_ids {
            if let Some(pane) = self.pane_any_mut(*pane_id) {
                pane.terminal.clear_selection();
                if let Some(bytes) = encode(pane) {
                    payloads.push((*pane_id, bytes));
                }
            }
        }
        for (pane_id, bytes) in payloads {
            self.send_pane_input(pane_id, bytes);
        }
    }

    fn detach_active_tab(&mut self, ctx: &egui::Context) {
        if self.workspace.settings_active() {
            self.set_notice("Settings cannot be detached.".into());
            return;
        }
        if self
            .workspace
            .active_tab()
            .and_then(|tab| tab.terminal_tab())
            .is_none()
        {
            self.set_notice("No tab to detach.".into());
            return;
        }
        if ctx.embed_viewports() {
            self.set_notice("Could not open a detached window.".into());
            return;
        }

        let index = self.workspace.active;
        self.workspace.freeze_tab_name(index);
        let Some(tab) = self.workspace.take_terminal_tab(index) else {
            self.set_notice("Could not detach this tab.".into());
            return;
        };
        let viewport_id = ViewportId::from_hash_of(("rubby-detached-tab", tab.id));
        self.detached_sessions
            .push(DetachedSession { viewport_id, tab });
        self.persist_layout();
        self.clear_notice();
        ctx.request_repaint();
    }

    fn reattach_session(&mut self, index: usize) {
        if index >= self.detached_sessions.len() {
            return;
        }
        let session = self.detached_sessions.remove(index);
        self.workspace.restore_tab(session.tab);
        self.clear_notice();
        self.persist_layout();
    }

    fn fail_detached_session(&mut self, index: usize) {
        self.reattach_session(index);
        self.set_notice("Could not open a detached window.".into());
    }

    fn ensure_connected(&mut self, ctx: &egui::Context) {
        if self.detached {
            return;
        }
        if self.client.as_ref().is_some_and(DaemonClient::is_connected) {
            return;
        }
        if self.connect_rx.is_some() {
            self.poll_connect(ctx);
            return;
        }
        let due = self
            .last_reconnect
            .map(|stamp| stamp.elapsed() >= Duration::from_millis(250))
            .unwrap_or(true);
        if !due {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        self.last_reconnect = Some(std::time::Instant::now());
        self.set_notice("Connecting to rubbyd…".into());
        self.begin_connect(ctx);
    }

    fn begin_connect(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std::sync::mpsc::channel();
        let on_event = ctx.clone();
        let scrollback_lines = self.applied.scrollback_lines;
        std::thread::spawn(move || {
            let wake = on_event.clone();
            let result = DaemonClient::connect_or_spawn(move || wake.request_repaint())
                .and_then(|client| client.attach_and_snapshot(scrollback_lines));
            let _ = tx.send(result);
            on_event.request_repaint();
        });
        self.connect_rx = Some(rx);
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    fn poll_connect(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.connect_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(session)) => {
                self.connect_rx = None;
                self.finish_connect(session);
                ctx.request_repaint();
            }
            Ok(Err(err)) => {
                self.connect_rx = None;
                self.set_notice(format!("Could not reach rubbyd: {err}"));
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.connect_rx = None;
                self.set_notice("Could not reach rubbyd.".into());
            }
        }
    }

    fn finish_connect(&mut self, session: AttachedSession) {
        self.client = Some(session.client);
        self.hydrate_from_daemon(session.panes, session.layout, session.snapshots);
        self.clear_notice();
    }

    fn drain_pty(&mut self, ctx: Option<&egui::Context>) {
        if let Some(ctx) = ctx {
            self.ensure_connected(ctx);
        }
        let mut pending_replies = Vec::new();
        let mut drained_events = 0usize;
        let mut drained_bytes = 0usize;
        const MAX_EVENTS_PER_FRAME: usize = 24;
        const MAX_BYTES_PER_FRAME: usize = 192 * 1024;

        while drained_events < MAX_EVENTS_PER_FRAME && drained_bytes < MAX_BYTES_PER_FRAME {
            let Some(event) = self.client.as_ref().and_then(DaemonClient::try_event) else {
                break;
            };
            drained_events += 1;
            match event {
                Message::OutputBatch {
                    pane_id,
                    seq,
                    bytes,
                } => {
                    drained_bytes = drained_bytes.saturating_add(bytes.len());
                    if let Some(pane) = self.pane_any_mut(pane_id) {
                        let replies = pane.apply_output(seq, &bytes);
                        if !replies.is_empty() {
                            pending_replies.push((pane_id, replies));
                        }
                        let notices = pane.take_notices();
                        for notice in notices {
                            match notice {
                                TerminalNotice::Title(_) | TerminalNotice::ResetTitle => {}
                                TerminalNotice::ClipboardStore(text) => {
                                    if let Some(ctx) = ctx {
                                        ctx.copy_text(text);
                                    }
                                }
                                TerminalNotice::Bell => {}
                            }
                        }
                    }
                }
                Message::PaneStatus { pane: info } => {
                    if let Some(pane) = self.pane_any_mut(info.pane_id) {
                        pane.status = info.status;
                        pane.exited = info.exited;
                        pane.error = info.error;
                        pane.foreground = info.foreground;
                        if info.cwd.is_some() {
                            pane.cwd = info.cwd;
                        }
                        if !info.title.trim().is_empty()
                            && (pane.title.trim().is_empty() || pane.title == pane.badge)
                        {
                            pane.title = info.title;
                        }
                    }
                }
                _ => {}
            }
        }

        if (drained_events >= MAX_EVENTS_PER_FRAME || drained_bytes >= MAX_BYTES_PER_FRAME)
            && let Some(ctx) = ctx
        {
            ctx.request_repaint();
        }

        if let Some(client) = self.client.as_mut() {
            for (pane_id, replies) in pending_replies {
                client.send_input(pane_id, replies);
            }
        }

        let _ = ctx;

        if self.workspace.settings_active() {
            self.title = "Rubby — Settings".into();
        } else if self.workspace.active_tab().is_some() {
            self.title = format!(
                "Rubby — {}",
                self.workspace.tab_display_name(self.workspace.active)
            );
        } else {
            self.title = "Rubby".into();
        }
    }

    fn apply_live_settings(&mut self, ctx: &egui::Context) {
        let live = self.draft.clone().sanitized();
        if live == self.applied {
            return;
        }
        if live.theme != self.applied.theme || live.opacity != self.applied.opacity {
            apply_theme(ctx, &live);
        }
        if live.font_family != self.applied.font_family {
            apply_font_family(ctx, &live.font_family);
        }
        if live.theme != self.applied.theme {
            self.for_each_pane_any_mut(|pane| pane.apply_theme(live.theme));
        }
        if live.scrollback_lines != self.applied.scrollback_lines {
            self.for_each_pane_any_mut(|pane| pane.apply_scrollback(live.scrollback_lines));
        }
        if live.cursor_style != self.applied.cursor_style {
            self.for_each_pane_any_mut(|pane| pane.apply_cursor(live.cursor_style));
        }
        if live.opacity != self.applied.opacity {
            ctx.send_viewport_cmd(ViewportCommand::Transparent(live.opacity < 0.999));
        }
        self.applied = live;
    }

    fn handle_shortcuts(&mut self, ui: &egui::Ui) -> bool {
        let mut consumed = false;
        ui.input(|input| {
            for event in &input.events {
                if let egui::Event::Key {
                    key: Key::Comma,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.command
                {
                    consumed = true;
                }
                if (self.workspace.settings_active() || self.picker_open)
                    && matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Escape,
                            pressed: true,
                            ..
                        }
                    )
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::T,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.command
                    && modifiers.shift
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::B,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                    && !modifiers.shift
                    && !modifiers.alt
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::F,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                    && !modifiers.shift
                    && !modifiers.alt
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::P,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                    && modifiers.shift
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::F3,
                    pressed: true,
                    ..
                } = event
                    && self.search.open
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                    && modifiers.shift
                    && matches!(key, Key::W | Key::D | Key::E | Key::Delete)
                {
                    consumed = true;
                }
                if let egui::Event::Key {
                    key: Key::Delete,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.alt
                    && !modifiers.ctrl
                {
                    consumed = true;
                }
            }
        });

        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::Comma)) {
            self.open_settings();
            return true;
        }
        if ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(Key::T)) {
            self.toggle_picker();
            return true;
        }
        if ui.input(|i| {
            i.modifiers.ctrl && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(Key::B)
        }) {
            self.toggle_sidebar();
            return true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::P)) {
            self.toggle_palette();
            return true;
        }
        if ui.input(|i| {
            i.modifiers.ctrl && !i.modifiers.shift && !i.modifiers.alt && i.key_pressed(Key::F)
        }) {
            self.open_search_for_focused();
            return true;
        }
        if self.search.open && ui.input(|i| i.key_pressed(Key::F3)) {
            if ui.input(|i| i.modifiers.shift) {
                self.jump_search(true);
            } else {
                self.jump_search(false);
            }
            return true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Tab)) {
            let reverse = ui.input(|i| i.modifiers.shift);
            self.workspace.cycle(reverse);
            return true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::W)) {
            self.close_focused_session();
            return true;
        }
        if ui.input(|i| {
            i.key_pressed(Key::Delete)
                && ((i.modifiers.ctrl && i.modifiers.shift)
                    || (i.modifiers.alt && !i.modifiers.ctrl))
        }) {
            if !self.workspace.settings_active() && !self.picker_open {
                self.close_focused_session();
            }
            return true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::D)) {
            self.open_split_picker(SplitDir::Horizontal);
            return true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::E)) {
            self.open_split_picker(SplitDir::Vertical);
            return true;
        }
        if self.workspace.settings_active() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.close_settings();
            return true;
        }
        if self.picker_open && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.close_picker();
            return true;
        }
        if self.layout_save_open && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.layout_save_open = false;
            return true;
        }
        if self.layout_delete_confirm.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.layout_delete_confirm = None;
            return true;
        }
        if self.tab_rename.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.tab_rename = None;
            self.rename_input_lock = true;
            return true;
        }
        if self.sidebar.renaming_layout() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.sidebar.cancel_layout_rename();
            self.rename_input_lock = true;
            return true;
        }
        if self.tab_rename.is_none()
            && !self.sidebar.renaming_layout()
            && !self.layout_save_open
            && !self.picker_open
            && ui.input(|i| i.key_pressed(Key::F2))
        {
            self.begin_tab_rename(self.workspace.active);
            return true;
        }
        if self.layout_menu_open && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.layout_menu_open = false;
            return true;
        }
        if self.palette.open && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.palette.close();
            return true;
        }
        if self.search.open && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.search.close();
            return true;
        }
        if self.export_dialog.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.export_dialog = None;
            return true;
        }
        if self.copy_tail_dialog.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.copy_tail_dialog = None;
            return true;
        }
        if self.claude_menu.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.claude_menu = None;
            return true;
        }
        consumed
    }

    fn overlay_blocks_terminal(&self) -> bool {
        self.workspace.settings_active()
            || self.picker_open
            || self.layout_save_open
            || self.layout_delete_confirm.is_some()
            || self.tab_rename.is_some()
            || self.sidebar.renaming_layout()
            || self.rename_input_lock
            || self.layout_menu_open
            || self.pane_drag.is_some()
            || self.search.open
            || self.palette.open
            || self.export_dialog.is_some()
            || self.copy_tail_dialog.is_some()
            || self.claude_menu.is_some()
            || self.split_drag.is_some()
    }

    fn toggle_palette(&mut self) {
        if self.palette.open {
            self.palette.close();
        } else {
            self.search.close();
            self.palette.open();
        }
    }

    fn open_search_for_focused(&mut self) {
        if self.workspace.settings_active() {
            return;
        }
        let pane_id = self
            .workspace
            .active_tab()
            .map(|tab| tab.focused_pane_id())
            .filter(|id| *id != 0);
        let Some(pane_id) = pane_id else {
            self.set_notice("Open a terminal to search its scrollback.".into());
            return;
        };
        self.palette.close();
        self.search.open_for(pane_id);
        self.refresh_search_matches();
    }

    fn refresh_search_matches(&mut self) {
        if !self.search.open {
            return;
        }
        let query = self.search.query.clone();
        let pane_id = self.search.pane_id;
        let matches = self
            .pane_any(pane_id)
            .map(|pane| pane.terminal.find_matches(&query))
            .unwrap_or_default();
        self.search.matches = matches;
        if self.search.current >= self.search.matches.len() {
            self.search.current = 0;
        }
        if let Some(found) = self.search.current_match()
            && let Some(pane) = self.pane_any_mut(pane_id)
        {
            pane.terminal.reveal_line(found.start_line);
        }
    }

    fn jump_search(&mut self, reverse: bool) {
        if self.search.matches.is_empty() {
            return;
        }
        let len = self.search.matches.len();
        self.search.current = if reverse {
            (self.search.current + len - 1) % len
        } else {
            (self.search.current + 1) % len
        };
        if let Some(found) = self.search.current_match()
            && let Some(pane) = self.pane_any_mut(self.search.pane_id)
        {
            pane.terminal.reveal_line(found.start_line);
        }
    }

    fn handle_search_action(&mut self, action: SearchAction) {
        match action {
            SearchAction::None => {}
            SearchAction::QueryChanged => {
                self.search.current = 0;
                self.refresh_search_matches();
            }
            SearchAction::Next => self.jump_search(false),
            SearchAction::Prev => self.jump_search(true),
            SearchAction::Close => self.search.close(),
        }
    }

    fn copy_pane_tail(&mut self, ctx: &egui::Context, pane_id: u64, count: usize) {
        let Some(text) = self
            .pane_any(pane_id)
            .map(|pane| pane.terminal.tail_text(count))
        else {
            self.set_notice("That pane is no longer open.".into());
            return;
        };
        if text.is_empty() {
            self.set_notice("Nothing to copy from this pane.".into());
            return;
        }
        ctx.copy_text(text);
        self.set_notice(format!("Copied the last {count} lines."));
    }

    fn open_copy_tail_dialog(&mut self, pane_id: u64) {
        self.copy_tail_dialog = Some(CopyTailDialog {
            pane_id,
            count: "50".into(),
            focus: true,
        });
    }

    fn open_export_dialog(&mut self, pane_id: u64) {
        self.export_dialog = Some(ExportDialog {
            pane_id,
            path: default_export_path(),
            focus: true,
        });
    }

    fn confirm_export_scrollback(&mut self) {
        let Some(dialog) = self.export_dialog.clone() else {
            return;
        };
        let path = dialog.path.trim();
        if path.is_empty() {
            self.set_notice("Choose a file path for the log export.".into());
            return;
        }
        let Some(text) = self
            .pane_any(dialog.pane_id)
            .map(|pane| pane.terminal.scrollback_text())
        else {
            self.set_notice("That pane is no longer open.".into());
            self.export_dialog = None;
            return;
        };
        match std::fs::write(path, text) {
            Ok(()) => {
                self.set_notice(format!("Exported scrollback to {path}"));
                self.export_dialog = None;
            }
            Err(err) => self.set_notice(format!("Could not write {path}: {err}")),
        }
    }

    fn apply_theme_preset(&mut self, ctx: &egui::Context, theme: ThemePreset) {
        self.draft.theme = theme;
        self.saved.theme = theme;
        self.applied.theme = theme;
        apply_theme(ctx, &self.applied);
        self.for_each_pane_any_mut(|pane| pane.apply_theme(theme));
        let _ = self.saved.save();
        self.set_notice(format!("Theme set to {}.", theme.label()));
    }

    fn palette_items(&self) -> Vec<PaletteItem> {
        let mut items = Vec::new();
        for (index, tab) in self.workspace.tabs.iter().enumerate() {
            if tab.is_settings() {
                continue;
            }
            items.push(PaletteItem {
                label: format!("Switch to {}", self.workspace.tab_display_name(index)),
                hint: "Tab".into(),
                command: PaletteCommand::SwitchTab { tab_id: tab.id },
            });
        }
        for layout in &self.saved_layouts.layouts {
            items.push(PaletteItem {
                label: format!("Load layout {}", layout.name),
                hint: "Saved layout".into(),
                command: PaletteCommand::LoadLayout {
                    id: layout.id.clone(),
                },
            });
        }
        for theme in ThemePreset::ALL {
            items.push(PaletteItem {
                label: format!("Theme: {}", theme.label()),
                hint: "Appearance".into(),
                command: PaletteCommand::SetTheme(theme),
            });
        }
        items.push(PaletteItem {
            label: if self.broadcast_input {
                "Turn broadcast off".into()
            } else {
                "Turn broadcast on".into()
            },
            hint: "Send typing to every pane in the tab".into(),
            command: PaletteCommand::ToggleBroadcast,
        });
        items.push(PaletteItem {
            label: "Detach current tab".into(),
            hint: "Move the tab into a new window".into(),
            command: PaletteCommand::DetachTab,
        });
        items.push(PaletteItem {
            label: "Open Settings".into(),
            hint: "Ctrl+,".into(),
            command: PaletteCommand::OpenSettings,
        });
        items.push(PaletteItem {
            label: "Toggle sidebar".into(),
            hint: "Ctrl+B".into(),
            command: PaletteCommand::ToggleSidebar,
        });
        items.push(PaletteItem {
            label: "New session".into(),
            hint: "Ctrl+Shift+T".into(),
            command: PaletteCommand::NewSession,
        });
        items.push(PaletteItem {
            label: "Search scrollback".into(),
            hint: "Ctrl+F".into(),
            command: PaletteCommand::SearchScrollback,
        });
        items.push(PaletteItem {
            label: "Copy last N lines".into(),
            hint: "Focused pane".into(),
            command: PaletteCommand::CopyTail,
        });
        items.push(PaletteItem {
            label: "Export scrollback".into(),
            hint: "Save a .log file".into(),
            command: PaletteCommand::ExportScrollback,
        });
        items
    }

    fn run_palette_command(&mut self, ctx: &egui::Context, command: PaletteCommand) {
        self.palette.close();
        match command {
            PaletteCommand::SwitchTab { tab_id } => {
                if let Some(index) = self.workspace.tabs.iter().position(|tab| tab.id == tab_id) {
                    self.workspace.activate(index);
                }
            }
            PaletteCommand::LoadLayout { id } => self.load_saved_layout(&id),
            PaletteCommand::SetTheme(theme) => self.apply_theme_preset(ctx, theme),
            PaletteCommand::ToggleBroadcast => {
                self.broadcast_input = !self.broadcast_input;
                self.set_notice(if self.broadcast_input {
                    "Broadcast is on: typing goes to every pane in this tab.".into()
                } else {
                    "Broadcast is off.".into()
                });
            }
            PaletteCommand::DetachTab => self.detach_active_tab(ctx),
            PaletteCommand::OpenSettings => self.open_settings(),
            PaletteCommand::ToggleSidebar => self.toggle_sidebar(),
            PaletteCommand::NewSession => self.open_picker(),
            PaletteCommand::SearchScrollback => self.open_search_for_focused(),
            PaletteCommand::CopyTail => {
                if let Some(pane_id) = self
                    .workspace
                    .active_tab()
                    .map(|tab| tab.focused_pane_id())
                    .filter(|id| *id != 0)
                {
                    self.open_copy_tail_dialog(pane_id);
                }
            }
            PaletteCommand::ExportScrollback => {
                if let Some(pane_id) = self
                    .workspace
                    .active_tab()
                    .map(|tab| tab.focused_pane_id())
                    .filter(|id| *id != 0)
                {
                    self.open_export_dialog(pane_id);
                }
            }
        }
    }

    fn open_hovered_link(&mut self, pane_id: u64) -> bool {
        let Some((_, hit)) = self.hovered_link.as_ref().filter(|(id, _)| *id == pane_id) else {
            return false;
        };
        let cwd = self.pane_any(pane_id).and_then(|pane| pane.cwd.clone());
        match links::open_link(&hit.link, cwd.as_deref(), &self.saved.editor_command) {
            Ok(message) => self.set_notice(message),
            Err(err) => self.set_notice(err),
        }
        true
    }

    fn open_settings(&mut self) {
        self.close_picker();
        let already_open = self.workspace.settings_index().is_some();
        self.workspace.open_or_focus_settings();
        if !already_open {
            self.draft = self.saved.clone();
            self.settings_status = None;
        }
    }

    fn close_settings(&mut self) {
        if let Some(index) = self.workspace.settings_index() {
            let _ = self.workspace.close_tab(index);
        }
        self.draft = self.saved.clone();
        self.settings_status = None;
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        self.saved.sidebar_open = self.sidebar_open;
        self.draft.sidebar_open = self.sidebar_open;
        self.applied.sidebar_open = self.sidebar_open;
        let _ = self.saved.save();
    }

    fn handle_sidebar_action(&mut self, action: SidebarAction) {
        match action {
            SidebarAction::None => {}
            SidebarAction::OpenProject { cwd } => self.open_or_focus_project(&cwd),
            SidebarAction::OpenProjectInEditor { cwd } => self.open_project_in_editor(&cwd),
            SidebarAction::FocusPane { pane_id } => self.focus_any_pane(pane_id),
            SidebarAction::SaveLayout => self.open_layout_save(),
            SidebarAction::LoadLayout { id } => self.load_saved_layout(&id),
            SidebarAction::DeleteLayout { id } => self.ask_delete_saved_layout(&id),
            SidebarAction::RenameLayout { id, name } => self.rename_saved_layout(&id, &name),
        }
    }

    fn rename_saved_layout(&mut self, id: &str, name: &str) {
        match self.saved_layouts.rename(id, name) {
            Ok(name) => match self.saved_layouts.save() {
                Ok(_) => self.set_notice(format!("Renamed to {name}.")),
                Err(err) => self.set_notice(err),
            },
            Err(err) => self.set_notice(err),
        }
        self.rename_input_lock = true;
    }

    fn open_layout_save(&mut self) {
        if self.workspace.terminal_tab_count() == 0 {
            self.set_notice("Open a terminal before saving a layout.".into());
            return;
        }
        self.layout_save_name = saved_layouts::default_layout_name(&self.workspace);
        self.layout_save_open = true;
        self.layout_save_focus = true;
        self.layout_menu_open = false;
    }

    fn confirm_layout_save(&mut self) {
        let name = self.layout_save_name.trim().to_string();
        let Some(layout) = saved_layouts::capture_workspace(&self.workspace, name.clone()) else {
            self.set_notice("Nothing to save.".into());
            self.layout_save_open = false;
            return;
        };
        self.saved_layouts.upsert(layout);
        let saved_id = self
            .saved_layouts
            .layouts
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(&name))
            .map(|item| item.id.clone());
        if let Some(saved_id) = saved_id {
            let tab_ids = self
                .workspace
                .tabs
                .iter()
                .filter(|tab| tab.terminal_tab().is_some())
                .map(|tab| tab.id)
                .collect();
            self.remember_open_layout(&saved_id, tab_ids);
        }
        match self.saved_layouts.save() {
            Ok(_) => self.set_notice("Layout saved.".into()),
            Err(err) => self.set_notice(err),
        }
        self.layout_save_open = false;
    }

    fn ask_delete_saved_layout(&mut self, id: &str) {
        let Some(layout) = self.saved_layouts.get(id) else {
            self.set_notice("That layout is no longer saved.".into());
            return;
        };
        self.layout_delete_confirm = Some(LayoutDeleteConfirm {
            id: layout.id.clone(),
            name: layout.name.clone(),
        });
        self.layout_menu_open = false;
    }

    fn delete_saved_layout(&mut self, id: &str) {
        self.kill_parked_layout(id);
        self.saved_layouts.remove(id);
        self.open_layouts.retain(|(layout_id, _)| layout_id != id);
        if self.active_layout_id.as_deref() == Some(id) {
            self.active_layout_id = None;
        }
        match self.saved_layouts.save() {
            Ok(_) => self.set_notice("Layout removed.".into()),
            Err(err) => self.set_notice(err),
        }
        self.layout_delete_confirm = None;
    }

    fn load_saved_layout(&mut self, id: &str) {
        let Some(layout) = self.saved_layouts.get(id).cloned() else {
            self.set_notice("That layout is no longer saved.".into());
            return;
        };
        if self.current_workspace_matches_layout(&layout) {
            if let Some(tab_ids) = self.open_layout_tab_ids(&layout) {
                self.focus_layout_tabs(&tab_ids);
                self.remember_open_layout(&layout.id, tab_ids);
            }
            self.layout_menu_open = false;
            self.set_notice(format!("Switched to {}", layout.name));
            return;
        }
        if let Some(tab_ids) = self.live_layout_tab_ids(&layout) {
            self.adopt_layout_tabs(&tab_ids);
            self.remember_open_layout(&layout.id, tab_ids);
            self.layout_menu_open = false;
            self.set_notice(format!("Loaded {}", layout.name));
            self.persist_layout();
            return;
        }
        self.kill_parked_layout(&layout.id);
        self.close_workspace_terminals();
        if let Err(err) = self.restore_named_layout(&layout) {
            self.set_notice(err);
            if self.workspace.terminal_tab_count() == 0 {
                self.spawn_default_pane();
            }
            return;
        }
        self.layout_menu_open = false;
        self.set_notice(format!("Loaded {}", layout.name));
    }

    fn current_workspace_matches_layout(&self, layout: &SavedLayout) -> bool {
        let detached: Vec<&Tab> = self
            .detached_sessions
            .iter()
            .map(|session| &session.tab)
            .collect();
        saved_layouts::workspace_matches_layout(&self.workspace, &detached, layout)
    }

    fn close_workspace_terminals(&mut self) {
        let mut ids = Vec::new();
        let detached: Vec<DetachedSession> = self.detached_sessions.drain(..).collect();
        for session in detached {
            if let Some(layout_id) = self.layout_id_for_tab(&session.tab) {
                self.parked_sessions.push(ParkedSession {
                    layout_id,
                    tab: session.tab,
                });
            } else if let Some(term) = session.tab.terminal_tab() {
                ids.extend(term.panes.iter().map(|pane| pane.id));
            }
        }
        let terminal_indices: Vec<usize> = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.terminal_tab().is_some())
            .map(|(index, _)| index)
            .collect();
        for index in terminal_indices.into_iter().rev() {
            if self.park_tab_if_saved_layout_quiet(index) {
                continue;
            }
            ids.extend(self.workspace.close_tab(index));
        }
        if !ids.is_empty() {
            self.close_remote_panes(ids);
        } else {
            self.persist_layout();
        }
        self.open_layouts.clear();
        self.active_layout_id = None;
    }

    fn restore_named_layout(&mut self, layout: &SavedLayout) -> Result<(), String> {
        if layout.tabs.is_empty() {
            return Err("Saved layout has no tabs.".into());
        }
        let before: Vec<u64> = self.workspace.tabs.iter().map(|tab| tab.id).collect();
        let (cols, rows) = self
            .workspace
            .active_tab()
            .and_then(|tab| tab.focused_pane())
            .map(|pane| pane.last_grid)
            .unwrap_or((DEFAULT_COLS, DEFAULT_ROWS));
        for saved_tab in &layout.tabs {
            self.restore_saved_tab(saved_tab, cols.max(2), rows.max(1))?;
        }
        let tab_ids = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| !before.contains(&tab.id) && tab.terminal_tab().is_some())
            .map(|tab| tab.id)
            .collect();
        self.remember_open_layout(&layout.id, tab_ids);
        self.persist_layout();
        Ok(())
    }

    fn remember_open_layout(&mut self, id: &str, tab_ids: Vec<u64>) {
        self.open_layouts.retain(|(layout_id, _)| layout_id != id);
        self.open_layouts.push((id.to_string(), tab_ids));
        self.active_layout_id = Some(id.to_string());
    }

    fn open_layout_tab_ids(&self, layout: &SavedLayout) -> Option<Vec<u64>> {
        if let Some((_, tab_ids)) = self
            .open_layouts
            .iter()
            .find(|(layout_id, _)| layout_id == &layout.id)
        {
            let live: Vec<u64> = tab_ids
                .iter()
                .copied()
                .filter(|tab_id| self.tab_is_open(*tab_id))
                .collect();
            if live.len() == tab_ids.len() && !live.is_empty() {
                return Some(live);
            }
        }
        let extra = self.extra_layout_tabs();
        saved_layouts::find_open_layout_tabs(&self.workspace, &extra, layout)
    }

    fn extra_layout_tabs(&self) -> Vec<&Tab> {
        self.detached_sessions
            .iter()
            .map(|session| &session.tab)
            .chain(self.parked_sessions.iter().map(|session| &session.tab))
            .collect()
    }

    fn live_layout_tab_ids(&self, layout: &SavedLayout) -> Option<Vec<u64>> {
        let extra = self.extra_layout_tabs();
        saved_layouts::find_layout_tabs(&self.workspace, &extra, layout)
    }

    fn tab_is_open(&self, tab_id: u64) -> bool {
        self.workspace.tabs.iter().any(|tab| tab.id == tab_id)
            || self
                .detached_sessions
                .iter()
                .any(|session| session.tab.id == tab_id)
    }

    fn layout_id_for_tab(&self, tab: &Tab) -> Option<String> {
        if let Some((layout_id, _)) = self
            .open_layouts
            .iter()
            .find(|(_, tab_ids)| tab_ids.contains(&tab.id))
        {
            return Some(layout_id.clone());
        }
        let term = tab.terminal_tab()?;
        self.saved_layouts.layouts.iter().find_map(|layout| {
            layout
                .tabs
                .iter()
                .any(|saved| saved_layouts::tab_matches(term, saved))
                .then(|| layout.id.clone())
        })
    }

    fn close_tab_index(&mut self, index: usize) {
        let closing_settings = self
            .workspace
            .tabs
            .get(index)
            .is_some_and(|tab| tab.is_settings());
        if closing_settings {
            let _ = self.workspace.close_tab(index);
            self.draft = self.saved.clone();
            self.settings_status = None;
            return;
        }
        if self.park_tab_if_saved_layout(index, true) {
            return;
        }
        let ids = self.workspace.close_tab(index);
        self.close_remote_panes(ids);
        self.prune_claude_links();
    }

    fn park_tab_if_saved_layout(&mut self, index: usize, announce: bool) -> bool {
        let Some(tab) = self.workspace.tabs.get(index) else {
            return false;
        };
        let Some(layout_id) = self.layout_id_for_tab(tab) else {
            return false;
        };
        let Some(tab) = self.workspace.take_terminal_tab(index) else {
            return false;
        };
        self.parked_sessions.push(ParkedSession { layout_id, tab });
        self.persist_layout();
        if announce {
            self.set_notice("Tab closed. Open the layout to restore it.".into());
        }
        true
    }

    fn park_tab_if_saved_layout_quiet(&mut self, index: usize) -> bool {
        self.park_tab_if_saved_layout(index, false)
    }

    fn adopt_layout_tabs(&mut self, tab_ids: &[u64]) {
        let parked_ids: Vec<u64> = tab_ids
            .iter()
            .copied()
            .filter(|tab_id| {
                self.parked_sessions
                    .iter()
                    .any(|session| session.tab.id == *tab_id)
            })
            .collect();
        for tab_id in parked_ids {
            if let Some(index) = self
                .parked_sessions
                .iter()
                .position(|session| session.tab.id == tab_id)
            {
                let session = self.parked_sessions.remove(index);
                self.workspace.restore_tab(session.tab);
            }
        }
        self.focus_layout_tabs(tab_ids);
        let extra_indices: Vec<usize> = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.terminal_tab().is_some() && !tab_ids.contains(&tab.id))
            .map(|(index, _)| index)
            .collect();
        let mut kill_ids = Vec::new();
        for index in extra_indices.into_iter().rev() {
            if self.park_tab_if_saved_layout_quiet(index) {
                continue;
            }
            kill_ids.extend(self.workspace.close_tab(index));
        }
        let extra_detached: Vec<usize> = self
            .detached_sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| !tab_ids.contains(&session.tab.id))
            .map(|(index, _)| index)
            .collect();
        for index in extra_detached.into_iter().rev() {
            let session = self.detached_sessions.remove(index);
            if let Some(layout_id) = self.layout_id_for_tab(&session.tab) {
                self.parked_sessions.push(ParkedSession {
                    layout_id,
                    tab: session.tab,
                });
            } else if let Some(term) = session.tab.terminal_tab() {
                kill_ids.extend(term.panes.iter().map(|pane| pane.id));
            }
        }
        if !kill_ids.is_empty() {
            self.close_remote_panes(kill_ids);
        }
        if let Some(tab_id) = tab_ids.first()
            && let Some(index) = self.workspace.tabs.iter().position(|tab| tab.id == *tab_id)
        {
            self.workspace.activate(index);
        }
    }

    fn kill_parked_layout(&mut self, layout_id: &str) {
        let mut ids = Vec::new();
        self.parked_sessions.retain(|session| {
            if session.layout_id == layout_id {
                if let Some(term) = session.tab.terminal_tab() {
                    ids.extend(term.panes.iter().map(|pane| pane.id));
                }
                false
            } else {
                true
            }
        });
        if !ids.is_empty() {
            self.close_remote_panes(ids);
        } else {
            self.save_parked_sessions();
        }
    }

    fn parked_sessions_path() -> std::path::PathBuf {
        saved_layouts::saved_layouts_path()
            .parent()
            .map(|dir| dir.join("parked_sessions.json"))
            .unwrap_or_else(|| std::path::PathBuf::from("parked_sessions.json"))
    }

    fn save_parked_sessions(&self) {
        let file = ParkedSessionsFile {
            sessions: self
                .parked_sessions
                .iter()
                .map(|session| ParkedSessionRef {
                    layout_id: session.layout_id.clone(),
                    tab_id: session.tab.id,
                })
                .collect(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&file) {
            let _ = std::fs::write(Self::parked_sessions_path(), json);
        }
    }

    fn restore_parked_sessions(&mut self) {
        let path = Self::parked_sessions_path();
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(file) = serde_json::from_str::<ParkedSessionsFile>(&text) else {
            return;
        };
        for item in file.sessions {
            if self
                .parked_sessions
                .iter()
                .any(|session| session.tab.id == item.tab_id)
            {
                continue;
            }
            if let Some(tab) = self.workspace.take_tab_by_id(item.tab_id) {
                self.parked_sessions.push(ParkedSession {
                    layout_id: item.layout_id,
                    tab,
                });
            }
        }
    }

    fn sync_open_layouts_from_workspace(&mut self) {
        let layouts = self.saved_layouts.layouts.clone();
        for layout in layouts {
            if let Some(tab_ids) = self.live_layout_tab_ids(&layout)
                && tab_ids
                    .iter()
                    .all(|tab_id| self.tab_is_open(*tab_id) || self.tab_is_parked(*tab_id))
            {
                self.remember_open_layout(&layout.id, tab_ids);
            }
        }
    }

    fn tab_is_parked(&self, tab_id: u64) -> bool {
        self.parked_sessions
            .iter()
            .any(|session| session.tab.id == tab_id)
    }

    fn focus_layout_tabs(&mut self, tab_ids: &[u64]) {
        let detached_ids: Vec<u64> = tab_ids
            .iter()
            .copied()
            .filter(|tab_id| {
                self.detached_sessions
                    .iter()
                    .any(|session| session.tab.id == *tab_id)
            })
            .collect();
        for tab_id in detached_ids {
            if let Some(index) = self
                .detached_sessions
                .iter()
                .position(|session| session.tab.id == tab_id)
            {
                self.reattach_session(index);
            }
        }
        if let Some(tab_id) = tab_ids.first()
            && let Some(index) = self.workspace.tabs.iter().position(|tab| tab.id == *tab_id)
        {
            self.workspace.activate(index);
            self.workspace.tile_all = false;
        }
    }

    fn restore_saved_tab(&mut self, saved: &SavedTab, cols: u16, rows: u16) -> Result<(), String> {
        if saved.panes.is_empty() {
            return Ok(());
        }
        let first_old = saved_layouts::first_leaf(&saved.layout).unwrap_or(saved.panes[0].id);
        let first = saved
            .panes
            .iter()
            .find(|pane| pane.id == first_old)
            .unwrap_or(&saved.panes[0]);
        let first_id = self.spawn_saved_pane(SplitTarget::NewTab, cols, rows, first)?;
        let mut id_map = vec![(first.id, first_id)];
        for pane in &saved.panes {
            if pane.id == first.id {
                continue;
            }
            let new_id = self.spawn_saved_pane(
                SplitTarget::SplitRight {
                    target_pane_id: first_id,
                },
                cols,
                rows,
                pane,
            )?;
            id_map.push((pane.id, new_id));
        }
        if let Some(tab) = self.workspace.active_tab_mut()
            && let Some(term) = tab.terminal_tab_mut()
        {
            saved_layouts::apply_saved_tab_meta(term, saved, &id_map);
        }
        Ok(())
    }

    fn spawn_saved_pane(
        &mut self,
        target: SplitTarget,
        cols: u16,
        rows: u16,
        pane: &SavedPane,
    ) -> Result<u64, String> {
        let id = self.spawn_pane_ex(
            target,
            cols,
            rows,
            pane.command.clone(),
            pane.args.clone(),
            pane.badge.clone(),
            pane.cwd.clone(),
            false,
        )?;
        if let Some(live) = self.workspace.pane_mut(id) {
            live.env_tag = pane.env_tag;
        }
        Ok(id)
    }

    fn open_or_focus_project(&mut self, cwd: &str) {
        if let Some((tab_index, pane_id)) = self.workspace.find_pane_in_cwd(cwd) {
            self.workspace.focus_pane(tab_index, pane_id);
            self.workspace.tile_all = false;
            return;
        }
        if let Some(index) = self.detached_sessions.iter().position(|session| {
            session.tab.terminal_tab().is_some_and(|term| {
                term.panes.iter().any(|pane| {
                    pane.cwd
                        .as_deref()
                        .is_some_and(|value| sidebar::cwd_eq(value, cwd))
                })
            })
        }) {
            self.reattach_session(index);
            if let Some((tab_index, pane_id)) = self.workspace.find_pane_in_cwd(cwd) {
                self.workspace.focus_pane(tab_index, pane_id);
            }
            return;
        }
        let badge = tabs::badge_for_shell(&self.saved.default_shell);
        let command = self.saved.default_shell.clone();
        let args = tabs::default_shell_args(&command);
        let (cols, rows) = self
            .workspace
            .active_tab()
            .and_then(|tab| tab.focused_pane())
            .map(|pane| pane.last_grid)
            .unwrap_or((DEFAULT_COLS, DEFAULT_ROWS));
        if let Err(err) = self.spawn_pane(
            SplitTarget::NewTab,
            cols,
            rows,
            command,
            args,
            badge,
            Some(cwd.to_string()),
        ) {
            self.set_notice(err);
        } else {
            self.clear_notice();
        }
    }

    fn focus_any_pane(&mut self, pane_id: u64) {
        if let Some(tab_index) = self.workspace.tab_index_for_pane(pane_id) {
            self.workspace.focus_pane(tab_index, pane_id);
            self.workspace.tile_all = false;
            return;
        }
        if let Some(index) = self.detached_sessions.iter().position(|session| {
            session
                .tab
                .terminal_tab()
                .is_some_and(|term| term.panes.iter().any(|pane| pane.id == pane_id))
        }) {
            self.reattach_session(index);
            if let Some(tab_index) = self.workspace.tab_index_for_pane(pane_id) {
                self.workspace.focus_pane(tab_index, pane_id);
            }
        }
    }

    fn toggle_picker(&mut self) {
        if self.picker_open {
            self.close_picker();
        } else {
            self.open_picker();
        }
    }

    fn open_picker(&mut self) {
        self.open_picker_for(SplitTarget::NewTab, None);
    }

    fn open_split_picker(&mut self, dir: SplitDir) {
        if self.workspace.settings_active() {
            return;
        }
        let Some(pane_id) = self.workspace.active_tab().map(|tab| tab.focused_pane_id()) else {
            return;
        };
        if pane_id == 0 {
            return;
        }
        let target = match dir {
            SplitDir::Horizontal => SplitTarget::SplitRight {
                target_pane_id: pane_id,
            },
            SplitDir::Vertical => SplitTarget::SplitDown {
                target_pane_id: pane_id,
            },
        };
        let anchor = self.pane_rect(pane_id);
        self.open_picker_for(target, anchor);
    }

    fn open_picker_for(&mut self, target: SplitTarget, anchor: Option<Rect>) {
        self.profiles = profiles::detect_profiles();
        self.picker = PickerState::for_target(target, anchor);
        self.picker_open = true;
    }

    fn pane_rect(&self, pane_id: u64) -> Option<Rect> {
        self.workspace
            .visible_layout(self.content_rect)
            .into_iter()
            .find(|(_, id, _)| *id == pane_id)
            .map(|(_, _, rect)| rect)
    }

    fn close_picker(&mut self) {
        self.picker_open = false;
        self.picker.query.clear();
        self.picker.selected = 0;
        self.picker.target = SplitTarget::NewTab;
        self.picker.anchor = None;
    }

    fn handle_picker_action(&mut self, ctx: &egui::Context, action: PickerAction) {
        match action {
            PickerAction::None => {}
            PickerAction::Close => self.close_picker(),
            PickerAction::Launch(profile) => self.launch_profile(ctx, profile),
        }
    }

    fn launch_profile(&mut self, ctx: &egui::Context, profile: Profile) {
        match profile.kind {
            ProfileKind::SshPlaceholder => {
                self.set_notice("SSH connections will be available in a later phase.".into());
                self.close_picker();
            }
            ProfileKind::Serial => {
                self.set_notice(format!(
                    "Serial {} is available. Serial sessions will be added in a later phase.",
                    profile.command
                ));
                self.close_picker();
            }
            ProfileKind::LocalShell | ProfileKind::Wsl => {
                let target = self.picker.target;
                let (cols, rows) = match target {
                    SplitTarget::SplitRight { target_pane_id }
                    | SplitTarget::SplitDown { target_pane_id } => self
                        .workspace
                        .pane_grid(target_pane_id)
                        .unwrap_or((DEFAULT_COLS, DEFAULT_ROWS)),
                    SplitTarget::NewTab => self
                        .workspace
                        .active_tab()
                        .and_then(|tab| tab.focused_pane())
                        .map(|pane| pane.last_grid)
                        .unwrap_or((DEFAULT_COLS, DEFAULT_ROWS)),
                };
                let badge = tabs::badge_for_profile(&profile.name, &profile.command);
                match self.spawn_pane(
                    target,
                    cols,
                    rows,
                    profile.command.clone(),
                    profile.args.clone(),
                    badge,
                    None,
                ) {
                    Ok(_) => {
                        self.clear_notice();
                        self.close_picker();
                    }
                    Err(err) => {
                        self.set_notice(format!("Failed to launch {}: {err}", profile.name));
                        self.close_picker();
                    }
                }
                let _ = ctx;
            }
        }
    }

    fn close_focused_session(&mut self) {
        if self.workspace.settings_active() {
            self.close_tab_index(self.workspace.active);
            return;
        }
        let tab_index = self.workspace.active;
        let pane_count = self
            .workspace
            .active_tab()
            .and_then(Tab::terminal_tab)
            .map(|term| term.panes.len())
            .unwrap_or(0);
        if pane_count <= 1 {
            self.close_tab_index(tab_index);
            return;
        }
        let ids = self.workspace.close_focused();
        self.close_remote_panes(ids);
    }

    fn close_pane(&mut self, tab_index: usize, pane_id: u64) {
        let pane_count = self
            .workspace
            .tabs
            .get(tab_index)
            .and_then(Tab::terminal_tab)
            .map(|term| term.panes.len())
            .unwrap_or(0);
        if pane_count <= 1 {
            self.close_tab_index(tab_index);
        } else {
            let ids = self.workspace.close_pane(tab_index, pane_id);
            self.close_remote_panes(ids);
            self.clear_notice();
        }
        if self.pane_drag == Some(pane_id) {
            self.pane_drag = None;
        }
        if self.selecting_pane == Some(pane_id) {
            self.selecting_pane = None;
        }
        self.prune_claude_links();
    }

    fn logical_cell_at(
        &self,
        pane_id: u64,
        rect: Rect,
        pos: Pos2,
        cell: Vec2,
    ) -> Option<(usize, usize, bool)> {
        let (visual_col, row, right) = cell_at(rect, pos, cell)?;
        let cells = self.pane_any(pane_id)?.terminal.visible_row_cells(row);
        let col = crate::bidi::RowMap::for_cells(&cells).logical_col(visual_col);
        Some((col, row, right))
    }

    fn interact_pane(
        &mut self,
        ui: &mut egui::Ui,
        tab_index: usize,
        pane_id: u64,
        rect: Rect,
        cell: Vec2,
        can_drag: bool,
        focused: bool,
    ) -> Option<PaneMenuAction> {
        let pane_response = ui.interact(
            rect,
            ui.scope_id().with(("pane-hit", pane_id)),
            Sense::CLICK | Sense::DRAG,
        );
        let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
        let over_close = pointer.is_some_and(|pos| pane_close_rect(rect).contains(pos));
        if !over_close
            && (pane_response.clicked()
                || pane_response.secondary_clicked()
                || pane_response.is_pointer_button_down_on())
        {
            self.workspace.focus_pane(tab_index, pane_id);
        }

        let mut action = None;
        pane_response.context_menu(|ui| {
            let has_selection = self
                .workspace
                .pane_mut(pane_id)
                .is_some_and(|pane| pane.terminal.has_selection());
            let can_paste = clipboard::text().is_some();
            if ui
                .add_enabled(has_selection, egui::Button::new("Copy  Ctrl+C"))
                .clicked()
            {
                action = Some(PaneMenuAction::Copy);
                ui.close();
            }
            if ui
                .add_enabled(can_paste, egui::Button::new("Paste  Ctrl+V"))
                .clicked()
            {
                action = Some(PaneMenuAction::Paste);
                ui.close();
            }
            ui.separator();
            if ui.button("Search scrollback (Ctrl+F)").clicked() {
                action = Some(PaneMenuAction::Search);
                ui.close();
            }
            if ui.button("Copy last 50 lines").clicked() {
                action = Some(PaneMenuAction::CopyTail(50));
                ui.close();
            }
            if ui.button("Copy last 200 lines").clicked() {
                action = Some(PaneMenuAction::CopyTail(200));
                ui.close();
            }
            if ui.button("Copy last N lines…").clicked() {
                action = Some(PaneMenuAction::CopyTailPrompt);
                ui.close();
            }
            if ui.button("Export scrollback…").clicked() {
                action = Some(PaneMenuAction::ExportScrollback);
                ui.close();
            }
            ui.separator();
            if ui.button("Split Vertical (Side-by-Side)").clicked() {
                action = Some(PaneMenuAction::SplitVertical);
                ui.close();
            }
            if ui.button("Split Horizontal (Top/Bottom)").clicked() {
                action = Some(PaneMenuAction::SplitHorizontal);
                ui.close();
            }
            ui.separator();
            if ui.button("Close Pane (Ctrl+Shift+Delete)").clicked() {
                action = Some(PaneMenuAction::Close);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Tag pane", |ui| {
                for tag in EnvTag::ALL {
                    if ui.button(tag.label()).clicked() {
                        action = Some(PaneMenuAction::SetPaneTag(Some(tag)));
                        ui.close();
                    }
                }
                if ui.button("Clear").clicked() {
                    action = Some(PaneMenuAction::SetPaneTag(None));
                    ui.close();
                }
            });
            ui.menu_button("Tag tab", |ui| {
                for tag in EnvTag::ALL {
                    if ui.button(tag.label()).clicked() {
                        action = Some(PaneMenuAction::SetTabTag(Some(tag)));
                        ui.close();
                    }
                }
                if ui.button("Clear").clicked() {
                    action = Some(PaneMenuAction::SetTabTag(None));
                    ui.close();
                }
            });
        });

        let handle = pane_drag_handle(rect);
        let over_handle = pointer.is_some_and(|pos| handle.contains(pos));
        let dragging = self.pane_drag == Some(pane_id);
        if can_drag && (over_handle || dragging) {
            ui.ctx().set_cursor_icon(if dragging {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        if can_drag {
            paint_pane_drag_handle(ui, handle, focused, over_handle, dragging);
            if over_handle && !dragging {
                egui::Tooltip::always_open(
                    ui.ctx().clone(),
                    ui.layer_id(),
                    ui.scope_id().with(("pane-drag-tip", pane_id)),
                    handle,
                )
                .show(|ui| {
                    ui.label("Drag to swap panes");
                });
            }
        }
        if pane_response.drag_started()
            && let Some(pos) = ui
                .input(|i| i.pointer.press_origin())
                .or(pane_response.interact_pointer_pos())
                .or(pointer)
        {
            self.workspace.focus_pane(tab_index, pane_id);
            if can_drag && handle.contains(pos) {
                self.pane_drag = Some(pane_id);
                self.selecting_pane = None;
                if let Some(pane) = self.workspace.pane_mut(pane_id) {
                    pane.terminal.clear_selection();
                }
            } else {
                self.selecting_pane = Some(pane_id);
                if let Some((col, row, right)) = self.logical_cell_at(pane_id, rect, pos, cell)
                    && let Some(pane) = self.workspace.pane_mut(pane_id)
                {
                    pane.terminal.begin_selection(col, row, right);
                }
            }
        }
        if self.selecting_pane == Some(pane_id)
            && pane_response.dragged()
            && let Some(pos) = pointer
            && let Some((col, row, right)) = self.logical_cell_at(pane_id, rect, pos, cell)
            && let Some(pane) = self.workspace.pane_mut(pane_id)
        {
            pane.terminal.update_selection(col, row, right);
        }
        let ctrl_down = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        if let Some(pos) = pointer.filter(|pos| rect.contains(*pos))
            && let Some((col, row, _)) = self.logical_cell_at(pane_id, rect, pos, cell)
            && let Some(pane) = self.workspace.pane_mut(pane_id)
        {
            self.hovered_link = pane.terminal.link_at(col, row).map(|hit| (pane_id, hit));
        } else if self
            .hovered_link
            .as_ref()
            .is_some_and(|(id, _)| *id == pane_id)
        {
            self.hovered_link = None;
        }
        if self
            .hovered_link
            .as_ref()
            .is_some_and(|(id, _)| *id == pane_id)
        {
            ui.ctx().set_cursor_icon(if ctrl_down {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Default
            });
        }
        if pane_response.clicked() && !over_close && ctrl_down && self.open_hovered_link(pane_id) {
            // Link opened; keep the current selection untouched.
        } else if pane_response.clicked()
            && !over_close
            && let Some(pane) = self.workspace.pane_mut(pane_id)
        {
            pane.terminal.clear_selection();
        }
        if ui.input(|i| i.pointer.any_released()) && self.selecting_pane == Some(pane_id) {
            self.selecting_pane = None;
        }

        action
    }

    fn paint_pane_drop_preview(&self, ui: &egui::Ui, panes: &[(usize, u64, Rect)], source: u64) {
        let Some(pos) = ui.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos())) else {
            return;
        };
        let Some((_, target, rect)) = panes
            .iter()
            .find(|(_, id, rect)| *id != source && rect.contains(pos))
        else {
            return;
        };
        let drop = drop_action(*rect, pos);
        let highlight = match drop {
            PaneDrop::Swap => *rect,
            PaneDrop::Dock { dir, source_first } => dock_preview_rect(*rect, dir, source_first),
        };
        ui.painter().rect_filled(
            highlight,
            0.0,
            Color32::from_rgba_unmultiplied(0x1F, 0x7A, 0x63, 70),
        );
        ui.painter().rect_stroke(
            highlight,
            0.0,
            Stroke::new(2.0, FOCUS_BORDER),
            StrokeKind::Inside,
        );
        let label = match drop {
            PaneDrop::Swap => "Swap panes",
            PaneDrop::Dock { dir, source_first } => match (dir, source_first) {
                (SplitDir::Horizontal, true) => "Dock left",
                (SplitDir::Horizontal, false) => "Dock right",
                (SplitDir::Vertical, true) => "Dock above",
                (SplitDir::Vertical, false) => "Dock below",
            },
        };
        ui.painter().text(
            highlight.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            Color32::from_rgb(0xE5, 0xE7, 0xEB),
        );
        let _ = target;
    }

    fn finish_pane_drag(&mut self, panes: &[(usize, u64, Rect)], pos: Option<Pos2>) {
        let Some(source) = self.pane_drag.take() else {
            return;
        };
        let Some(pos) = pos else {
            return;
        };
        let Some((_, target, rect)) = panes
            .iter()
            .find(|(_, id, rect)| *id != source && rect.contains(pos))
        else {
            return;
        };
        let moved = match drop_action(*rect, pos) {
            PaneDrop::Swap => self.workspace.swap_panes(source, *target),
            PaneDrop::Dock { dir, source_first } => {
                self.workspace.dock_pane(source, *target, dir, source_first)
            }
        };
        if moved {
            if let Some((tab_index, _, _)) = panes.iter().find(|(_, id, _)| *id == source) {
                self.workspace.focus_pane(*tab_index, source);
            }
            self.persist_layout();
        }
    }

    fn handle_pane_menu(
        &mut self,
        ctx: &egui::Context,
        tab_index: usize,
        pane_id: u64,
        action: PaneMenuAction,
    ) {
        self.workspace.focus_pane(tab_index, pane_id);
        match action {
            PaneMenuAction::Copy => {
                if let Some(text) = self
                    .workspace
                    .pane_mut(pane_id)
                    .and_then(|pane| pane.terminal.selected_text())
                {
                    ctx.copy_text(text);
                }
            }
            PaneMenuAction::Paste => {
                if let Some(text) = clipboard::text() {
                    let ids = if self.broadcast_input {
                        self.active_input_pane_ids()
                    } else {
                        vec![pane_id]
                    };
                    self.send_encoded_to_panes(&ids, |pane| {
                        Some(pane.terminal.encode_paste(&text))
                    });
                }
            }
            PaneMenuAction::SplitVertical => self.open_split_picker(SplitDir::Horizontal),
            PaneMenuAction::SplitHorizontal => self.open_split_picker(SplitDir::Vertical),
            PaneMenuAction::Close => self.close_pane(tab_index, pane_id),
            PaneMenuAction::Search => {
                self.search.open_for(pane_id);
                self.refresh_search_matches();
            }
            PaneMenuAction::CopyTail(count) => self.copy_pane_tail(ctx, pane_id, count),
            PaneMenuAction::CopyTailPrompt => self.open_copy_tail_dialog(pane_id),
            PaneMenuAction::ExportScrollback => self.open_export_dialog(pane_id),
            PaneMenuAction::SetPaneTag(tag) => {
                if let Some(pane) = self.workspace.pane_mut(pane_id) {
                    pane.env_tag = tag;
                }
                self.persist_layout();
            }
            PaneMenuAction::SetTabTag(tag) => {
                if let Some(term) = self
                    .workspace
                    .tabs
                    .get_mut(tab_index)
                    .and_then(Tab::terminal_tab_mut)
                {
                    term.env_tag = tag;
                }
                self.persist_layout();
            }
        }
    }

    fn handle_settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::None => {}
            SettingsAction::Save => {
                self.draft = self.draft.clone().sanitized();
                match self.draft.save() {
                    Ok(path) => {
                        self.saved = self.draft.clone();
                        self.settings_status = Some(format!("Saved {}", path.display()));
                    }
                    Err(err) => self.settings_status = Some(err),
                }
            }
            SettingsAction::Reset => {
                self.draft = AppConfig::default();
                self.settings_status = Some("Restored defaults. Save to keep them.".into());
            }
            SettingsAction::Close => self.close_settings(),
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui) {
        if self.overlay_blocks_terminal() || ui.ctx().any_popup_open() {
            if self.search.open
                && let Some(pane) = self.workspace.focused_pane_mut()
            {
                let delta = ui.input(|i| i.smooth_scroll_delta.y);
                if delta.abs() >= 1.0 {
                    pane.terminal.scroll(Scroll::Delta(delta.round() as i32));
                }
            }
            return;
        }

        let events = ui.input(|i| i.events.clone());
        let pasted_this_frame = events
            .iter()
            .any(|event| matches!(event, egui::Event::Paste(_)));
        let mut copied_this_frame = false;
        for event in events {
            match event {
                egui::Event::Paste(text) => {
                    let ids = self.active_input_pane_ids();
                    self.send_encoded_to_panes(&ids, |pane| {
                        Some(pane.terminal.encode_paste(&text))
                    });
                }
                egui::Event::Copy => {
                    if let Some(pane_id) = self
                        .workspace
                        .active_tab()
                        .and_then(Tab::focused_pane)
                        .map(|pane| pane.id)
                    {
                        copied_this_frame |= self.copy_pane_selection(ui.ctx(), pane_id);
                    }
                }
                egui::Event::Text(text) => {
                    let mods = ui.input(|i| i.modifiers);
                    if mods.ctrl || mods.alt {
                        continue;
                    }
                    if text.chars().all(|ch| !ch.is_control()) {
                        let ids = self.active_input_pane_ids();
                        self.send_encoded_to_panes(&ids, |pane| {
                            Some(pane.terminal.encode_text(&text))
                        });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if modifiers.command && key == Key::Comma {
                        continue;
                    }
                    if modifiers.command && modifiers.shift && key == Key::T {
                        continue;
                    }
                    if modifiers.ctrl && !modifiers.shift && !modifiers.alt && key == Key::B {
                        continue;
                    }
                    if modifiers.ctrl && !modifiers.shift && !modifiers.alt && key == Key::F {
                        continue;
                    }
                    if modifiers.ctrl && modifiers.shift && key == Key::P {
                        continue;
                    }
                    if modifiers.ctrl && key == Key::Tab {
                        continue;
                    }
                    if modifiers.ctrl
                        && modifiers.shift
                        && matches!(key, Key::W | Key::D | Key::E | Key::Delete)
                    {
                        continue;
                    }
                    if modifiers.alt && !modifiers.ctrl && key == Key::Delete {
                        continue;
                    }
                    if (modifiers.ctrl && !modifiers.alt && key == Key::V)
                        || (modifiers.command && key == Key::V)
                    {
                        if !pasted_this_frame {
                            let ids = self.active_input_pane_ids();
                            self.paste_clipboard_into(&ids);
                        }
                        continue;
                    }
                    if modifiers.ctrl && !modifiers.shift && !modifiers.alt && key == Key::C {
                        if let Some(pane_id) = self
                            .workspace
                            .active_tab()
                            .and_then(Tab::focused_pane)
                            .map(|pane| pane.id)
                        {
                            copied_this_frame |= self.copy_pane_selection(ui.ctx(), pane_id);
                        }
                        if copied_this_frame {
                            continue;
                        }
                    }
                    if let Some(term_key) = map_key(key, modifiers) {
                        let mods = KeyModifiers {
                            ctrl: modifiers.ctrl,
                            alt: modifiers.alt,
                            shift: modifiers.shift,
                        };
                        let ids = self.active_input_pane_ids();
                        self.send_encoded_to_panes(&ids, |pane| {
                            pane.terminal.encode_key(term_key, mods)
                        });
                    }
                }
                egui::Event::MouseWheel { delta, .. } => {
                    let lines = if delta.y.abs() >= 1.0 {
                        delta.y.round() as i32
                    } else if delta.y > 0.0 {
                        1
                    } else if delta.y < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if lines != 0
                        && let Some(pane) = self.workspace.focused_pane_mut()
                    {
                        pane.terminal.scroll(Scroll::Delta(lines));
                    }
                }
                _ => {}
            }
        }
    }

    fn paint_grid(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        snapshot: &crate::terminal::TerminalSnapshot,
        cursor_visible: bool,
    ) {
        let painter = ui.painter_at(rect);
        let opacity = self.draft.opacity;
        let bg = with_opacity(rgb_to_color32(snapshot.palette.background()), opacity);
        painter.rect_filled(rect, 0.0, bg);

        let origin = pane_content_origin(rect);
        let font = terminal_font(&self.draft);
        let cell = self.cell_size;
        let row_maps = crate::bidi::maps_for_snapshot(snapshot);

        for row in 0..snapshot.rows {
            let row_map = &row_maps[row];
            for col in 0..snapshot.cols {
                let cell_data = &snapshot.cells[row * snapshot.cols + col];
                if cell_data.flags.contains(Flags::WIDE_CHAR_SPACER)
                    || cell_data.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }

                let mut fg = cell_data.fg;
                let mut bg_color = cell_data.bg;
                if cell_data.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg_color);
                }

                let bold = cell_data.flags.contains(Flags::BOLD);
                let dim = cell_data.flags.contains(Flags::DIM);
                let mut fg_rgb = snapshot.palette.resolve(fg, bold, dim);
                let mut bg_rgb = snapshot.palette.resolve(bg_color, false, false);
                if cell_data.selected {
                    fg_rgb = snapshot.palette.selection_foreground;
                    bg_rgb = snapshot.palette.selection_background;
                }

                let x = origin.x + row_map.visual_col(col) as f32 * cell.x;
                let y = origin.y + row as f32 * cell.y;
                let width = if cell_data.flags.contains(Flags::WIDE_CHAR) {
                    cell.x * 2.0
                } else {
                    cell.x
                };
                let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, cell.y));

                if cell_data.selected
                    || !is_default_bg(bg_color)
                    || cell_data.flags.contains(Flags::INVERSE)
                {
                    painter.rect_filled(
                        cell_rect,
                        0.0,
                        with_opacity(rgb_to_color32(bg_rgb), opacity),
                    );
                }

                if cell_data.flags.contains(Flags::HIDDEN) {
                    continue;
                }

                if cell_data.ch != ' ' || !cell_data.zerowidth.is_empty() {
                    let mut text = cell_data.ch.to_string();
                    for extra in &cell_data.zerowidth {
                        text.push(*extra);
                    }
                    painter.text(
                        cell_rect.left_top(),
                        Align2::LEFT_TOP,
                        text,
                        font.clone(),
                        rgb_to_color32(fg_rgb),
                    );
                }

                if cell_data.flags.intersects(Flags::ALL_UNDERLINES) {
                    let underline_y = cell_rect.bottom() - 1.5;
                    painter.line_segment(
                        [
                            Pos2::new(cell_rect.left(), underline_y),
                            Pos2::new(cell_rect.right(), underline_y),
                        ],
                        Stroke::new(1.0, rgb_to_color32(fg_rgb)),
                    );
                }

                if cell_data.flags.contains(Flags::STRIKEOUT) {
                    let mid_y = cell_rect.center().y;
                    painter.line_segment(
                        [
                            Pos2::new(cell_rect.left(), mid_y),
                            Pos2::new(cell_rect.right(), mid_y),
                        ],
                        Stroke::new(1.0, rgb_to_color32(fg_rgb)),
                    );
                }
            }
        }

        if cursor_visible
            && snapshot.show_cursor
            && let Some(cursor) = snapshot.cursor
        {
            let visual_col = row_maps
                .get(cursor.row)
                .map(|map| map.visual_col(cursor.col))
                .unwrap_or(cursor.col);
            let x = origin.x + visual_col as f32 * cell.x;
            let y = origin.y + cursor.row as f32 * cell.y;
            let cursor_rect = Rect::from_min_size(Pos2::new(x, y), cell);
            let cursor_color = rgb_to_color32(snapshot.palette.cursor());
            let shape = match self.draft.cursor_style {
                CursorStyle::Block => CursorShape::Block,
                CursorStyle::Underline => CursorShape::Underline,
                CursorStyle::Beam => CursorShape::Beam,
            };
            match shape {
                CursorShape::Block => {
                    painter.rect_filled(cursor_rect, 0.0, cursor_color);
                    if let Some(cell_data) =
                        snapshot.cells.get(cursor.row * snapshot.cols + cursor.col)
                        && (cell_data.ch != ' ' || !cell_data.zerowidth.is_empty())
                    {
                        let mut text = cell_data.ch.to_string();
                        for extra in &cell_data.zerowidth {
                            text.push(*extra);
                        }
                        painter.text(
                            cursor_rect.left_top(),
                            Align2::LEFT_TOP,
                            text,
                            font.clone(),
                            rgb_to_color32(snapshot.palette.cursor_text),
                        );
                    }
                }
                CursorShape::Underline => {
                    let underline = Rect::from_min_max(
                        Pos2::new(cursor_rect.left(), cursor_rect.bottom() - 2.0),
                        cursor_rect.right_bottom(),
                    );
                    painter.rect_filled(underline, 0.0, cursor_color);
                }
                CursorShape::Beam => {
                    let beam = Rect::from_min_size(cursor_rect.left_top(), Vec2::new(2.0, cell.y));
                    painter.rect_filled(beam, 0.0, cursor_color);
                }
                CursorShape::HollowBlock => {
                    painter.rect_stroke(
                        cursor_rect,
                        0.0,
                        Stroke::new(1.0, cursor_color),
                        StrokeKind::Inside,
                    );
                }
                _ => {
                    painter.rect_filled(cursor_rect, 0.0, cursor_color.gamma_multiply(0.55));
                }
            }
        }
    }

    fn paint_top_bar(&mut self, ui: &mut egui::Ui, bar_bg: Color32) {
        let width = ui.available_width();
        // Register the drag target first so later tab/button widgets stay on top.
        let (bar, bar_response) =
            ui.allocate_exact_size(Vec2::new(width, TOP_BAR), Sense::click_and_drag());
        ui.painter().rect_filled(bar, 0.0, bar_bg);
        ui.painter().hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            Stroke::new(1.0, Color32::from_rgb(0x2E, 0x34, 0x46)),
        );

        let cursor_x = bar.left() + 8.0;
        let sidebar_rect = Rect::from_center_size(
            Pos2::new(cursor_x + TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if sidebar_button_at(ui, sidebar_rect, self.sidebar_open) {
            self.toggle_sidebar();
        }

        let plus_rect = Rect::from_center_size(
            Pos2::new(sidebar_rect.right() + 6.0 + PLUS_SIZE * 0.5, bar.center().y),
            Vec2::splat(PLUS_SIZE),
        );
        if icon_button_at(ui, plus_rect, "new-session", Icon::Plus) {
            self.open_picker();
        }

        let layout_rect = Rect::from_center_size(
            Pos2::new(plus_rect.right() + 6.0 + TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if icon_button_at(ui, layout_rect, "saved-layouts", Icon::Folder) {
            self.layout_menu_open = !self.layout_menu_open;
        }
        if ui.rect_contains_pointer(layout_rect) {
            ui.interact(
                layout_rect,
                ui.scope_id().with("saved-layouts-tip"),
                Sense::hover(),
            )
            .on_hover_text("Save or load a named project layout");
        }

        let broadcast_rect = Rect::from_center_size(
            Pos2::new(layout_rect.right() + 6.0 + TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if broadcast_button_at(ui, broadcast_rect, self.broadcast_input) {
            self.broadcast_input = !self.broadcast_input;
            self.set_notice(if self.broadcast_input {
                "Broadcast is on: typing goes to every pane in this tab.".into()
            } else {
                "Broadcast is off.".into()
            });
        }

        let settings_rect = Rect::from_center_size(
            Pos2::new(bar.right() - 8.0 - TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if settings_button_at(ui, settings_rect, self.workspace.settings_active()) {
            self.open_settings();
        }

        let detach_rect = Rect::from_center_size(
            Pos2::new(settings_rect.left() - 6.0 - TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if detach_button_at(ui, detach_rect) {
            self.detach_active_tab(ui.ctx());
        }

        let sep_x = detach_rect.left() - SETTINGS_SEP_GAP;
        ui.painter().vline(
            sep_x,
            (bar.center().y - 8.0)..=(bar.center().y + 8.0),
            Stroke::new(1.0, Color32::from_rgb(0x3A, 0x40, 0x52)),
        );

        let split_v_rect = Rect::from_center_size(
            Pos2::new(sep_x - SETTINGS_SEP_GAP - TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if icon_button_at(ui, split_v_rect, "split-vertical", Icon::Rows2) {
            self.open_split_picker(SplitDir::Vertical);
        }

        let split_h_rect = Rect::from_center_size(
            Pos2::new(split_v_rect.left() - 6.0 - TOOL_SIZE * 0.5, bar.center().y),
            Vec2::splat(TOOL_SIZE),
        );
        if icon_button_at(ui, split_h_rect, "split-horizontal", Icon::Columns2) {
            self.open_split_picker(SplitDir::Horizontal);
        }

        let mut tabs_left = broadcast_rect.right() + 8.0;
        if self.broadcast_input {
            let badge = paint_broadcast_badge(ui, bar, tabs_left);
            tabs_left = badge.right() + 8.0;
        }
        let tabs_right = split_h_rect.left() - 8.0;
        let tab_rects = self.paint_tabs(ui, bar, tabs_left, tabs_right);

        let mut blocked = vec![
            sidebar_rect,
            plus_rect,
            layout_rect,
            broadcast_rect,
            split_h_rect,
            split_v_rect,
            detach_rect,
            settings_rect,
        ];
        blocked.extend(tab_rects);
        handle_top_bar_window_gestures(ui, bar, &bar_response, &blocked);
        if self.layout_menu_open {
            self.paint_layout_menu(ui, layout_rect);
        }
    }

    fn paint_layout_menu(&mut self, ui: &mut egui::Ui, anchor: Rect) {
        let mut load_id = None;
        let mut save = false;
        let mut close = false;
        egui::Area::new(ui.scope_id().with("layout-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(anchor.left(), anchor.bottom() + 6.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(220.0);
                    if ui.button("Save current layout…").clicked() {
                        save = true;
                    }
                    ui.separator();
                    if self.saved_layouts.layouts.is_empty() {
                        ui.label("No saved layouts");
                    } else {
                        for layout in &self.saved_layouts.layouts {
                            if ui.button(&layout.name).clicked() {
                                load_id = Some(layout.id.clone());
                            }
                        }
                    }
                });
            });
        if ui.input(|i| i.pointer.any_click())
            && !ui.rect_contains_pointer(anchor)
            && ui.input(|i| {
                i.pointer.interact_pos().is_some_and(|pos| {
                    pos.y > anchor.bottom() + 180.0 || pos.x > anchor.left() + 240.0
                })
            })
        {
            close = true;
        }
        if save {
            self.open_layout_save();
        } else if let Some(id) = load_id {
            self.load_saved_layout(&id);
        } else if close {
            self.layout_menu_open = false;
        }
    }

    fn paint_layout_save_dialog(&mut self, ui: &mut egui::Ui) {
        let mut save = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("layout-save-modal")).show(ui.ctx(), |ui| {
            ui.set_min_width(320.0);
            ui.label(
                egui::RichText::new("Save layout")
                    .size(16.0)
                    .color(Color32::from_rgb(0xF4, 0xF4, 0xF5)),
            );
            ui.add_space(6.0);
            ui.label(
                "Name this workspace layout. Restoring it opens each terminal in its saved folder.",
            );
            ui.add_space(8.0);
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.layout_save_name)
                    .id(egui::Id::unique("layout-save-name"))
                    .desired_width(300.0)
                    .hint_text("Project name"),
            );
            if self.layout_save_focus
                || (!response.has_focus() && !ui.input(|i| i.pointer.any_down()))
            {
                response.request_focus();
                self.layout_save_focus = false;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                save = true;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if modal.backdrop_response.clicked() {
            cancel = true;
        }
        if save {
            self.confirm_layout_save();
        } else if cancel {
            self.layout_save_open = false;
        }
    }

    fn paint_layout_delete_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(confirm) = self.layout_delete_confirm.clone() else {
            return;
        };
        let mut delete = false;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("layout-delete-modal")).show(ui.ctx(), |ui| {
                ui.set_min_width(320.0);
                ui.label(
                    egui::RichText::new("Delete layout")
                        .size(16.0)
                        .color(Color32::from_rgb(0xF4, 0xF4, 0xF5)),
                );
                ui.add_space(6.0);
                ui.label(format!(
                "Delete \"{}\"? This removes the saved folder. Open terminals stay as they are.",
                confirm.name
            ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        delete = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if modal.backdrop_response.clicked() {
            cancel = true;
        }
        if delete {
            self.delete_saved_layout(&confirm.id);
        } else if cancel {
            self.layout_delete_confirm = None;
        }
    }

    fn paint_export_dialog(&mut self, ui: &mut egui::Ui) {
        if self.export_dialog.is_none() {
            return;
        }
        let mut save = false;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("export-scrollback-modal")).show(ui.ctx(), |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    egui::RichText::new("Export scrollback")
                        .size(16.0)
                        .color(Color32::from_rgb(0xF4, 0xF4, 0xF5)),
                );
                ui.add_space(6.0);
                ui.label("Save this pane's scrollback as a .log file.");
                ui.add_space(8.0);
                let Some(dialog) = self.export_dialog.as_mut() else {
                    return;
                };
                let response = ui.add(
                    egui::TextEdit::singleline(&mut dialog.path)
                        .id(egui::Id::unique("export-scrollback-path"))
                        .desired_width(340.0)
                        .hint_text("C:\\Users\\...\\pane.log"),
                );
                if dialog.focus || (!response.has_focus() && !ui.input(|i| i.pointer.any_down())) {
                    response.request_focus();
                    dialog.focus = false;
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    save = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Export").clicked() {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if modal.backdrop_response.clicked() {
            cancel = true;
        }
        if save {
            self.confirm_export_scrollback();
        } else if cancel {
            self.export_dialog = None;
        }
    }

    fn paint_copy_tail_dialog(&mut self, ui: &mut egui::Ui) {
        if self.copy_tail_dialog.is_none() {
            return;
        }
        let mut copy = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("copy-tail-modal")).show(ui.ctx(), |ui| {
            ui.set_min_width(280.0);
            ui.label(
                egui::RichText::new("Copy last N lines")
                    .size(16.0)
                    .color(Color32::from_rgb(0xF4, 0xF4, 0xF5)),
            );
            ui.add_space(6.0);
            ui.label("Copy the newest lines from the focused pane.");
            ui.add_space(8.0);
            let Some(dialog) = self.copy_tail_dialog.as_mut() else {
                return;
            };
            let response = ui.add(
                egui::TextEdit::singleline(&mut dialog.count)
                    .id(egui::Id::unique("copy-tail-count"))
                    .desired_width(120.0)
                    .hint_text("50"),
            );
            if dialog.focus || (!response.has_focus() && !ui.input(|i| i.pointer.any_down())) {
                response.request_focus();
                dialog.focus = false;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                copy = true;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Copy").clicked() {
                    copy = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if modal.backdrop_response.clicked() {
            cancel = true;
        }
        if copy {
            if let Some(dialog) = self.copy_tail_dialog.clone() {
                let count = dialog.count.trim().parse::<usize>().unwrap_or(0);
                if count == 0 {
                    self.set_notice("Enter how many lines to copy.".into());
                } else {
                    self.copy_pane_tail(ui.ctx(), dialog.pane_id, count);
                    self.copy_tail_dialog = None;
                }
            }
        } else if cancel {
            self.copy_tail_dialog = None;
        }
    }

    fn begin_tab_rename(&mut self, index: usize) {
        let Some(tab) = self.workspace.tabs.get(index) else {
            return;
        };
        if tab.is_settings() {
            return;
        }
        let tab_id = tab.id;
        let draft = self.workspace.tab_display_name(index);
        self.workspace.activate(index);
        self.workspace.tile_all = false;
        self.tab_rename = Some(TabRename {
            tab_id,
            draft,
            focus: true,
        });
        self.layout_menu_open = false;
    }

    fn confirm_tab_rename(&mut self) {
        let Some(rename) = self.tab_rename.take() else {
            return;
        };
        if self.workspace.set_tab_name(rename.tab_id, rename.draft) {
            self.persist_layout();
        }
        self.rename_input_lock = true;
    }

    fn paint_tabs(&mut self, ui: &mut egui::Ui, bar: Rect, left: f32, right: f32) -> Vec<Rect> {
        if right - left < 48.0 || self.workspace.tabs.is_empty() {
            return Vec::new();
        }
        let count = self.workspace.tabs.len() as f32;
        let tab_w = ((right - left) / count).clamp(72.0, 148.0);
        let mut x = left;
        let mut close_index = None;
        let mut activate = None;
        let mut rename_index = None;
        let mut confirm_rename = false;
        let mut tab_rects = Vec::new();
        let renaming_id = self.tab_rename.as_ref().map(|rename| rename.tab_id);

        for index in 0..self.workspace.tabs.len() {
            if x + 40.0 > right {
                break;
            }
            let tab_id_value = self.workspace.tabs[index].id;
            let is_settings = self.workspace.tabs[index].is_settings();
            let env_tag = self.workspace.tabs[index]
                .terminal_tab()
                .and_then(|term| term.env_tag);
            let label = self.workspace.tab_display_name(index);
            let renaming = renaming_id == Some(tab_id_value);
            let width = tab_w.min(right - x);
            let tab_rect = Rect::from_center_size(
                Pos2::new(x + width * 0.5, bar.center().y),
                Vec2::new(width - 4.0, TAB_HEIGHT),
            );
            let active = index == self.workspace.active;
            let fill = if active {
                Color32::from_rgb(0x1F, 0x7A, 0x63)
            } else {
                Color32::from_rgb(0x27, 0x2C, 0x3B)
            };
            ui.painter().rect_filled(tab_rect, 6.0, fill);
            if let Some(tag) = env_tag {
                let accent = Rect::from_min_max(
                    Pos2::new(tab_rect.left() + 4.0, tab_rect.bottom() - 3.0),
                    Pos2::new(tab_rect.right() - 4.0, tab_rect.bottom() - 1.0),
                );
                ui.painter()
                    .rect_filled(accent, 1.0, sidebar::env_tag_color(tag));
            }
            tab_rects.push(tab_rect);

            let close_rect = Rect::from_center_size(
                Pos2::new(tab_rect.right() - 10.0, tab_rect.center().y),
                Vec2::splat(14.0),
            );
            let tab_id = ui.scope_id().with(("tab", tab_id_value));
            let tab_response = ui.interact(tab_rect, tab_id, Sense::click());
            let close_response = ui.interact(close_rect, tab_id.with("close"), Sense::click());
            let mut label_x = tab_rect.left() + 8.0;
            if is_settings {
                let gear_rect = Rect::from_center_size(
                    Pos2::new(tab_rect.left() + 14.0, tab_rect.center().y),
                    Vec2::splat(12.0),
                );
                icons::paint(ui, gear_rect, Icon::Settings, Color32::WHITE);
                label_x = tab_rect.left() + 24.0;
            }
            if renaming {
                let edit_rect = Rect::from_min_max(
                    Pos2::new(label_x - 2.0, tab_rect.top() + 2.0),
                    Pos2::new(close_rect.left() - 2.0, tab_rect.bottom() - 2.0),
                );
                if let Some(rename) = self.tab_rename.as_mut() {
                    let response = ui.put(
                        edit_rect,
                        egui::TextEdit::singleline(&mut rename.draft)
                            .id(egui::Id::unique(("tab-rename", tab_id_value)))
                            .font(FontId::proportional(12.0))
                            .desired_width(edit_rect.width())
                            .text_color(Color32::WHITE),
                    );
                    if rename.focus {
                        response.request_focus();
                        rename.focus = false;
                    }
                    if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        confirm_rename = true;
                    } else if response.lost_focus()
                        && !ui.input(|i| i.key_pressed(Key::Escape))
                        && !response.has_focus()
                    {
                        confirm_rename = true;
                    }
                }
            } else {
                let clip = Rect::from_min_max(
                    Pos2::new(label_x, tab_rect.top()),
                    Pos2::new(close_rect.left() - 2.0, tab_rect.bottom()),
                );
                ui.painter().with_clip_rect(clip).text(
                    Pos2::new(label_x, tab_rect.center().y),
                    Align2::LEFT_CENTER,
                    &label,
                    FontId::proportional(12.0),
                    Color32::WHITE,
                );
            }
            if !renaming && tab_response.hovered() {
                let hover = if let Some(tag) = env_tag {
                    format!("{} · double-click to rename", tag.tooltip())
                } else if is_settings {
                    "Settings".into()
                } else {
                    "Double-click to rename".into()
                };
                tab_response.clone().on_hover_text(hover);
            }
            if !is_settings {
                tab_response.context_menu(|ui| {
                    if ui.button("Rename").clicked() {
                        rename_index = Some(index);
                        ui.close();
                    }
                });
            }
            icons::paint(ui, close_rect, Icon::X, Color32::from_rgb(0xE5, 0xE7, 0xEB));
            if close_response.clicked() {
                close_index = Some(index);
            } else if !renaming && tab_response.double_clicked() {
                rename_index = Some(index);
            } else if !renaming && tab_response.clicked() {
                activate = Some(index);
            }
            x += width;
        }

        if confirm_rename {
            self.confirm_tab_rename();
        }

        if let Some(index) = close_index {
            if self.tab_rename.as_ref().is_some_and(|rename| {
                self.workspace
                    .tabs
                    .get(index)
                    .is_some_and(|tab| tab.id == rename.tab_id)
            }) {
                self.tab_rename = None;
                self.rename_input_lock = true;
            }
            self.close_tab_index(index);
        } else if let Some(index) = rename_index {
            self.begin_tab_rename(index);
        } else if let Some(index) = activate {
            if self.tab_rename.is_some() {
                self.confirm_tab_rename();
            }
            self.workspace.activate(index);
            self.workspace.tile_all = false;
        }
        tab_rects
    }
}

impl eframe::App for RubbyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_pty(Some(ctx));
        self.sync_title(ctx);
        self.expire_notice(ctx);
        if self.draft.cursor_blink {
            ctx.request_repaint_after(Duration::from_millis(BLINK_MS));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.tab_rename.is_none() && !self.sidebar.renaming_layout() {
            self.rename_input_lock = false;
        }
        if ui.input(|i| i.viewport().close_requested()) && !self.detached {
            self.persist_layout();
            if let Some(client) = self.client.as_mut() {
                client.detach();
            }
            self.detached = true;
        }
        self.drain_pty(Some(ui.ctx()));
        self.handle_shortcuts(ui);
        self.apply_live_settings(ui.ctx());
        self.sync_title(ui.ctx());
        self.expire_notice(ui.ctx());

        let palette = Palette::for_theme(self.draft.theme);
        let panel_bg = with_opacity(rgb_to_color32(palette.background()), self.draft.opacity);
        let bar_bg = with_opacity(Color32::from_rgb(0x16, 0x18, 0x22), self.draft.opacity);

        self.paint_status_bar(ui, bar_bg);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(panel_bg))
            .show(ui, |ui| {
                self.paint_top_bar(ui, bar_bg);
                let body = ui.available_size();
                ui.allocate_ui_with_layout(
                    body,
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        ui.set_min_size(body);
                        if self.sidebar_open {
                            let sidebar_action = {
                                let detached: Vec<&Pane> = self
                                    .detached_sessions
                                    .iter()
                                    .filter_map(|session| session.tab.terminal_tab())
                                    .flat_map(|term| term.panes.iter())
                                    .collect();
                                sidebar::show(
                                    ui,
                                    &mut self.sidebar,
                                    &self.workspace,
                                    &detached,
                                    &self.saved_layouts.layouts,
                                    self.active_layout_id.as_deref(),
                                    &editor_label(&self.saved.editor_command),
                                    body.y,
                                    self.draft.opacity,
                                )
                            };
                            self.handle_sidebar_action(sidebar_action);
                        }
                        let remain = ui.available_size();
                        ui.allocate_ui_with_layout(
                            remain,
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_min_size(remain);
                                self.paint_main_column(ui);
                            },
                        );
                    },
                );
            });
        self.paint_status_bar_overlay(ui, bar_bg);

        if self.picker_open {
            let action = profile_picker::show(ui, &mut self.picker, &self.profiles);
            self.handle_picker_action(ui.ctx(), action);
        }
        if self.layout_save_open {
            self.paint_layout_save_dialog(ui);
        }
        if self.layout_delete_confirm.is_some() {
            self.paint_layout_delete_dialog(ui);
        }
        if self.palette.open {
            let items = self.palette_items();
            if let Some(command) = palette::show(ui, &mut self.palette, &items) {
                self.run_palette_command(ui.ctx(), command);
            }
        }
        if self.export_dialog.is_some() {
            self.paint_export_dialog(ui);
        }
        if self.copy_tail_dialog.is_some() {
            self.paint_copy_tail_dialog(ui);
        }

        if self.workspace.settings_active() {
            self.apply_live_settings(ui.ctx());
        }

        if self.draft.cursor_blink {
            ui.ctx()
                .request_repaint_after(Duration::from_millis(BLINK_MS));
        }
        if self.sidebar_open {
            ui.ctx().request_repaint_after(Duration::from_secs(2));
        }

        self.show_detached_viewports(ui.ctx());
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let bg = Palette::for_theme(self.draft.theme).background();
        let mut color = rgb_to_color32(bg).to_normalized_gamma_f32();
        color[3] = self.draft.opacity;
        color
    }
}

impl RubbyApp {
    fn status_bar_text(&self) -> (&str, Color32) {
        match self.notice.as_deref() {
            Some(notice) => (notice, Color32::from_rgb(0xE5, 0xE7, 0xEB)),
            None => ("Ready", Color32::from_rgb(0x8E, 0x95, 0xA8)),
        }
    }

    fn paint_status_bar_contents(&self, painter: &egui::Painter, rect: Rect, bar_bg: Color32) {
        let border = with_opacity(Color32::from_rgb(0x2E, 0x34, 0x46), self.draft.opacity);
        let (text, color) = self.status_bar_text();
        painter.rect_filled(rect, 0.0, bar_bg);
        painter.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, border));
        painter.text(
            rect.left_center() + Vec2::new(10.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(12.0),
            color,
        );
    }

    fn paint_status_bar(&self, ui: &mut egui::Ui, bar_bg: Color32) {
        egui::Panel::bottom("status_bar")
            .exact_size(STATUS_BAR_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(bar_bg))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.set_clip_rect(rect);
                self.paint_status_bar_contents(ui.painter(), rect, bar_bg);
            });
    }

    fn paint_status_bar_overlay(&self, ui: &egui::Ui, bar_bg: Color32) {
        let max = ui.max_rect();
        let rect = Rect::from_min_max(
            Pos2::new(max.left(), max.bottom() - STATUS_BAR_H),
            max.right_bottom(),
        );
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            ui.scope_id().with("status_bar_overlay"),
        ));
        self.paint_status_bar_contents(&painter.with_clip_rect(rect), rect, bar_bg);
    }

    fn pointer_on_divider(dividers: &[SplitDivider], pos: Pos2) -> bool {
        dividers.iter().any(|divider| {
            claude_link::divider_hit_rect(divider).contains(pos)
                || claude_link::link_button_rect(divider).contains(pos)
        })
    }

    fn pane_is_claude_linked(&self, pane_id: u64) -> bool {
        self.claude_links
            .iter()
            .any(|link| link.source == pane_id || link.target == pane_id)
    }

    fn prune_claude_links(&mut self) {
        let live: Vec<u64> = self
            .claude_links
            .iter()
            .flat_map(|link| [link.source, link.target])
            .filter(|id| self.pane_any(*id).is_some())
            .collect();
        self.claude_links
            .retain(|link| live.contains(&link.source) && live.contains(&link.target));
        if let Some(menu) = &self.claude_menu
            && (self.pane_any(menu.source).is_none() || self.pane_any(menu.target).is_none())
        {
            self.claude_menu = None;
        }
    }

    fn active_split_dividers(&self, content: Rect) -> Vec<SplitDivider> {
        let mut dividers = Vec::new();
        if let Some(term) = self.workspace.active_tab().and_then(Tab::terminal_tab) {
            term.layout.split_dividers(content, &mut dividers);
        }
        dividers
    }

    fn layout_for_split_mut(&mut self, detached: Option<usize>) -> Option<&mut tabs::Layout> {
        if let Some(index) = detached {
            self.detached_sessions
                .get_mut(index)
                .and_then(|session| session.tab.terminal_tab_mut())
                .map(|term| &mut term.layout)
        } else {
            self.workspace
                .active_tab_mut()
                .and_then(Tab::terminal_tab_mut)
                .map(|term| &mut term.layout)
        }
    }

    fn panes_for_split(&self, detached: Option<usize>) -> Vec<claude_link::PaneMeta> {
        let panes = if let Some(index) = detached {
            self.detached_sessions
                .get(index)
                .and_then(|session| session.tab.terminal_tab())
                .map(|term| term.panes.as_slice())
        } else {
            self.workspace
                .active_tab()
                .and_then(Tab::terminal_tab)
                .map(|term| term.panes.as_slice())
        };
        panes
            .unwrap_or(&[])
            .iter()
            .map(claude_link::PaneMeta::from_pane)
            .collect()
    }

    fn handle_split_dividers(
        &mut self,
        ui: &mut egui::Ui,
        detached: Option<usize>,
        _content: Rect,
        dividers: &[SplitDivider],
        focused_id: u64,
    ) {
        if let Some(drag) = self.split_drag.clone()
            && drag.detached == detached
        {
            if ui.input(|i| i.pointer.any_released()) {
                self.split_drag = None;
                self.persist_layout();
            } else if let Some(pos) =
                ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()))
            {
                let ratio = match drag.dir {
                    SplitDir::Horizontal => {
                        let usable = (drag.bounds.width() - tabs::SPLIT_GAP).max(1.0);
                        ((pos.x - drag.bounds.left() - tabs::SPLIT_GAP * 0.5) / usable)
                            .clamp(0.15, 0.85)
                    }
                    SplitDir::Vertical => {
                        let usable = (drag.bounds.height() - tabs::SPLIT_GAP).max(1.0);
                        ((pos.y - drag.bounds.top() - tabs::SPLIT_GAP * 0.5) / usable)
                            .clamp(0.15, 0.85)
                    }
                };
                if let Some(layout) = self.layout_for_split_mut(detached) {
                    layout.set_ratio_at(&drag.path, ratio);
                }
                ui.ctx().request_repaint();
            }
        }

        let panes = self.panes_for_split(detached);
        for divider in dividers {
            ui.painter()
                .rect_filled(divider.rect, 0.0, Color32::from_rgb(0x1A, 0x1D, 0x28));
            let hit = claude_link::divider_hit_rect(divider);
            let button = claude_link::link_button_rect(divider);
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let over_button = pointer.is_some_and(|pos| button.contains(pos));
            let response = ui.interact(
                hit,
                ui.scope_id()
                    .with(("split-divider", detached, divider.path.clone())),
                Sense::click_and_drag(),
            );
            if response.hovered() && !over_button {
                ui.ctx().set_cursor_icon(match divider.dir {
                    SplitDir::Horizontal => egui::CursorIcon::ResizeHorizontal,
                    SplitDir::Vertical => egui::CursorIcon::ResizeVertical,
                });
            }
            if response.drag_started() && !over_button {
                self.split_drag = Some(SplitDrag {
                    detached,
                    path: divider.path.clone(),
                    dir: divider.dir,
                    bounds: divider.bounds,
                });
            }

            let linked = self.claude_links.iter().any(|link| {
                (divider.first_leaves.contains(&link.source)
                    || divider.second_leaves.contains(&link.source))
                    && (divider.first_leaves.contains(&link.target)
                        || divider.second_leaves.contains(&link.target))
            });
            let link_response = claude_link::paint_link_button(ui, divider, linked, over_button);
            if link_response.clicked() {
                self.open_claude_link_menu(divider, focused_id, &panes, button.center(), detached);
            }
            if link_response.hovered() {
                let _ = link_response
                    .on_hover_text("Link this split to Claude, Cursor, or Grok and share context");
            }
        }
    }

    fn open_claude_link_menu(
        &mut self,
        divider: &SplitDivider,
        focused_id: u64,
        panes: &[claude_link::PaneMeta],
        anchor: Pos2,
        detached: Option<usize>,
    ) {
        let Some((source, target)) = claude_link::resolve_link_panes(divider, focused_id, panes)
        else {
            self.set_notice(
                "No Claude, Cursor, or Grok pane found. Start claude, agent, cursor-agent, or grok in a split pane."
                    .into(),
            );
            return;
        };
        if !self
            .claude_links
            .iter()
            .any(|link| link.source == source && link.target == target)
        {
            self.claude_links.push(ClaudeLink { source, target });
        }
        let target_name = panes
            .iter()
            .find(|pane| pane.id == target)
            .and_then(claude_link::share_target_name)
            .unwrap_or("agent")
            .to_string();
        let claude_choices = panes
            .iter()
            .filter(|pane| claude_link::is_share_target(pane))
            .map(|pane| (pane.id, claude_link::share_target_label(pane)))
            .collect();
        self.claude_menu = Some(ClaudeMenu {
            source,
            target,
            anchor,
            lines: "50".into(),
            include_meta: true,
            submit_enter: false,
            claude_choices,
            target_name: target_name.clone(),
            detached,
        });
        self.set_notice(format!(
            "Linked pane to {target_name}. Choose what to share."
        ));
    }

    fn handle_claude_menu_action(&mut self, action: ClaudeMenuAction) {
        match action {
            ClaudeMenuAction::None => {}
            ClaudeMenuAction::Close => self.claude_menu = None,
            ClaudeMenuAction::Unlink => {
                if let Some(menu) = self.claude_menu.take() {
                    self.claude_links
                        .retain(|link| !(link.source == menu.source && link.target == menu.target));
                    let name = menu.target_name;
                    self.set_notice(format!("{name} link removed."));
                }
            }
            ClaudeMenuAction::SelectTarget(target) => {
                let target_name = self
                    .pane_any(target)
                    .and_then(|pane| {
                        claude_link::share_target_name(&claude_link::PaneMeta::from_pane(pane))
                    })
                    .unwrap_or("agent")
                    .to_string();
                if let Some(menu) = self.claude_menu.as_mut() {
                    let source = menu.source;
                    menu.target = target;
                    menu.target_name = target_name;
                    if let Some(link) = self
                        .claude_links
                        .iter_mut()
                        .find(|link| link.source == source)
                    {
                        link.target = target;
                    }
                }
            }
            ClaudeMenuAction::Send => self.send_claude_context(),
        }
    }

    fn send_claude_context(&mut self) {
        let Some(menu) = self.claude_menu.clone() else {
            return;
        };
        let count = menu.lines.trim().parse::<usize>().unwrap_or(0);
        if count == 0 {
            self.set_notice("Enter how many lines to share.".into());
            return;
        }
        let Some(source) = self.pane_any(menu.source) else {
            self.set_notice("The source pane is no longer open.".into());
            self.claude_menu = None;
            return;
        };
        let used_selection = source.terminal.has_selection();
        let body = source
            .terminal
            .selected_text()
            .unwrap_or_else(|| source.terminal.tail_text(count));
        if body.trim().is_empty() {
            self.set_notice("Nothing to share from this pane.".into());
            return;
        }
        let payload = claude_link::build_payload(&body, source.cwd.as_deref(), menu.include_meta);
        let Some(target) = self.pane_any(menu.target) else {
            self.set_notice(format!("The {} pane is no longer open.", menu.target_name));
            self.claude_menu = None;
            return;
        };
        if target.exited {
            self.set_notice(format!("The {} pane has exited.", menu.target_name));
            return;
        }
        let mut bytes = target.terminal.encode_paste(&payload);
        if menu.submit_enter {
            bytes.push(b'\r');
        }
        self.send_pane_input(menu.target, bytes);
        let target_name = menu.target_name;
        self.claude_menu = None;
        self.set_notice(if used_selection {
            format!("Sent selected text to {target_name}.")
        } else {
            format!("Sent the last {count} lines to {target_name}.")
        });
    }

    fn open_project_in_editor(&mut self, cwd: &str) {
        match links::open_folder(Path::new(cwd), &self.saved.editor_command) {
            Ok(message) => self.set_notice(message),
            Err(err) => self.set_notice(err),
        }
    }

    fn paint_main_column(&mut self, ui: &mut egui::Ui) {
        if self.workspace.settings_active() {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    let action =
                        settings_ui::show(ui, &mut self.draft, self.settings_status.as_deref());
                    self.handle_settings_action(action);
                });
            return;
        }
        let available = ui.available_size();
        self.cell_size = measure_cell(ui, &self.draft);
        let content_sense = if self.layout_save_open
            || self.layout_delete_confirm.is_some()
            || self.tab_rename.is_some()
            || self.sidebar.renaming_layout()
            || self.rename_input_lock
            || self.palette.open
            || self.export_dialog.is_some()
            || self.copy_tail_dialog.is_some()
            || self.claude_menu.is_some()
            || self.split_drag.is_some()
        {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (content, response) = ui.allocate_exact_size(available, content_sense);
        self.content_rect = content;
        let panes = self.workspace.visible_layout(content);
        let dividers = self.active_split_dividers(content);
        let focused_id = self
            .workspace
            .active_tab()
            .map(|tab| tab.focused_pane_id())
            .unwrap_or(0);

        if panes.is_empty() {
            paint_idle_state(ui, content);
            if !self.picker_open
                && !self.layout_save_open
                && self.layout_delete_confirm.is_none()
                && self.tab_rename.is_none()
                && !self.sidebar.renaming_layout()
                && response.clicked()
            {
                self.open_picker();
            }
        } else {
            if !self.picker_open
                && !self.layout_save_open
                && self.layout_delete_confirm.is_none()
                && self.tab_rename.is_none()
                && !self.sidebar.renaming_layout()
                && !self.rename_input_lock
                && !self.palette.open
                && self.export_dialog.is_none()
                && self.copy_tail_dialog.is_none()
            {
                if !self.search.open
                    && (response.clicked() || response.secondary_clicked() || !response.has_focus())
                {
                    response.request_focus();
                }
                if (response.clicked() || response.secondary_clicked())
                    && let Some(pos) = response.interact_pointer_pos()
                    && !Self::pointer_on_divider(&dividers, pos)
                    && let Some((tab_index, pane_id, _)) =
                        panes.iter().find(|(_, _, rect)| rect.contains(pos))
                {
                    self.workspace.focus_pane(*tab_index, *pane_id);
                }
                self.handle_input(ui);
            }

            let cursor_visible = cursor_blink_visible(ui, self.draft.cursor_blink);
            let cell = self.cell_size;
            let mut close_pane = None;
            let mut menu_action = None;
            for (tab_index, pane_id, rect) in &panes {
                let (cols, rows) = pane_grid_size(*rect, cell);
                let painted = self
                    .workspace
                    .tabs
                    .get_mut(*tab_index)
                    .and_then(|tab| tab.pane_mut(*pane_id))
                    .map(|pane| {
                        let resized = pane.sync_size(cols, rows);
                        (
                            pane.terminal.snapshot(),
                            pane.exited,
                            pane.error.clone(),
                            resized,
                        )
                    });
                if let Some((snapshot, exited, error, resized)) = painted {
                    if resized && let Some(client) = self.client.as_mut() {
                        let px_w =
                            (cell.x * cols as f32).round().clamp(0.0, u16::MAX as f32) as u16;
                        let px_h =
                            (cell.y * rows as f32).round().clamp(0.0, u16::MAX as f32) as u16;
                        client.resize(*pane_id, cols, rows, px_w, px_h);
                    }
                    let show_cursor = cursor_visible && *pane_id == focused_id;
                    self.paint_grid(ui, *rect, &snapshot, show_cursor);
                    let row_maps = crate::bidi::maps_for_snapshot(&snapshot);
                    let offset = self
                        .workspace
                        .tabs
                        .get(*tab_index)
                        .and_then(|tab| tab.terminal_tab())
                        .and_then(|term| term.pane(*pane_id))
                        .map(|pane| pane.terminal.display_offset());
                    if let Some(offset) = offset
                        && self.search.open
                        && self.search.pane_id == *pane_id
                    {
                        search_ui::paint_highlights(
                            ui,
                            *rect,
                            cell,
                            pane_content_origin(*rect),
                            offset,
                            &self.search.matches,
                            self.search.current_match(),
                            &row_maps,
                        );
                    }
                    if exited {
                        ui.painter().text(
                            rect.left_bottom() + Vec2::new(PAD, -PAD),
                            Align2::LEFT_BOTTOM,
                            "[shell exited]",
                            FontId::monospace(12.0),
                            Color32::from_rgb(0xa1, 0xa1, 0xaa),
                        );
                    }
                    if let Some(error) = error {
                        ui.painter().text(
                            pane_content_origin(*rect),
                            Align2::LEFT_TOP,
                            error,
                            FontId::monospace(12.0),
                            Color32::from_rgb(0xf4, 0x71, 0x71),
                        );
                    }
                }
                let focused = *pane_id == focused_id;
                ui.painter().rect_stroke(
                    *rect,
                    0.0,
                    Stroke::new(
                        if focused { 1.6 } else { 1.0 },
                        if focused {
                            FOCUS_BORDER
                        } else {
                            Color32::from_rgb(0x2E, 0x34, 0x46)
                        },
                    ),
                    StrokeKind::Inside,
                );
                if self.pane_is_claude_linked(*pane_id) {
                    ui.painter().rect_stroke(
                        *rect,
                        0.0,
                        Stroke::new(1.4, Color32::from_rgb(0x1F, 0x7A, 0x63)),
                        StrokeKind::Inside,
                    );
                }
                if !self.picker_open
                    && !self.layout_save_open
                    && self.layout_delete_confirm.is_none()
                    && self.tab_rename.is_none()
                    && !self.sidebar.renaming_layout()
                    && !self.rename_input_lock
                    && let Some(action) = self.interact_pane(
                        ui,
                        *tab_index,
                        *pane_id,
                        *rect,
                        cell,
                        panes.len() > 1,
                        focused,
                    )
                {
                    menu_action = Some((*tab_index, *pane_id, action));
                }
                if let Some((id, hit)) = &self.hovered_link
                    && *id == *pane_id
                    && let Some(pane) = self
                        .workspace
                        .tabs
                        .get(*tab_index)
                        .and_then(|tab| tab.terminal_tab())
                        .and_then(|term| term.pane(*pane_id))
                {
                    let offset = pane.terminal.display_offset();
                    let row_maps = pane.terminal.visible_row_maps();
                    search_ui::paint_link_underline(
                        ui,
                        *rect,
                        cell,
                        pane_content_origin(*rect),
                        offset,
                        &hit.cells,
                        &row_maps,
                    );
                    ui.ctx().request_repaint();
                }
            }

            if !self.picker_open
                && !self.layout_save_open
                && self.layout_delete_confirm.is_none()
                && self.tab_rename.is_none()
                && !self.sidebar.renaming_layout()
                && !self.rename_input_lock
            {
                for (tab_index, pane_id, rect) in &panes {
                    let focused = *pane_id == focused_id;
                    paint_pane_env_tag(ui, *rect, *pane_id, self.workspace.pane_env_tag(*pane_id));
                    if paint_pane_chrome(ui, *rect, *pane_id, focused) == PaneChromeAction::Close {
                        close_pane = Some((*tab_index, *pane_id));
                    }
                }
            }

            if !self.picker_open
                && !self.layout_save_open
                && self.layout_delete_confirm.is_none()
                && self.tab_rename.is_none()
                && !self.sidebar.renaming_layout()
                && !self.rename_input_lock
            {
                self.handle_split_dividers(ui, None, content, &dividers, focused_id);
            }
            let claude_action = self
                .claude_menu
                .as_mut()
                .filter(|menu| menu.detached.is_none())
                .map(|menu| claude_link::show_menu(ui, menu))
                .unwrap_or(ClaudeMenuAction::None);
            if !matches!(claude_action, ClaudeMenuAction::None) {
                self.handle_claude_menu_action(claude_action);
            }

            if let Some(source) = self.pane_drag {
                self.paint_pane_drop_preview(ui, &panes, source);
                if ui.input(|i| i.pointer.any_released()) {
                    let pos = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
                    self.finish_pane_drag(&panes, pos);
                } else {
                    ui.ctx().request_repaint();
                }
            }

            if let Some((tab_index, pane_id)) = close_pane {
                self.close_pane(tab_index, pane_id);
            }
            if let Some((tab_index, pane_id, action)) = menu_action {
                self.handle_pane_menu(ui.ctx(), tab_index, pane_id, action);
            }
            if self.search.open {
                if let Some((_, _, rect)) = panes
                    .iter()
                    .find(|(_, pane_id, _)| *pane_id == self.search.pane_id)
                {
                    let action = search_ui::show(ui, *rect, &mut self.search);
                    self.handle_search_action(action);
                } else {
                    self.search.close();
                }
            }
        }
    }
}

impl RubbyApp {
    fn show_detached_viewports(&mut self, ctx: &egui::Context) {
        let count = self.detached_sessions.len();
        let mut failed = Vec::new();
        let mut reattach = Vec::new();
        for index in 0..count {
            if index >= self.detached_sessions.len() {
                break;
            }
            let viewport_id = self.detached_sessions[index].viewport_id;
            let title = format!("Rubby — {}", self.detached_sessions[index].tab.label());
            let mut builder = ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([800.0, 520.0])
                .with_min_inner_size([320.0, 200.0])
                .with_transparent(self.draft.opacity < 0.999);
            if let Some(icon) = crate::logo::window_icon() {
                builder = builder.with_icon(icon);
            }

            let mut embedded = false;
            let mut close_requested = false;
            let mut want_reattach = false;
            ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
                if class == ViewportClass::EmbeddedWindow {
                    embedded = true;
                    return;
                }
                if ui.input(|i| i.viewport().close_requested()) {
                    close_requested = true;
                }
                want_reattach = self.paint_detached_session(ui, index);
            });
            if embedded {
                failed.push(index);
            } else if close_requested || want_reattach {
                reattach.push(index);
            }
        }

        let failed_ids = failed.clone();
        for index in failed.into_iter().rev() {
            self.fail_detached_session(index);
        }
        for index in reattach.into_iter().rev() {
            if !failed_ids.contains(&index) {
                self.reattach_session(index);
            }
        }
    }

    fn paint_detached_session(&mut self, ui: &mut egui::Ui, index: usize) -> bool {
        if index >= self.detached_sessions.len() {
            return false;
        }
        let palette = Palette::for_theme(self.draft.theme);
        let panel_bg = with_opacity(rgb_to_color32(palette.background()), self.draft.opacity);
        let bar_bg = with_opacity(Color32::from_rgb(0x16, 0x18, 0x22), self.draft.opacity);
        let mut reattach = false;
        self.paint_status_bar(ui, bar_bg);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(panel_bg))
            .show(ui, |ui| {
                let width = ui.available_width();
                let (bar, _) = ui.allocate_exact_size(Vec2::new(width, TOP_BAR), Sense::hover());
                ui.painter().rect_filled(bar, 0.0, bar_bg);
                ui.painter().text(
                    bar.left_center() + Vec2::new(12.0, 0.0),
                    Align2::LEFT_CENTER,
                    self.detached_sessions[index].tab.label(),
                    FontId::proportional(13.0),
                    Color32::from_rgb(0xE5, 0xE7, 0xEB),
                );
                if self.broadcast_input {
                    paint_broadcast_badge(ui, bar, bar.left() + 120.0);
                }
                let reattach_rect = Rect::from_center_size(
                    Pos2::new(bar.right() - 8.0 - TOOL_SIZE * 0.5, bar.center().y),
                    Vec2::splat(TOOL_SIZE),
                );
                if reattach_button_at(ui, reattach_rect) {
                    reattach = true;
                }

                let available = ui.available_size();
                self.cell_size = measure_cell(ui, &self.draft);
                let content_sense = if self.claude_menu.is_some() || self.split_drag.is_some() {
                    Sense::hover()
                } else {
                    Sense::click()
                };
                let (content, response) = ui.allocate_exact_size(available, content_sense);
                let Some(term) = self.detached_sessions[index].tab.terminal_tab() else {
                    return;
                };
                let mut rects = Vec::new();
                term.layout.pane_rects(content, &mut rects);
                let focused_id = term.focused;
                let panes: Vec<(u64, Rect)> = rects;

                if ui.input(|i| {
                    i.modifiers.ctrl
                        && !i.modifiers.shift
                        && !i.modifiers.alt
                        && i.key_pressed(Key::F)
                }) {
                    self.search.open_for(focused_id);
                    self.refresh_search_matches();
                }
                if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(Key::P)) {
                    self.toggle_palette();
                }
                if self.search.open && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.search.close();
                }
                if self.claude_menu.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.claude_menu = None;
                }
                if !self.search.open && (response.clicked() || !response.has_focus()) {
                    response.request_focus();
                }
                let mut detached_dividers = Vec::new();
                if let Some(term) = self.detached_sessions[index].tab.terminal_tab() {
                    term.layout.split_dividers(content, &mut detached_dividers);
                }
                if response.clicked()
                    && let Some(pos) = response.interact_pointer_pos()
                    && !Self::pointer_on_divider(&detached_dividers, pos)
                    && let Some((pane_id, _)) = panes.iter().find(|(_, rect)| rect.contains(pos))
                    && let Some(term) = self.detached_sessions[index].tab.terminal_tab_mut()
                {
                    term.focused = *pane_id;
                }
                self.handle_detached_input(ui, index);

                let cursor_visible = cursor_blink_visible(ui, self.draft.cursor_blink);
                let cell = self.cell_size;
                for (pane_id, rect) in &panes {
                    let (cols, rows) = pane_grid_size(*rect, cell);
                    let painted =
                        self.detached_sessions[index]
                            .tab
                            .pane_mut(*pane_id)
                            .map(|pane| {
                                let resized = pane.sync_size(cols, rows);
                                (
                                    pane.terminal.snapshot(),
                                    pane.exited,
                                    pane.error.clone(),
                                    resized,
                                )
                            });
                    if let Some((snapshot, exited, error, resized)) = painted {
                        if resized && let Some(client) = self.client.as_mut() {
                            let px_w =
                                (cell.x * cols as f32).round().clamp(0.0, u16::MAX as f32) as u16;
                            let px_h =
                                (cell.y * rows as f32).round().clamp(0.0, u16::MAX as f32) as u16;
                            client.resize(*pane_id, cols, rows, px_w, px_h);
                        }
                        let show_cursor = cursor_visible && *pane_id == focused_id;
                        self.paint_grid(ui, *rect, &snapshot, show_cursor);
                        let row_maps = crate::bidi::maps_for_snapshot(&snapshot);
                        let offset = self.detached_sessions[index]
                            .tab
                            .terminal_tab()
                            .and_then(|term| term.pane(*pane_id))
                            .map(|pane| pane.terminal.display_offset());
                        if let Some(offset) = offset
                            && self.search.open
                            && self.search.pane_id == *pane_id
                        {
                            search_ui::paint_highlights(
                                ui,
                                *rect,
                                cell,
                                pane_content_origin(*rect),
                                offset,
                                &self.search.matches,
                                self.search.current_match(),
                                &row_maps,
                            );
                        }
                        if exited {
                            ui.painter().text(
                                rect.left_bottom() + Vec2::new(PAD, -PAD),
                                Align2::LEFT_BOTTOM,
                                "[shell exited]",
                                FontId::monospace(12.0),
                                Color32::from_rgb(0xa1, 0xa1, 0xaa),
                            );
                        }
                        if let Some(error) = error {
                            ui.painter().text(
                                pane_content_origin(*rect),
                                Align2::LEFT_TOP,
                                error,
                                FontId::monospace(12.0),
                                Color32::from_rgb(0xf4, 0x71, 0x71),
                            );
                        }
                    }
                    let focused = *pane_id == focused_id;
                    ui.painter().rect_stroke(
                        *rect,
                        0.0,
                        Stroke::new(
                            if focused { 1.6 } else { 1.0 },
                            if focused {
                                FOCUS_BORDER
                            } else {
                                Color32::from_rgb(0x2E, 0x34, 0x46)
                            },
                        ),
                        StrokeKind::Inside,
                    );
                    let tag = self.detached_sessions[index]
                        .tab
                        .terminal_tab()
                        .and_then(|term| term.pane(*pane_id))
                        .and_then(|pane| pane.env_tag);
                    paint_pane_env_tag(ui, *rect, *pane_id, tag);
                    if self.pane_is_claude_linked(*pane_id) {
                        ui.painter().rect_stroke(
                            *rect,
                            0.0,
                            Stroke::new(1.4, Color32::from_rgb(0x1F, 0x7A, 0x63)),
                            StrokeKind::Inside,
                        );
                    }
                }
                self.handle_split_dividers(
                    ui,
                    Some(index),
                    content,
                    &detached_dividers,
                    focused_id,
                );
                let claude_action = self
                    .claude_menu
                    .as_mut()
                    .filter(|menu| menu.detached == Some(index))
                    .map(|menu| claude_link::show_menu(ui, menu))
                    .unwrap_or(ClaudeMenuAction::None);
                if !matches!(claude_action, ClaudeMenuAction::None) {
                    self.handle_claude_menu_action(claude_action);
                }
                if self.search.open
                    && let Some((_, rect)) = panes
                        .iter()
                        .find(|(pane_id, _)| *pane_id == self.search.pane_id)
                {
                    let action = search_ui::show(ui, *rect, &mut self.search);
                    self.handle_search_action(action);
                }
            });
        self.paint_status_bar_overlay(ui, bar_bg);

        reattach
    }

    fn handle_detached_input(&mut self, ui: &egui::Ui, index: usize) {
        if ui.ctx().any_popup_open()
            || self.search.open
            || self.palette.open
            || self.claude_menu.is_some()
        {
            return;
        }
        let events = ui.input(|i| i.events.clone());
        let pasted_this_frame = events
            .iter()
            .any(|event| matches!(event, egui::Event::Paste(_)));
        let mut copied_this_frame = false;
        for event in events {
            match event {
                egui::Event::Paste(text) => {
                    let ids = self.detached_input_pane_ids(index);
                    self.send_encoded_to_panes(&ids, |pane| {
                        Some(pane.terminal.encode_paste(&text))
                    });
                }
                egui::Event::Copy => {
                    if let Some(pane_id) = self
                        .detached_sessions
                        .get(index)
                        .and_then(|session| session.tab.focused_pane())
                        .map(|pane| pane.id)
                    {
                        copied_this_frame |= self.copy_pane_selection(ui.ctx(), pane_id);
                    }
                }
                egui::Event::Text(text) => {
                    let mods = ui.input(|i| i.modifiers);
                    if mods.ctrl || mods.alt {
                        continue;
                    }
                    if text.chars().all(|ch| !ch.is_control()) {
                        let ids = self.detached_input_pane_ids(index);
                        self.send_encoded_to_panes(&ids, |pane| {
                            Some(pane.terminal.encode_text(&text))
                        });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if modifiers.ctrl && !modifiers.shift && !modifiers.alt && key == Key::F {
                        continue;
                    }
                    if modifiers.ctrl && modifiers.shift && key == Key::P {
                        continue;
                    }
                    if (modifiers.ctrl && !modifiers.alt && key == Key::V)
                        || (modifiers.command && key == Key::V)
                    {
                        if !pasted_this_frame {
                            let ids = self.detached_input_pane_ids(index);
                            self.paste_clipboard_into(&ids);
                        }
                        continue;
                    }
                    if modifiers.ctrl && !modifiers.shift && !modifiers.alt && key == Key::C {
                        if let Some(pane_id) = self
                            .detached_sessions
                            .get(index)
                            .and_then(|session| session.tab.focused_pane())
                            .map(|pane| pane.id)
                        {
                            copied_this_frame |= self.copy_pane_selection(ui.ctx(), pane_id);
                        }
                        if copied_this_frame {
                            continue;
                        }
                    }
                    if let Some(term_key) = map_key(key, modifiers) {
                        let mods = KeyModifiers {
                            ctrl: modifiers.ctrl,
                            alt: modifiers.alt,
                            shift: modifiers.shift,
                        };
                        let ids = self.detached_input_pane_ids(index);
                        self.send_encoded_to_panes(&ids, |pane| {
                            pane.terminal.encode_key(term_key, mods)
                        });
                    }
                }
                egui::Event::MouseWheel { delta, .. } => {
                    let lines = if delta.y.abs() >= 1.0 {
                        delta.y.round() as i32
                    } else if delta.y > 0.0 {
                        1
                    } else if delta.y < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if lines != 0
                        && let Some(pane) = self
                            .detached_sessions
                            .get_mut(index)
                            .and_then(|session| session.tab.focused_pane_mut())
                    {
                        pane.terminal.scroll(Scroll::Delta(lines));
                    }
                }
                _ => {}
            }
        }
    }
}

fn apply_theme(ctx: &egui::Context, config: &AppConfig) {
    let palette = Palette::for_theme(config.theme);
    if config.theme.is_light() {
        ctx.set_theme(egui::Theme::Light);
    } else {
        ctx.set_theme(egui::Theme::Dark);
    }
    let mut visuals = if config.theme.is_light() {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    let bg = rgb_to_color32(palette.background());
    visuals.panel_fill = bg;
    visuals.window_fill = bg;
    visuals.extreme_bg_color = bg;
    visuals.override_text_color = Some(rgb_to_color32(palette.foreground()));
    ctx.set_visuals(visuals);
}

fn apply_font_family(ctx: &egui::Context, family: &str) {
    let mut fonts = FontDefinitions::default();
    let family = family.trim();
    if !family.is_empty()
        && let Some(bytes) = load_system_font(family)
    {
        fonts
            .font_data
            .insert(family.to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, family.to_owned());
    }
    ctx.set_fonts(fonts);
}

fn load_system_font(family: &str) -> Option<Vec<u8>> {
    let key = family.trim().to_ascii_lowercase();
    let candidates: &[&str] = match key.as_str() {
        "consolas" => &["consola.ttf", "Consolas.ttf"],
        "cascadia mono" | "cascadia code" | "cascadiamono" => {
            &["CascadiaMono.ttf", "CascadiaCode.ttf", "cascadiamono.ttf"]
        }
        "courier new" | "courier" => &["cour.ttf", "Courier New.ttf"],
        "lucida console" => &["lucon.ttf"],
        "menlo" => &["Menlo.ttc", "Menlo.ttf"],
        "monaco" => &["Monaco.ttf"],
        "dejavu sans mono" | "dejavusansmono" => {
            &["DejaVuSansMono.ttf", "dejavu/DejaVuSansMono.ttf"]
        }
        "liberation mono" => &["LiberationMono-Regular.ttf"],
        "noto sans mono" => &["NotoSansMono-Regular.ttf"],
        _ => return load_font_by_filename(family),
    };
    candidates.iter().find_map(|name| read_font_file(name))
}

fn load_font_by_filename(family: &str) -> Option<Vec<u8>> {
    let compact = family.replace(' ', "");
    for name in [
        format!("{family}.ttf"),
        format!("{compact}.ttf"),
        format!("{family}.otf"),
    ] {
        if let Some(bytes) = read_font_file(&name) {
            return Some(bytes);
        }
    }
    None
}

fn read_font_file(name: &str) -> Option<Vec<u8>> {
    for dir in font_dirs() {
        let path = dir.join(name);
        if let Ok(bytes) = std::fs::read(&path) {
            return Some(bytes);
        }
    }
    None
}

fn font_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(windir) = std::env::var_os("WINDIR") {
            dirs.push(std::path::PathBuf::from(windir).join("Fonts"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(std::path::PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(std::path::PathBuf::from("/System/Library/Fonts"));
        dirs.push(std::path::PathBuf::from("/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(std::path::PathBuf::from(home).join("Library/Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(std::path::PathBuf::from("/usr/share/fonts"));
        dirs.push(std::path::PathBuf::from("/usr/local/share/fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(std::path::PathBuf::from(home).join(".local/share/fonts"));
            dirs.push(std::path::PathBuf::from(home).join(".fonts"));
        }
    }
    dirs
}

fn terminal_font(config: &AppConfig) -> FontId {
    FontId::new(config.font_size, FontFamily::Monospace)
}

fn measure_cell(ui: &egui::Ui, config: &AppConfig) -> Vec2 {
    let font = terminal_font(config);
    ui.ctx().fonts_mut(|fonts| {
        let galley = fonts.layout_no_wrap("M".into(), font.clone(), Color32::WHITE);
        Vec2::new(galley.size().x.max(1.0), fonts.row_height(&font).max(1.0))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneChromeAction {
    None,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneMenuAction {
    Copy,
    Paste,
    SplitVertical,
    SplitHorizontal,
    Close,
    Search,
    CopyTail(usize),
    CopyTailPrompt,
    ExportScrollback,
    SetPaneTag(Option<EnvTag>),
    SetTabTag(Option<EnvTag>),
}

#[derive(Clone, Copy)]
enum PaneDrop {
    Swap,
    Dock { dir: SplitDir, source_first: bool },
}

fn paint_idle_state(ui: &egui::Ui, rect: Rect) {
    ui.painter().text(
        rect.center() - Vec2::new(0.0, 12.0),
        Align2::CENTER_CENTER,
        "No open sessions",
        FontId::proportional(18.0),
        Color32::from_rgb(0xE5, 0xE7, 0xEB),
    );
    let hint = if cfg!(target_os = "macos") {
        "Click here or press Cmd+Shift+T to start a new session"
    } else {
        "Click here or press Ctrl+Shift+T to start a new session"
    };
    ui.painter().text(
        rect.center() + Vec2::new(0.0, 14.0),
        Align2::CENTER_CENTER,
        hint,
        FontId::proportional(13.0),
        Color32::from_rgb(0x8E, 0x95, 0xA8),
    );
}

fn pane_content_origin(rect: Rect) -> Pos2 {
    Pos2::new(rect.left() + PAD, rect.top() + PANE_TOP)
}

fn pane_grid_size(rect: Rect, cell: Vec2) -> (u16, u16) {
    let cols = (((rect.width() - PAD * 2.0) / cell.x).floor() as i32).max(2) as u16;
    let rows = (((rect.height() - PANE_TOP - PAD) / cell.y).floor() as i32).max(1) as u16;
    (cols, rows)
}

fn pane_close_rect(pane_rect: Rect) -> Rect {
    let right = pane_rect.right() - 6.0;
    let y = pane_rect.top() + PANE_TOP * 0.5;
    Rect::from_center_size(Pos2::new(right - PANE_BTN * 0.5, y), Vec2::splat(PANE_BTN))
}

fn pane_drag_handle(pane_rect: Rect) -> Rect {
    let close_left = pane_close_rect(pane_rect).left();
    let max_right = (close_left - 8.0).max(pane_rect.left() + 8.0);
    let width = PANE_DRAG_W.min((max_right - pane_rect.left() - 8.0).max(28.0));
    let mut handle = Rect::from_center_size(
        Pos2::new(pane_rect.center().x, pane_rect.top() + PANE_DRAG_H * 0.5),
        Vec2::new(width, PANE_DRAG_H - 2.0),
    );
    if handle.right() > max_right {
        handle = handle.translate(Vec2::new(max_right - handle.right(), 0.0));
    }
    if handle.left() < pane_rect.left() + 4.0 {
        handle = handle.translate(Vec2::new(pane_rect.left() + 4.0 - handle.left(), 0.0));
    }
    handle
}

fn paint_pane_drag_handle(
    ui: &egui::Ui,
    handle: Rect,
    focused: bool,
    hovered: bool,
    dragging: bool,
) {
    let active = hovered || dragging;
    if focused || active {
        ui.painter().rect_filled(
            handle,
            8.0,
            Color32::from_rgba_unmultiplied(0x10, 0x12, 0x1A, if active { 220 } else { 176 }),
        );
    }
    let color = if active {
        Color32::from_rgb(0x7E, 0xE0, 0xC6)
    } else if focused {
        Color32::from_rgb(0xF4, 0xF4, 0xF5)
    } else {
        Color32::from_rgb(0xC5, 0xCB, 0xD8)
    };
    let y = handle.center().y;
    let mid = handle.center().x;
    for dx in [-9.0, 0.0, 9.0] {
        ui.painter()
            .circle_filled(Pos2::new(mid + dx, y), 1.8, color);
    }
}

fn drop_action(rect: Rect, pos: Pos2) -> PaneDrop {
    let nx = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let ny = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    if nx < DROP_EDGE {
        PaneDrop::Dock {
            dir: SplitDir::Horizontal,
            source_first: true,
        }
    } else if nx > 1.0 - DROP_EDGE {
        PaneDrop::Dock {
            dir: SplitDir::Horizontal,
            source_first: false,
        }
    } else if ny < DROP_EDGE {
        PaneDrop::Dock {
            dir: SplitDir::Vertical,
            source_first: true,
        }
    } else if ny > 1.0 - DROP_EDGE {
        PaneDrop::Dock {
            dir: SplitDir::Vertical,
            source_first: false,
        }
    } else {
        PaneDrop::Swap
    }
}

fn dock_preview_rect(rect: Rect, dir: SplitDir, source_first: bool) -> Rect {
    match (dir, source_first) {
        (SplitDir::Horizontal, true) => {
            Rect::from_min_max(rect.min, Pos2::new(rect.center().x, rect.bottom()))
        }
        (SplitDir::Horizontal, false) => {
            Rect::from_min_max(Pos2::new(rect.center().x, rect.top()), rect.max)
        }
        (SplitDir::Vertical, true) => {
            Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.center().y))
        }
        (SplitDir::Vertical, false) => {
            Rect::from_min_max(Pos2::new(rect.left(), rect.center().y), rect.max)
        }
    }
}

fn cell_at(rect: Rect, pos: Pos2, cell: Vec2) -> Option<(usize, usize, bool)> {
    if cell.x <= 0.0 || cell.y <= 0.0 {
        return None;
    }
    let local = pos - pane_content_origin(rect);
    let col = (local.x / cell.x).floor().max(0.0) as usize;
    let row = (local.y / cell.y).floor().max(0.0) as usize;
    let right = local.x - col as f32 * cell.x > cell.x * 0.5;
    Some((col, row, right))
}

fn paint_pane_env_tag(ui: &mut egui::Ui, pane_rect: Rect, pane_id: u64, tag: Option<EnvTag>) {
    let Some(tag) = tag else {
        return;
    };
    let color = sidebar::env_tag_color(tag);
    let label = tag.label();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(9.0), color);
    let size = Vec2::new(galley.size().x + 10.0, 14.0);
    let rect = Rect::from_min_size(
        Pos2::new(pane_rect.left() + 6.0, pane_rect.top() + 4.0),
        size,
    );
    ui.painter()
        .rect_filled(rect, 3.0, color.gamma_multiply(0.18));
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, color);
    let response = ui.interact(
        rect,
        ui.scope_id().with(("pane-env-tag", pane_id)),
        Sense::hover(),
    );
    if response.hovered() {
        egui::Tooltip::always_open(
            ui.ctx().clone(),
            ui.layer_id(),
            ui.scope_id().with(("pane-env-tag-tip", pane_id)),
            rect,
        )
        .show(|ui| {
            ui.label(tag.tooltip());
        });
    }
}

fn broadcast_button_at(ui: &mut egui::Ui, rect: Rect, active: bool) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("broadcast-input"), Sense::click());
    let fill = if active {
        Color32::from_rgb(0x8A, 0x3B, 0x12)
    } else if response.hovered() {
        Color32::from_rgb(0x27, 0x2C, 0x3B)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let color = if active {
        Color32::from_rgb(0xF5, 0xB9, 0x4A)
    } else {
        Color32::from_rgb(0xE5, 0xE7, 0xEB)
    };
    ui.painter()
        .circle_stroke(rect.center(), 5.0, Stroke::new(1.4, color));
    ui.painter().circle_filled(rect.center(), 2.0, color);
    if response.hovered() {
        response.clone().on_hover_text(if active {
            "Broadcast is on for panes in this tab"
        } else {
            "Broadcast input to every pane in this tab"
        });
    }
    response.clicked()
}

fn paint_broadcast_badge(ui: &mut egui::Ui, bar: Rect, left: f32) -> Rect {
    let galley = ui.painter().layout_no_wrap(
        "BROADCAST".into(),
        FontId::proportional(10.0),
        Color32::from_rgb(0x1A, 0x12, 0x08),
    );
    let rect = Rect::from_center_size(
        Pos2::new(left + galley.size().x * 0.5 + 8.0, bar.center().y),
        Vec2::new(galley.size().x + 12.0, 16.0),
    );
    ui.painter()
        .rect_filled(rect, 4.0, Color32::from_rgb(0xF5, 0xB9, 0x4A));
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        Color32::from_rgb(0x1A, 0x12, 0x08),
    );
    let response = ui.interact(rect, ui.scope_id().with("broadcast-badge"), Sense::hover());
    if response.hovered() {
        response.on_hover_text("Typing is sent to every pane in the active tab");
    }
    rect
}

fn paint_pane_chrome(
    ui: &mut egui::Ui,
    pane_rect: Rect,
    pane_id: u64,
    focused: bool,
) -> PaneChromeAction {
    let hovered = ui.rect_contains_pointer(pane_rect);
    if !hovered && !focused {
        return PaneChromeAction::None;
    }

    let close_rect = pane_close_rect(pane_rect);
    if pane_chrome_button(
        ui,
        close_rect,
        ("pane-close", pane_id),
        Icon::X,
        "Close pane (Ctrl+Shift+Delete)",
    ) {
        PaneChromeAction::Close
    } else {
        PaneChromeAction::None
    }
}

fn pane_chrome_button(
    ui: &mut egui::Ui,
    rect: Rect,
    id_salt: (&str, u64),
    icon: Icon,
    tooltip: &str,
) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    let fill = if response.hovered() {
        Color32::from_rgba_unmultiplied(0x2E, 0x34, 0x46, 220)
    } else {
        Color32::from_rgba_unmultiplied(0x16, 0x18, 0x22, 180)
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let fg = if response.hovered() {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 200)
    };
    icons::paint(ui, rect.shrink(3.0), icon, fg);
    if response.hovered() {
        response.clone().on_hover_text(tooltip);
    }
    response.clicked()
}

fn cursor_blink_visible(ui: &egui::Ui, blink: bool) -> bool {
    if !blink {
        return true;
    }
    let phase = (ui.input(|i| i.time) * 1000.0 / BLINK_MS as f64) as i64;
    phase % 2 == 0
}

fn icon_button_at(ui: &mut egui::Ui, rect: Rect, id_salt: &str, icon: Icon) -> bool {
    let response = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    let fg = if response.hovered() {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 170)
    };
    icons::paint(ui, rect.shrink(3.0), icon, fg);
    if response.hovered() {
        let hint = match id_salt {
            "split-horizontal" => "Split right — choose a profile (Ctrl+Shift+D)",
            "split-vertical" => "Split down — choose a profile (Ctrl+Shift+E)",
            "toggle-sidebar" => "Toggle sidebar (Ctrl+B)",
            _ if cfg!(target_os = "macos") => "New session (Cmd+Shift+T)",
            _ => "New session (Ctrl+Shift+T)",
        };
        response.clone().on_hover_text(hint);
    }
    response.clicked()
}

fn handle_top_bar_window_gestures(
    ui: &egui::Ui,
    bar: Rect,
    bar_response: &egui::Response,
    blocked: &[Rect],
) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) else {
        return;
    };
    if !bar.contains(pos) || blocked.iter().any(|rect| rect.contains(pos)) {
        return;
    }

    if bar_response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if bar_response.double_clicked_by(PointerButton::Primary) {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

fn reattach_button_at(ui: &mut egui::Ui, rect: Rect) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("reattach-tab"), Sense::click());
    let fg = if response.hovered() {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 170)
    };
    icons::paint(ui, rect.shrink(3.0), Icon::Minimize2, fg);
    if response.hovered() {
        response
            .clone()
            .on_hover_text("Reattach tab to the main window");
    }
    response.clicked()
}

fn detach_button_at(ui: &mut egui::Ui, rect: Rect) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("detach-session"), Sense::click());
    let fg = if response.hovered() {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 170)
    };
    icons::paint(ui, rect.shrink(3.0), Icon::ExternalLink, fg);
    if response.hovered() {
        response
            .clone()
            .on_hover_text("Detach tab into a new window");
    }
    response.clicked()
}

fn sidebar_button_at(ui: &mut egui::Ui, rect: Rect, open: bool) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("toggle-sidebar"), Sense::click());
    if response.hovered() || open {
        ui.painter().rect_filled(
            rect,
            4.0,
            if open {
                Color32::from_rgb(0x2E, 0x34, 0x46)
            } else {
                Color32::from_rgba_unmultiplied(0x2E, 0x34, 0x46, 180)
            },
        );
    }
    let fg = if response.hovered() || open {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 170)
    };
    icons::paint(ui, rect.shrink(3.0), Icon::PanelLeft, fg);
    if response.hovered() {
        response.clone().on_hover_text("Toggle sidebar (Ctrl+B)");
    }
    response.clicked()
}

fn settings_button_at(ui: &mut egui::Ui, rect: Rect, active: bool) -> bool {
    let response = ui.interact(rect, ui.scope_id().with("settings-gear"), Sense::click());
    if response.hovered() || active {
        ui.painter().rect_filled(
            rect,
            4.0,
            if active {
                Color32::from_rgb(0x2E, 0x34, 0x46)
            } else {
                Color32::from_rgba_unmultiplied(0x2E, 0x34, 0x46, 180)
            },
        );
    }
    let fg = if response.hovered() || active {
        Color32::from_rgb(0xf4, 0xf4, 0xf5)
    } else {
        Color32::from_rgba_unmultiplied(0xd4, 0xd4, 0xd8, 170)
    };
    icons::paint(ui, rect.shrink(3.0), Icon::Settings, fg);
    if response.hovered() {
        response.clone().on_hover_text("Settings");
    }
    response.clicked()
}

fn map_key(key: Key, modifiers: egui::Modifiers) -> Option<TerminalKey> {
    match key {
        Key::Escape => Some(TerminalKey::Escape),
        Key::Enter => Some(TerminalKey::Enter),
        Key::Tab => Some(TerminalKey::Tab),
        Key::Backspace => Some(TerminalKey::Backspace),
        Key::Insert => Some(TerminalKey::Insert),
        Key::Delete => Some(TerminalKey::Delete),
        Key::Home => Some(TerminalKey::Home),
        Key::End => Some(TerminalKey::End),
        Key::PageUp => Some(TerminalKey::PageUp),
        Key::PageDown => Some(TerminalKey::PageDown),
        Key::ArrowUp => Some(TerminalKey::ArrowUp),
        Key::ArrowDown => Some(TerminalKey::ArrowDown),
        Key::ArrowLeft => Some(TerminalKey::ArrowLeft),
        Key::ArrowRight => Some(TerminalKey::ArrowRight),
        Key::F1 => Some(TerminalKey::F(1)),
        Key::F2 => Some(TerminalKey::F(2)),
        Key::F3 => Some(TerminalKey::F(3)),
        Key::F4 => Some(TerminalKey::F(4)),
        Key::F5 => Some(TerminalKey::F(5)),
        Key::F6 => Some(TerminalKey::F(6)),
        Key::F7 => Some(TerminalKey::F(7)),
        Key::F8 => Some(TerminalKey::F(8)),
        Key::F9 => Some(TerminalKey::F(9)),
        Key::F10 => Some(TerminalKey::F(10)),
        Key::F11 => Some(TerminalKey::F(11)),
        Key::F12 => Some(TerminalKey::F(12)),
        Key::Space if modifiers.ctrl => Some(TerminalKey::Char(' ')),
        Key::A if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('a')),
        Key::B if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('b')),
        Key::C if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('c')),
        Key::D if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('d')),
        Key::E if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('e')),
        Key::F if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('f')),
        Key::G if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('g')),
        Key::H if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('h')),
        Key::I if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('i')),
        Key::J if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('j')),
        Key::K if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('k')),
        Key::L if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('l')),
        Key::M if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('m')),
        Key::N if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('n')),
        Key::O if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('o')),
        Key::P if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('p')),
        Key::Q if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('q')),
        Key::R if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('r')),
        Key::S if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('s')),
        Key::T if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('t')),
        Key::U if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('u')),
        Key::V if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('v')),
        Key::W if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('w')),
        Key::X if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('x')),
        Key::Y if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('y')),
        Key::Z if modifiers.ctrl || modifiers.alt => Some(TerminalKey::Char('z')),
        _ => None,
    }
}

fn is_default_bg(color: alacritty_terminal::vte::ansi::Color) -> bool {
    matches!(
        color,
        alacritty_terminal::vte::ansi::Color::Named(NamedColor::Background)
    )
}

fn rgb_to_color32(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

fn with_opacity(color: Color32, opacity: f32) -> Color32 {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn default_export_path() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let dir = directories::UserDirs::new()
        .and_then(|dirs| dirs.desktop_dir().map(|path| path.to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    dir.join(format!("rubby-scrollback-{stamp}.log"))
        .display()
        .to_string()
}

fn tab_snapshot(tab: &Tab, term: &TerminalTab) -> TabSnapshot {
    TabSnapshot {
        id: tab.id,
        badge: term.badge.clone(),
        name: term.display_name(1),
        focused_pane_id: term.focused,
        layout: term.layout.to_node(),
        panes: term.panes.iter().map(|pane| pane.layout_meta()).collect(),
        env_tag: term.env_tag,
    }
}
