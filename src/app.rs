//! Minimal eframe application: paint the terminal grid, forward input, and
//! repaint only when the PTY reader reports new output or the cursor blinks.

use std::sync::Arc;
use std::time::Duration;

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{CursorShape, NamedColor, Rgb};
use eframe::egui::{
    self, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Key, PointerButton, Pos2,
    Rect, Sense, Stroke, StrokeKind, Vec2, ViewportBuilder, ViewportClass, ViewportCommand,
    ViewportId,
};

use rubby_protocol::Message;

use crate::clipboard;
use crate::config::{AppConfig, CursorStyle};
use crate::daemon_client::DaemonClient;
use crate::icons::{self, Icon};
use crate::profile_picker::{self, PickerAction, PickerState, SplitTarget};
use crate::profiles::{self, Profile, ProfileKind};
use crate::settings_ui::{self, SettingsAction};
use crate::sidebar::{self, SidebarAction, SidebarState};
use crate::tabs::{self, Pane, SplitDir, Tab, Workspace};
use crate::terminal::{KeyModifiers, Palette, TerminalKey, TerminalNotice};
use rubby_protocol::TabSnapshot;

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
    applied_title: String,
    content_rect: Rect,
    client: Option<DaemonClient>,
    detached: bool,
    last_reconnect: Option<std::time::Instant>,
    pane_drag: Option<u64>,
    selecting_pane: Option<u64>,
    detached_sessions: Vec<DetachedSession>,
    sidebar_open: bool,
    sidebar: SidebarState,
}

