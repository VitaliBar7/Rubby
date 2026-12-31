//! Collapsible left sidebar: projects/workspaces and active agent sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, Vec2};
use rubby_protocol::PaneActivity;

use crate::icons::{self, Icon};
use crate::saved_layouts::SavedLayout;
use crate::tabs::{Pane, Tab, Workspace};
use rubby_protocol::EnvTag;

pub const SIDEBAR_W: f32 = 228.0;
const ROW_H: f32 = 36.0;
const SECTION_H: f32 = 22.0;
const PAD_X: f32 = 10.0;
const GIT_TTL: Duration = Duration::from_secs(2);

const BG: Color32 = Color32::from_rgb(0x14, 0x16, 0x1F);
const BORDER: Color32 = Color32::from_rgb(0x2E, 0x34, 0x46);
const MUTED: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);
const TEXT: Color32 = Color32::from_rgb(0xE5, 0xE7, 0xEB);
const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);
const HOVER: Color32 = Color32::from_rgb(0x22, 0x27, 0x36);
const ACTIVE_DOT: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
const IDLE_DOT: Color32 = Color32::from_rgb(0x6B, 0x72, 0x80);
const AGENT_DOT: Color32 = Color32::from_rgb(0xF5, 0xB9, 0x4A);

#[derive(Debug, Clone)]
pub enum SidebarAction {
    None,
    OpenProject { cwd: String },
    OpenProjectInEditor { cwd: String },
    FocusPane { pane_id: u64 },
    SaveLayout,
    LoadLayout { id: String },
    DeleteLayout { id: String },
    RenameLayout { id: String, name: String },
}

enum ProjectRowAction {
    None,
    Open,
    OpenInEditor,
}

#[derive(Clone)]
pub struct LayoutRename {
    pub id: String,
    pub draft: String,
    pub focus: bool,
}

#[derive(Clone)]
struct ProjectRow {
    cwd: String,
    folder: String,
    branch: Option<String>,
    active: bool,
    selected: bool,
}

#[derive(Clone)]
struct SessionRow {
    pane_id: u64,
    title: String,
    detail: String,
    idle: bool,
    agent: bool,
    selected: bool,
}

pub struct SidebarState {
    git_cache: HashMap<String, (Instant, Option<String>)>,
    pub layout_rename: Option<LayoutRename>,
}

impl SidebarState {
    pub fn new() -> Self {
        Self {
            git_cache: HashMap::new(),
            layout_rename: None,
        }
    }

    pub fn cancel_layout_rename(&mut self) {
        self.layout_rename = None;
    }

    pub fn renaming_layout(&self) -> bool {
        self.layout_rename.is_some()
    }

    fn git_branch(&mut self, cwd: &str) -> Option<String> {
        let now = Instant::now();
        if let Some((stamp, branch)) = self.git_cache.get(cwd)
            && now.duration_since(*stamp) < GIT_TTL
        {
            return branch.clone();
        }
        let branch = read_git_branch(Path::new(cwd));
        self.git_cache
            .insert(cwd.to_string(), (now, branch.clone()));
        branch
    }
}

pub fn show(
    ui: &mut egui::Ui,
    state: &mut SidebarState,
    workspace: &Workspace,
    detached: &[&Pane],
    layouts: &[SavedLayout],
    active_layout_id: Option<&str>,
    editor_label: &str,
    height: f32,
    opacity: f32,
) -> SidebarAction {
    let mut action = SidebarAction::None;
    ui.allocate_ui_with_layout(
        Vec2::new(SIDEBAR_W, height),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_size(Vec2::new(SIDEBAR_W, height));
            let rect = ui.max_rect();
            ui.painter()
                .rect_filled(rect, 0.0, with_opacity(BG, opacity));
            ui.painter()
                .vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0, BORDER));

            ui.add_space(8.0);
            paint_section_label(ui, "Projects");
            let projects = collect_projects(state, workspace, detached);
            if projects.is_empty() {
                paint_empty(ui, "No folders yet");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("sidebar-projects")
                    .max_height((height * 0.32).max(72.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_width(SIDEBAR_W);
                        for project in &projects {
                            match paint_project_row(ui, project, editor_label) {
                                ProjectRowAction::Open => {
                                    action = SidebarAction::OpenProject {
                                        cwd: project.cwd.clone(),
                                    };
                                }
                                ProjectRowAction::OpenInEditor => {
                                    action = SidebarAction::OpenProjectInEditor {
                                        cwd: project.cwd.clone(),
                                    };
                                }
                                ProjectRowAction::None => {}
                            }
                        }
                    });
            }

            ui.add_space(8.0);
            ui.painter().hline(
                (rect.left() + 10.0)..=(rect.right() - 10.0),
                ui.cursor().top(),
                Stroke::new(1.0, BORDER),
            );
            ui.add_space(8.0);
            paint_section_header(ui, "Layouts", "Save", &mut action);
            if layouts.is_empty() {
                paint_empty(ui, "No saved layouts");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("sidebar-layouts")
                    .max_height((height * 0.24).max(64.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_width(SIDEBAR_W);
                        for layout in layouts {
                            match paint_layout_row(
                                ui,
                                layout,
                                active_layout_id == Some(layout.id.as_str()),
                                &mut state.layout_rename,
                            ) {
                                LayoutRowAction::Load => {
                                    action = SidebarAction::LoadLayout {
                                        id: layout.id.clone(),
                                    };
                                }
                                LayoutRowAction::Delete => {
                                    action = SidebarAction::DeleteLayout {
                                        id: layout.id.clone(),
                                    };
                                }
                                LayoutRowAction::Rename { name } => {
                                    action = SidebarAction::RenameLayout {
                                        id: layout.id.clone(),
                                        name,
                                    };
                                }
                                LayoutRowAction::None => {}
                            }
                        }
                    });
            }

            ui.add_space(8.0);
            ui.painter().hline(
                (rect.left() + 10.0)..=(rect.right() - 10.0),
                ui.cursor().top(),
                Stroke::new(1.0, BORDER),
            );
            ui.add_space(8.0);
            paint_section_label(ui, "Agents");
            let sessions = collect_sessions(workspace, detached);
            if sessions.is_empty() {
                paint_empty(ui, "No active agents");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("sidebar-agents")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(SIDEBAR_W);
                        for session in &sessions {
                            if paint_session_row(ui, session) {
                                action = SidebarAction::FocusPane {
                                    pane_id: session.pane_id,
                                };
                            }
                        }
                    });
            }
        },
    );
    action
}

fn collect_projects(
    state: &mut SidebarState,
    workspace: &Workspace,
    detached: &[&Pane],
) -> Vec<ProjectRow> {
    let focused_cwd = workspace
        .active_tab()
        .and_then(Tab::focused_pane)
        .and_then(|pane| pane.cwd.clone())
        .map(|cwd| cwd_key(&cwd));
    let mut rows: Vec<ProjectRow> = Vec::new();
    let mut ingest = |pane: &Pane, selected_tab: bool| {
        let Some(raw) = pane.cwd.as_deref() else {
            return;
        };
        let cwd = normalize_cwd(raw);
        if cwd.is_empty() {
            return;
        }
        let key = cwd_key(&cwd);
        if let Some(existing) = rows.iter_mut().find(|row| cwd_key(&row.cwd) == key) {
            existing.active |= is_active(pane);
            existing.selected |= selected_tab && focused_cwd.as_deref() == Some(key.as_str());
            return;
        }
        rows.push(ProjectRow {
            folder: folder_name(&cwd),
            branch: state.git_branch(&cwd),
            active: is_active(pane),
            selected: selected_tab && focused_cwd.as_deref() == Some(key.as_str()),
            cwd,
        });
    };

    for (index, tab) in workspace.tabs.iter().enumerate() {
        let Some(term) = tab.terminal_tab() else {
            continue;
        };
        let selected_tab = index == workspace.active;
        for pane in &term.panes {
            ingest(pane, selected_tab);
        }
    }
    for pane in detached {
        ingest(pane, false);
    }
    rows
}