struct DetachedSession {
    viewport_id: ViewportId,
    tab: Tab,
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
            applied_title: String::new(),
            content_rect: Rect::NOTHING,
            client: None,
            detached: false,
            last_reconnect: None,
            pane_drag: None,
            selecting_pane: None,
            detached_sessions: Vec::new(),
            sidebar_open,
            sidebar: SidebarState::new(),
        };
        app.connect_and_hydrate(Some(&cc.egui_ctx));
        app
    }

    fn sync_title(&mut self, ctx: &egui::Context) {
        if self.applied_title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(self.title.clone()));
            self.applied_title = self.title.clone();
        }
    }

    fn connect_and_hydrate(&mut self, ctx: Option<&egui::Context>) {
        let on_event = ctx.cloned();
        match DaemonClient::connect_or_spawn(move || {
            if let Some(ctx) = &on_event {
                ctx.request_repaint();
            }
        }) {
            Ok(mut client) => match client.attach() {
                Ok((panes, layout)) => {
                    self.client = Some(client);
                    self.hydrate_from_daemon(panes, layout);
                    self.notice = None;
                }
                Err(err) => {
                    self.notice = Some(format!("rubbyd attach failed: {err}"));
                }
            },
            Err(err) => {
                self.notice = Some(format!("Could not reach rubbyd: {err}"));
            }
        }
    }

    fn hydrate_from_daemon(
        &mut self,
        panes: Vec<rubby_protocol::PaneInfo>,
        layout: Option<rubby_protocol::LayoutSnapshot>,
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
            if let Some(client) = self.client.as_mut()
                && let Ok(snapshot) = client.snapshot(info.pane_id, self.applied.scrollback_lines)
            {
                let replies = pane.rehydrate(&snapshot.output, snapshot.seq, &self.applied);
                pane.status = snapshot.status;
                pane.exited = snapshot.exited;
                if !snapshot.title.trim().is_empty() {
                    pane.title = snapshot.title;
                }
                if !replies.is_empty() {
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
            self.notice = Some(err);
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
    ) -> Result<(), String> {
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
        self.persist_layout();
        Ok(())
    }

    fn persist_layout(&mut self) {
        let mut layout = self.workspace.snapshot_layout();
        for session in &self.detached_sessions {
            if let Some(term) = session.tab.terminal_tab() {
                layout.tabs.push(TabSnapshot {
                    id: session.tab.id,
                    badge: term.badge.clone(),
                    focused_pane_id: term.focused,
                    layout: term.layout.to_node(),
                    panes: term.panes.iter().map(|pane| pane.layout_meta()).collect(),
                });
            }
        }
        if let Some(client) = self.client.as_mut() {
            client.save_layout(layout);
        }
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

    fn detach_active_tab(&mut self, ctx: &egui::Context) {
        if self.workspace.settings_active() {
            self.notice = Some("Settings cannot be detached.".into());
            return;
        }
        if self
            .workspace
            .active_tab()
            .and_then(|tab| tab.terminal_tab())
            .is_none()
        {
            self.notice = Some("No tab to detach.".into());
            return;
        }
        if ctx.embed_viewports() {
            self.notice = Some("Could not open a detached window.".into());
            return;
        }

        let index = self.workspace.active;
        let Some(tab) = self.workspace.take_terminal_tab(index) else {
            self.notice = Some("Could not detach this tab.".into());
            return;
        };
        let viewport_id = ViewportId::from_hash_of(("rubby-detached-tab", tab.id));
        self.detached_sessions
            .push(DetachedSession { viewport_id, tab });
        self.persist_layout();
        self.notice = None;
        ctx.request_repaint();
    }

    fn reattach_session(&mut self, index: usize) {
        if index >= self.detached_sessions.len() {
            return;
        }
        let session = self.detached_sessions.remove(index);
        self.workspace.restore_tab(session.tab);
        self.notice = None;
        self.persist_layout();
    }

    fn fail_detached_session(&mut self, index: usize) {
        self.reattach_session(index);
        self.notice = Some("Could not open a detached window.".into());
    }

    fn ensure_connected(&mut self, ctx: &egui::Context) {
        if self.detached {
            return;
        }
        if self.client.as_ref().is_some_and(DaemonClient::is_connected) {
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
        self.notice = Some("Reconnecting to rubbyd…".into());
        self.client = None;
        self.connect_and_hydrate(Some(ctx));
        if self.client.is_some() {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn drain_pty(&mut self, ctx: Option<&egui::Context>) {
        if let Some(ctx) = ctx {
            self.ensure_connected(ctx);
        }
        let focused = self
            .workspace
            .active_tab()
            .and_then(|tab| tab.focused_pane())
            .map(|pane| pane.id);
        let mut focused_title = None;
        let mut pending_replies = Vec::new();

        while let Some(event) = self.client.as_ref().and_then(DaemonClient::try_event) {
            match event {
                Message::OutputBatch {
                    pane_id,
                    seq,
                    bytes,
                } => {
                    if let Some(pane) = self.pane_any_mut(pane_id) {
                        let replies = pane.apply_output(seq, &bytes);
                        if !replies.is_empty() {
                            pending_replies.push((pane_id, replies));
                        }
                        let notices = pane.take_notices();
                        let is_focused = focused == Some(pane_id);
                        for notice in notices {
                            match notice {
                                TerminalNotice::Title(_) | TerminalNotice::ResetTitle => {
                                    if is_focused {
                                        focused_title = Some(pane.title.clone());
                                    }
                                }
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
                        if info.cwd.is_some() {
                            pane.cwd = info.cwd;
                        }
                        if !info.title.trim().is_empty() {
                            pane.title = info.title;
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(client) = self.client.as_mut() {
            for (pane_id, replies) in pending_replies {
                client.send_input(pane_id, replies);
            }
        }

        let _ = ctx;

        if self.workspace.settings_active() {
            self.title = "Rubby — Settings".into();
        } else if let Some(title) = focused_title {
            self.title = if title.trim().is_empty() {
                "Rubby".into()
            } else {
                format!("Rubby — {title}")
            };
        } else if let Some(pane) = self
            .workspace
            .active_tab()
            .and_then(|tab| tab.focused_pane())
        {
            self.title = if pane.title.trim().is_empty() {
                "Rubby".into()
            } else {
                format!("Rubby — {}", pane.title)
            };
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
        consumed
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
            SidebarAction::FocusPane { pane_id } => self.focus_any_pane(pane_id),
        }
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
            self.notice = Some(err);
        } else {
            self.notice = None;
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
                self.notice = Some("SSH connections will be available in a later phase.".into());
                self.close_picker();
            }
            ProfileKind::Serial => {
                self.notice = Some(format!(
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
                    Ok(()) => {
                        self.notice = None;
                        self.close_picker();
                    }
                    Err(err) => {
                        self.notice = Some(format!("Failed to launch {}: {err}", profile.name));
                        self.close_picker();
                    }
                }
                let _ = ctx;
            }
        }
    }

    fn close_focused_session(&mut self) {
        let closing_settings = self.workspace.settings_active();
        let ids = self.workspace.close_focused();
        if !closing_settings {
            self.close_remote_panes(ids);
        }
        if closing_settings {
            self.draft = self.saved.clone();
            self.settings_status = None;
        }
    }

    fn close_pane(&mut self, tab_index: usize, pane_id: u64) {
        let ids = self.workspace.close_pane(tab_index, pane_id);
        self.close_remote_panes(ids);
        self.notice = None;
        if self.pane_drag == Some(pane_id) {
            self.pane_drag = None;
        }
        if self.selecting_pane == Some(pane_id) {
            self.selecting_pane = None;
        }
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
        if pane_response.clicked()
            || pane_response.secondary_clicked()
            || pane_response.is_pointer_button_down_on()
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
                .add_enabled(has_selection, egui::Button::new("Copy"))
                .clicked()
            {
                action = Some(PaneMenuAction::Copy);
                ui.close();
            }
            if ui
                .add_enabled(can_paste, egui::Button::new("Paste"))
                .clicked()
            {
                action = Some(PaneMenuAction::Paste);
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
        });

        let handle = pane_drag_handle(rect);
        let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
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
                if let Some((col, row, right)) = cell_at(rect, pos, cell)
                    && let Some(pane) = self.workspace.pane_mut(pane_id)
                {
                    pane.terminal.begin_selection(col, row, right);
                }
            }
        }
        if self.selecting_pane == Some(pane_id)
            && pane_response.dragged()
            && let Some(pos) = pointer
            && let Some((col, row, right)) = cell_at(rect, pos, cell)
            && let Some(pane) = self.workspace.pane_mut(pane_id)
        {
            pane.terminal.update_selection(col, row, right);
        }
        if pane_response.clicked()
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
                    let payload = self.workspace.pane_mut(pane_id).map(|pane| {
                        pane.terminal.clear_selection();
                        pane.terminal.encode_paste(&text)
                    });
                    if let Some(bytes) = payload {
                        self.send_pane_input(pane_id, bytes);
                    }
                }
            }
            PaneMenuAction::SplitVertical => self.open_split_picker(SplitDir::Horizontal),
            PaneMenuAction::SplitHorizontal => self.open_split_picker(SplitDir::Vertical),
            PaneMenuAction::Close => self.close_pane(tab_index, pane_id),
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
        if self.workspace.settings_active()
            || self.picker_open
            || self.pane_drag.is_some()
            || ui.ctx().any_popup_open()
        {
            return;
        }

        let events = ui.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Paste(text) => {
                    let payload = self.workspace.focused_pane_mut().map(|pane| {
                        pane.terminal.clear_selection();
                        (pane.id, pane.terminal.encode_paste(&text))
                    });
                    if let Some((pane_id, bytes)) = payload {
                        self.send_pane_input(pane_id, bytes);
                    }
                }
                egui::Event::Copy => {}
                egui::Event::Text(text) => {
                    let mods = ui.input(|i| i.modifiers);
                    if mods.ctrl || mods.alt {
                        continue;
                    }
                    if text.chars().all(|ch| !ch.is_control()) {
                        let payload = self.workspace.focused_pane_mut().map(|pane| {
                            pane.terminal.clear_selection();
                            (pane.id, pane.terminal.encode_text(&text))
                        });
                        if let Some((pane_id, bytes)) = payload {
                            self.send_pane_input(pane_id, bytes);
                        }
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
                    if (modifiers.ctrl && modifiers.shift && key == Key::V)
                        || (modifiers.command && key == Key::V)
                    {
                        continue;
                    }
                    if let Some(term_key) = map_key(key, modifiers) {
                        let mods = KeyModifiers {
                            ctrl: modifiers.ctrl,
                            alt: modifiers.alt,
                            shift: modifiers.shift,
                        };
                        let payload = self.workspace.focused_pane_mut().and_then(|pane| {
                            pane.terminal.clear_selection();
                            pane.terminal
                                .encode_key(term_key, mods)
                                .map(|bytes| (pane.id, bytes))
                        });
                        if let Some((pane_id, bytes)) = payload {
                            self.send_pane_input(pane_id, bytes);
                        }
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

        for row in 0..snapshot.rows {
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
                let fg_rgb = snapshot.palette.resolve(fg, bold, dim);
                let bg_rgb = snapshot.palette.resolve(bg_color, false, false);

                let x = origin.x + col as f32 * cell.x;
                let y = origin.y + row as f32 * cell.y;
                let width = if cell_data.flags.contains(Flags::WIDE_CHAR) {
                    cell.x * 2.0
                } else {
                    cell.x
                };
                let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, cell.y));

                if cell_data.selected {
                    painter.rect_filled(
                        cell_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(0x1F, 0x7A, 0x63, 140),
                    );
                } else if !is_default_bg(bg_color) || cell_data.flags.contains(Flags::INVERSE) {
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
            let x = origin.x + cursor.col as f32 * cell.x;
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
                    painter.rect_filled(cursor_rect, 0.0, cursor_color.gamma_multiply(0.55));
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

        let tabs_left = plus_rect.right() + 8.0;
        let tabs_right = split_h_rect.left() - 8.0;
        let tab_rects = self.paint_tabs(ui, bar, tabs_left, tabs_right);

        let mut blocked = vec![
            sidebar_rect,
            plus_rect,
            split_h_rect,
            split_v_rect,
            detach_rect,
            settings_rect,
        ];
        blocked.extend(tab_rects);
        handle_top_bar_window_gestures(ui, bar, &bar_response, &blocked);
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
        let mut tab_rects = Vec::new();

        for (index, tab) in self.workspace.tabs.iter().enumerate() {
            if x + 40.0 > right {
                break;
            }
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
            tab_rects.push(tab_rect);

            let close_rect = Rect::from_center_size(
                Pos2::new(tab_rect.right() - 10.0, tab_rect.center().y),
                Vec2::splat(14.0),
            );
            let tab_id = ui.scope_id().with(("tab", tab.id));
            let tab_response = ui.interact(tab_rect, tab_id, Sense::click());
            let close_response = ui.interact(close_rect, tab_id.with("close"), Sense::click());
            let mut label_x = tab_rect.left() + 8.0;
            if tab.is_settings() {
                let gear_rect = Rect::from_center_size(
                    Pos2::new(tab_rect.left() + 14.0, tab_rect.center().y),
                    Vec2::splat(12.0),
                );
                icons::paint(ui, gear_rect, Icon::Settings, Color32::WHITE);
                label_x = tab_rect.left() + 24.0;
            }
            ui.painter().text(
                Pos2::new(label_x, tab_rect.center().y),
                Align2::LEFT_CENTER,
                tab.label(),
                FontId::proportional(12.0),
                Color32::WHITE,
            );
            icons::paint(ui, close_rect, Icon::X, Color32::from_rgb(0xE5, 0xE7, 0xEB));
            if close_response.clicked() {
                close_index = Some(index);
            } else if tab_response.clicked() {
                activate = Some(index);
            }
            x += width;
        }

        if let Some(index) = close_index {
            let closing_settings = self
                .workspace
                .tabs
                .get(index)
                .is_some_and(|tab| tab.is_settings());
            let ids = self.workspace.close_tab(index);
            if closing_settings {
                self.draft = self.saved.clone();
                self.settings_status = None;
            } else {
                self.close_remote_panes(ids);
            }
        } else if let Some(index) = activate {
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
        if self.draft.cursor_blink {
            ctx.request_repaint_after(Duration::from_millis(BLINK_MS));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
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

        let palette = Palette::for_theme(self.draft.theme);
        let panel_bg = with_opacity(rgb_to_color32(palette.background()), self.draft.opacity);
        let bar_bg = with_opacity(Color32::from_rgb(0x16, 0x18, 0x22), self.draft.opacity);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(panel_bg))
            .show(ui, |ui| {
                self.paint_top_bar(ui, bar_bg);
                let body = ui.available_size();
                let mut sidebar_action = SidebarAction::None;
                ui.allocate_ui_with_layout(
                    body,
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        ui.set_min_size(body);
                        if self.sidebar_open {
                            let detached: Vec<&Pane> = self
                                .detached_sessions
                                .iter()
                                .filter_map(|session| session.tab.terminal_tab())
                                .flat_map(|term| term.panes.iter())
                                .collect();
                            sidebar_action = sidebar::show(
                                ui,
                                &mut self.sidebar,
                                &self.workspace,
                                &detached,
                                body.y,
                                self.draft.opacity,
                            );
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
                self.handle_sidebar_action(sidebar_action);
            });

        if self.picker_open {
            let action = profile_picker::show(ui.ctx(), &mut self.picker, &self.profiles);
            self.handle_picker_action(ui.ctx(), action);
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
        let (content, response) = ui.allocate_exact_size(available, Sense::click());
        self.content_rect = content;
        let panes = self.workspace.visible_layout(content);
        let focused_id = self
            .workspace
            .active_tab()
            .map(|tab| tab.focused_pane_id())
            .unwrap_or(0);

        if panes.is_empty() {
            paint_idle_state(ui, content);
            if !self.picker_open && response.clicked() {
                self.open_picker();
            }
        } else {
            if !self.picker_open {
                if response.clicked() || response.secondary_clicked() || !response.has_focus() {
                    response.request_focus();
                }
                if (response.clicked() || response.secondary_clicked())
                    && let Some(pos) = response.interact_pointer_pos()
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
                if !self.picker_open {
                    if paint_pane_chrome(ui, *rect, *pane_id, focused) == PaneChromeAction::Close {
                        close_pane = Some((*tab_index, *pane_id));
                    }
                    if let Some(action) = self.interact_pane(
                        ui,
                        *tab_index,
                        *pane_id,
                        *rect,
                        cell,
                        panes.len() > 1,
                        focused,
                    ) {
                        menu_action = Some((*tab_index, *pane_id, action));
                    }
                }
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
        }

        if let Some(notice) = &self.notice {
            ui.painter().text(
                content.left_bottom() + Vec2::new(PAD, -PAD),
                Align2::LEFT_BOTTOM,
                notice,
                FontId::proportional(12.0),
                Color32::from_rgb(0x8E, 0x95, 0xA8),
            );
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
            let title = self.detached_sessions[index]
                .tab
                .focused_pane()
                .map(|pane| {
                    if pane.title.trim().is_empty() {
                        format!("Rubby — {}", self.detached_sessions[index].tab.label())
                    } else {
                        format!("Rubby — {}", pane.title)
                    }
                })
                .unwrap_or_else(|| "Rubby".into());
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
                let reattach_rect = Rect::from_center_size(
                    Pos2::new(bar.right() - 8.0 - TOOL_SIZE * 0.5, bar.center().y),
                    Vec2::splat(TOOL_SIZE),
                );
                if reattach_button_at(ui, reattach_rect) {
                    reattach = true;
                }

                let available = ui.available_size();
                self.cell_size = measure_cell(ui, &self.draft);
                let (content, response) = ui.allocate_exact_size(available, Sense::click());
                let Some(term) = self.detached_sessions[index].tab.terminal_tab() else {
                    return;
                };
                let mut rects = Vec::new();
                term.layout.pane_rects(content, &mut rects);
                let focused_id = term.focused;
                let panes: Vec<(u64, Rect)> = rects;

                if response.clicked() || !response.has_focus() {
                    response.request_focus();
                }
                if response.clicked()
                    && let Some(pos) = response.interact_pointer_pos()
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
                }
            });

        reattach
    }

    fn handle_detached_input(&mut self, ui: &egui::Ui, index: usize) {
        if ui.ctx().any_popup_open() {
            return;
        }
        let events = ui.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Paste(text) => {
                    let payload = self.detached_sessions.get_mut(index).and_then(|session| {
                        session.tab.focused_pane_mut().map(|pane| {
                            pane.terminal.clear_selection();
                            (pane.id, pane.terminal.encode_paste(&text))
                        })
                    });
                    if let Some((pane_id, bytes)) = payload {
                        self.send_pane_input(pane_id, bytes);
                    }
                }
                egui::Event::Text(text) => {
                    let mods = ui.input(|i| i.modifiers);
                    if mods.ctrl || mods.alt {
                        continue;
                    }
                    if text.chars().all(|ch| !ch.is_control()) {
                        let payload = self.detached_sessions.get_mut(index).and_then(|session| {
                            session.tab.focused_pane_mut().map(|pane| {
                                pane.terminal.clear_selection();
                                (pane.id, pane.terminal.encode_text(&text))
                            })
                        });
                        if let Some((pane_id, bytes)) = payload {
                            self.send_pane_input(pane_id, bytes);
                        }
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(term_key) = map_key(key, modifiers) {
                        let mods = KeyModifiers {
                            ctrl: modifiers.ctrl,
                            alt: modifiers.alt,
                            shift: modifiers.shift,
                        };
                        let payload = self.detached_sessions.get_mut(index).and_then(|session| {
                            session.tab.focused_pane_mut().and_then(|pane| {
                                pane.terminal.clear_selection();
                                pane.terminal
                                    .encode_key(term_key, mods)
                                    .map(|bytes| (pane.id, bytes))
                            })
                        });
                        if let Some((pane_id, bytes)) = payload {
                            self.send_pane_input(pane_id, bytes);
                        }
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

fn pane_drag_handle(pane_rect: Rect) -> Rect {
    let close_left = pane_rect.right() - 6.0 - PANE_BTN;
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

    let right = pane_rect.right() - 6.0;
    let y = pane_rect.top() + PANE_TOP * 0.5;
    let close_rect =
        Rect::from_center_size(Pos2::new(right - PANE_BTN * 0.5, y), Vec2::splat(PANE_BTN));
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