fn collect_sessions(workspace: &Workspace, detached: &[&Pane]) -> Vec<SessionRow> {
    let focused = workspace
        .active_tab()
        .map(Tab::focused_pane_id)
        .unwrap_or(0);
    let mut rows = Vec::new();
    let mut ingest = |pane: &Pane| {
        if pane.exited {
            return;
        }
        let agent = detect_agent(pane);
        if agent.is_none() && !is_long_running(pane) {
            return;
        }
        rows.push(SessionRow {
            pane_id: pane.id,
            title: session_title(pane, agent.as_deref()),
            detail: session_detail(pane, agent.as_deref()),
            idle: !is_active(pane),
            agent: agent.is_some(),
            selected: pane.id == focused,
        });
    };
    for tab in &workspace.tabs {
        if let Some(term) = tab.terminal_tab() {
            for pane in &term.panes {
                ingest(pane);
            }
        }
    }
    for pane in detached {
        ingest(pane);
    }
    rows.sort_by(|a, b| b.agent.cmp(&a.agent).then(a.idle.cmp(&b.idle)));
    rows
}

fn paint_section_label(ui: &mut egui::Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, SECTION_H), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left() + PAD_X, rect.center().y),
        Align2::LEFT_CENTER,
        label.to_ascii_uppercase(),
        FontId::proportional(10.0),
        MUTED,
    );
}

fn paint_section_header(
    ui: &mut egui::Ui,
    label: &str,
    action_label: &str,
    action: &mut SidebarAction,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, SECTION_H), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left() + PAD_X, rect.center().y),
        Align2::LEFT_CENTER,
        label.to_ascii_uppercase(),
        FontId::proportional(10.0),
        MUTED,
    );
    let save_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 28.0, rect.center().y),
        Vec2::new(40.0, 16.0),
    );
    let response = ui.interact(
        save_rect,
        ui.scope_id().with("sidebar-save-layout"),
        Sense::click(),
    );
    let color = if response.hovered() { TEXT } else { MUTED };
    ui.painter().text(
        save_rect.center(),
        Align2::CENTER_CENTER,
        action_label,
        FontId::proportional(10.0),
        color,
    );
    if response.hovered() {
        response
            .clone()
            .on_hover_text("Save the current workspace as a named layout");
    }
    if response.clicked() {
        *action = SidebarAction::SaveLayout;
    }
}

#[derive(Clone)]
enum LayoutRowAction {
    None,
    Load,
    Delete,
    Rename { name: String },
}

fn paint_layout_row(
    ui: &mut egui::Ui,
    layout: &SavedLayout,
    selected: bool,
    rename: &mut Option<LayoutRename>,
) -> LayoutRowAction {
    let renaming = rename.as_ref().is_some_and(|item| item.id == layout.id);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, ROW_H), Sense::click());
    paint_row_bg(ui, rect, selected, response.hovered() || renaming);
    let folder_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y - 6.0),
        Vec2::splat(12.0),
    );
    icons::paint(ui, folder_rect, Icon::Folder, TEXT);
    let mut renamed = None;
    if renaming {
        let edit_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 32.0, rect.top() + 4.0),
            Pos2::new(rect.right() - 28.0, rect.top() + 22.0),
        );
        if let Some(item) = rename.as_mut() {
            let edit = ui.put(
                edit_rect,
                egui::TextEdit::singleline(&mut item.draft)
                    .id(egui::Id::unique((
                        "sidebar-rename-layout",
                        layout.id.as_str(),
                    )))
                    .font(FontId::proportional(12.5))
                    .desired_width(edit_rect.width())
                    .text_color(TEXT),
            );
            if item.focus {
                edit.request_focus();
                item.focus = false;
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                renamed = Some(item.draft.clone());
            } else if edit.lost_focus()
                && !ui.input(|i| i.key_pressed(Key::Escape))
                && !edit.has_focus()
            {
                renamed = Some(item.draft.clone());
            }
        }
    } else {
        ui.painter().text(
            Pos2::new(rect.left() + 34.0, rect.center().y - 6.0),
            Align2::LEFT_CENTER,
            truncate(&layout.name, 18),
            FontId::proportional(12.5),
            TEXT,
        );
    }
    let detail = layout
        .project_cwd
        .as_deref()
        .map(folder_name)
        .unwrap_or_else(|| format!("{} tab(s)", layout.tabs.len()));
    ui.painter().text(
        Pos2::new(rect.left() + 34.0, rect.center().y + 8.0),
        Align2::LEFT_CENTER,
        truncate(&detail, 20),
        FontId::proportional(11.0),
        MUTED,
    );
    let delete_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 18.0, rect.center().y),
        Vec2::splat(16.0),
    );
    let delete = ui.interact(
        delete_rect,
        ui.scope_id()
            .with(("sidebar-delete-layout", layout.id.as_str())),
        Sense::click(),
    );
    if (response.hovered() || delete.hovered()) && !renaming {
        icons::paint(
            ui,
            delete_rect.shrink(3.0),
            Icon::X,
            if delete.hovered() { TEXT } else { MUTED },
        );
    }
    if response.hovered() && !renaming {
        let tip = layout
            .project_cwd
            .as_deref()
            .map(|cwd| format!("Open {} · {cwd} · double-click to rename", layout.name))
            .unwrap_or_else(|| format!("Open {} · double-click to rename", layout.name));
        response.clone().on_hover_text(tip);
    }
    if !renaming {
        response.context_menu(|ui| {
            if ui.button("Rename").clicked() {
                *rename = Some(LayoutRename {
                    id: layout.id.clone(),
                    draft: layout.name.clone(),
                    focus: true,
                });
                ui.close();
            }
        });
    }
    if let Some(name) = renamed {
        *rename = None;
        LayoutRowAction::Rename { name }
    } else if delete.clicked() {
        *rename = None;
        LayoutRowAction::Delete
    } else if !renaming && response.double_clicked() {
        *rename = Some(LayoutRename {
            id: layout.id.clone(),
            draft: layout.name.clone(),
            focus: true,
        });
        LayoutRowAction::None
    } else if !renaming && response.clicked() {
        LayoutRowAction::Load
    } else {
        LayoutRowAction::None
    }
}

pub fn env_tag_color(tag: EnvTag) -> Color32 {
    match tag {
        EnvTag::Local => Color32::from_rgb(0x34, 0xD3, 0x99),
        EnvTag::Staging => Color32::from_rgb(0xF5, 0xB9, 0x4A),
        EnvTag::Prod => Color32::from_rgb(0xF4, 0x71, 0x71),
    }
}

fn paint_empty(ui: &mut egui::Ui, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, 24.0), Sense::hover());
    ui.painter().text(
        Pos2::new(rect.left() + PAD_X, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        MUTED,
    );
}

fn paint_project_row(ui: &mut egui::Ui, row: &ProjectRow, editor_label: &str) -> ProjectRowAction {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, ROW_H), Sense::click());
    paint_row_bg(ui, rect, row.selected, response.hovered());
    let dot = if row.active { ACTIVE_DOT } else { IDLE_DOT };
    ui.painter().circle_filled(
        Pos2::new(rect.left() + 14.0, rect.center().y - 6.0),
        3.2,
        dot,
    );
    let folder_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 30.0, rect.center().y - 6.0),
        Vec2::splat(12.0),
    );
    icons::paint(ui, folder_rect, Icon::Folder, TEXT);
    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y - 6.0),
        Align2::LEFT_CENTER,
        truncate(&row.folder, 22),
        FontId::proportional(12.5),
        TEXT,
    );
    if let Some(branch) = &row.branch {
        let branch_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 30.0, rect.center().y + 8.0),
            Vec2::splat(10.0),
        );
        icons::paint(ui, branch_rect, Icon::GitBranch, MUTED);
        ui.painter().text(
            Pos2::new(rect.left() + 40.0, rect.center().y + 8.0),
            Align2::LEFT_CENTER,
            truncate(branch, 24),
            FontId::proportional(11.0),
            MUTED,
        );
    }
    if response.hovered() {
        response.clone().on_hover_text(&row.cwd);
    }
    let mut open_in_editor = false;
    response.context_menu(|ui| {
        if ui.button(format!("Open in {editor_label}")).clicked() {
            open_in_editor = true;
            ui.close();
        }
    });
    if open_in_editor {
        ProjectRowAction::OpenInEditor
    } else if response.clicked() {
        ProjectRowAction::Open
    } else {
        ProjectRowAction::None
    }
}

fn paint_session_row(ui: &mut egui::Ui, row: &SessionRow) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(SIDEBAR_W, ROW_H), Sense::click());
    paint_row_bg(ui, rect, row.selected, response.hovered());
    let dot = if row.idle {
        IDLE_DOT
    } else if row.agent {
        AGENT_DOT
    } else {
        ACTIVE_DOT
    };
    ui.painter().circle_filled(
        Pos2::new(rect.left() + 14.0, rect.center().y - 6.0),
        3.2,
        dot,
    );
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 30.0, rect.center().y - 6.0),
        Vec2::splat(12.0),
    );
    icons::paint(
        ui,
        icon_rect,
        if row.agent { Icon::Bot } else { Icon::Terminal },
        TEXT,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y - 6.0),
        Align2::LEFT_CENTER,
        truncate(&row.title, 22),
        FontId::proportional(12.5),
        TEXT,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y + 8.0),
        Align2::LEFT_CENTER,
        truncate(&row.detail, 26),
        FontId::proportional(11.0),
        MUTED,
    );
    response.clicked()
}

fn paint_row_bg(ui: &egui::Ui, rect: Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(6.0, 2.0)),
            6.0,
            ACCENT.gamma_multiply(0.85),
        );
    } else if hovered {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(6.0, 2.0)), 6.0, HOVER);
    }
}

fn is_active(pane: &Pane) -> bool {
    matches!(pane.status, PaneActivity::Running) && !pane.exited
}

fn is_long_running(pane: &Pane) -> bool {
    !pane.exited && !matches!(pane.status, PaneActivity::NeedsInput)
}

pub fn detect_agent(pane: &Pane) -> Option<String> {
    let haystacks = [
        pane.command.as_str(),
        pane.title.as_str(),
        pane.badge.as_str(),
        pane.foreground.as_deref().unwrap_or(""),
    ];
    for value in haystacks {
        if let Some(name) = agent_name(value) {
            return Some(name);
        }
    }
    for arg in &pane.args {
        if let Some(name) = agent_name(arg) {
            return Some(name);
        }
    }
    let command = pane.command.to_ascii_lowercase();
    if command_token(&command, "agent") {
        return Some("cursor".into());
    }
    if command_token(&command, "grok") || command_token(&command, "gork") {
        return Some("grok".into());
    }
    if let Some(foreground) = pane.foreground.as_deref() {
        let foreground = foreground.to_ascii_lowercase();
        if command_token(&foreground, "agent") || command_token(&foreground, "cursor-agent") {
            return Some("cursor".into());
        }
        if command_token(&foreground, "grok") || command_token(&foreground, "gork") {
            return Some("grok".into());
        }
        if command_token(&foreground, "claude") {
            return Some("claude".into());
        }
    }
    None
}

fn agent_name(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    const AGENTS: &[(&str, &str)] = &[
        ("claude", "claude"),
        ("codex", "codex"),
        ("opencode", "opencode"),
        ("aider", "aider"),
        ("gemini", "gemini"),
        ("cursor-agent", "cursor"),
        ("cursor agent", "cursor"),
        ("grok-build", "grok"),
        ("grok build", "grok"),
        ("grok.exe", "grok"),
        ("copilot", "copilot"),
    ];
    AGENTS.iter().find_map(|(needle, label)| {
        if lower.contains(needle) {
            Some((*label).to_string())
        } else {
            None
        }
    })
}

fn command_token(hay: &str, token: &str) -> bool {
    hay.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
        .any(|part| {
            let stem = part.strip_suffix(".exe").unwrap_or(part);
            let stem = stem.strip_suffix(".cmd").unwrap_or(stem);
            stem == token
        })
}

fn session_title(pane: &Pane, agent: Option<&str>) -> String {
    if let Some(agent) = agent {
        return agent.to_string();
    }
    if !pane.title.trim().is_empty() {
        pane.title.clone()
    } else {
        pane.badge.clone()
    }
}

fn session_detail(pane: &Pane, agent: Option<&str>) -> String {
    let state = if is_active(pane) { "active" } else { "idle" };
    let folder = pane
        .cwd
        .as_deref()
        .map(folder_name)
        .unwrap_or_else(|| pane.badge.clone());
    if let Some(agent) = agent {
        format!("{folder} · {state} · {agent}")
    } else {
        format!("{folder} · {state}")
    }
}

pub fn folder_name(cwd: &str) -> String {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(cwd)
        .to_string()
}

pub fn normalize_cwd(cwd: &str) -> String {
    let mut value = cwd.trim().trim_matches('"').to_string();
    #[cfg(windows)]
    {
        value = value.replace('/', "\\");
        while value.ends_with('\\') && value.len() > 3 {
            value.pop();
        }
    }
    #[cfg(not(windows))]
    {
        while value.ends_with('/') && value.len() > 1 {
            value.pop();
        }
    }
    value
}

pub fn cwd_key(cwd: &str) -> String {
    let value = normalize_cwd(cwd);
    #[cfg(windows)]
    {
        value.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        value
    }
}

pub fn cwd_eq(a: &str, b: &str) -> bool {
    cwd_key(a) == cwd_key(b)
}

fn truncate(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn with_opacity(color: Color32, opacity: f32) -> Color32 {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub fn read_git_branch(cwd: &Path) -> Option<String> {
    let git_dir = find_git_dir(cwd)?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    parse_git_head(head.trim())
}

fn find_git_dir(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        let candidate = dir.join(".git");
        if candidate.is_dir() {
            return Some(candidate);
        }
        if candidate.is_file()
            && let Ok(text) = std::fs::read_to_string(&candidate)
            && let Some(path) = text.trim().strip_prefix("gitdir:")
        {
            let resolved = dir.join(path.trim());
            if resolved.is_dir() {
                return Some(resolved);
            }
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn parse_git_head(head: &str) -> Option<String> {
    if let Some(rest) = head.strip_prefix("ref:") {
        let name = rest.trim();
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            return (!branch.is_empty()).then(|| branch.to_string());
        }
        return name
            .rsplit('/')
            .next()
            .filter(|part| !part.is_empty())
            .map(ToOwned::to_owned);
    }
    if head.len() >= 7 && head.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Some(head.chars().take(7).collect());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_head_ref_and_detached() {
        assert_eq!(
            parse_git_head("ref: refs/heads/feat/sidebar").as_deref(),
            Some("feat/sidebar")
        );
        assert_eq!(
            parse_git_head("abcdef1234567890").as_deref(),
            Some("abcdef1")
        );
    }

    #[test]
    fn folder_name_uses_last_component() {
        assert_eq!(folder_name(r"C:\Users\Helpdesk\Desktop\Rubby"), "Rubby");
    }

    #[test]
    fn detects_cursor_agent_and_claude() {
        assert_eq!(agent_name("cursor-agent").as_deref(), Some("cursor"));
        assert_eq!(agent_name("Cursor Agent").as_deref(), Some("cursor"));
        assert_eq!(agent_name("claude").as_deref(), Some("claude"));
        assert_eq!(agent_name("cmd.exe"), None);
        assert_eq!(agent_name("Grok Build").as_deref(), Some("grok"));
        assert_eq!(agent_name("grok.exe").as_deref(), Some("grok"));
    }
}
