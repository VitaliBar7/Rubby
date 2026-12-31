//! Opt-in Claude Code context sharing from a split divider.

use std::path::Path;
use std::process::Command;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::sidebar;
use crate::tabs::{Pane, SplitDivider};

#[derive(Clone, Debug)]
pub struct PaneMeta {
    pub id: u64,
    pub command: String,
    pub badge: String,
    pub title: String,
    pub args: Vec<String>,
}

impl PaneMeta {
    pub fn from_pane(pane: &Pane) -> Self {
        Self {
            id: pane.id,
            command: pane.command.clone(),
            badge: pane.badge.clone(),
            title: pane.title.clone(),
            args: pane.args.clone(),
        }
    }
}

const LINK_SIZE: f32 = 16.0;
const MENU_W: f32 = 248.0;
const ACCENT: Color32 = Color32::from_rgb(0x1F, 0x7A, 0x63);
const BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x22);
const BORDER: Color32 = Color32::from_rgb(0x2E, 0x34, 0x46);
const TEXT: Color32 = Color32::from_rgb(0xE5, 0xE7, 0xEB);
const MUTED: Color32 = Color32::from_rgb(0x8E, 0x95, 0xA8);

#[derive(Clone, Debug)]
pub struct ClaudeLink {
    pub source: u64,
    pub target: u64,
}

#[derive(Clone, Debug)]
pub struct ClaudeMenu {
    pub source: u64,
    pub target: u64,
    pub anchor: Pos2,
    pub lines: String,
    pub include_meta: bool,
    pub submit_enter: bool,
    pub claude_choices: Vec<(u64, String)>,
    pub detached: Option<usize>,
}

#[derive(Clone, Debug)]
pub enum ClaudeMenuAction {
    None,
    Close,
    Unlink,
    Send,
    SelectTarget(u64),
}

pub fn is_claude_pane(pane: &PaneMeta) -> bool {
    let mut hay = format!("{} {} {}", pane.command, pane.badge, pane.title);
    for arg in &pane.args {
        hay.push(' ');
        hay.push_str(arg);
    }
    hay.to_ascii_lowercase().contains("claude")
}

pub fn claude_label(pane: &PaneMeta) -> String {
    if !pane.title.trim().is_empty() {
        pane.title.clone()
    } else if !pane.badge.trim().is_empty() {
        pane.badge.clone()
    } else {
        format!("pane {}", pane.id)
    }
}

pub fn resolve_link_panes(
    divider: &SplitDivider,
    focused: u64,
    panes: &[PaneMeta],
) -> Option<(u64, u64)> {
    let claude_ids: Vec<u64> = panes
        .iter()
        .filter(|pane| is_claude_pane(pane))
        .map(|pane| pane.id)
        .collect();
    if claude_ids.is_empty() {
        return None;
    }

    let first_claude = divider
        .first_leaves
        .iter()
        .copied()
        .find(|id| claude_ids.contains(id));
    let second_claude = divider
        .second_leaves
        .iter()
        .copied()
        .find(|id| claude_ids.contains(id));

    let target = if let Some(id) = first_claude.or(second_claude) {
        id
    } else if claude_ids.contains(&focused) {
        focused
    } else {
        claude_ids[0]
    };

    let source = if divider.first_leaves.contains(&focused) && focused != target {
        focused
    } else if divider.second_leaves.contains(&focused) && focused != target {
        focused
    } else if divider.first_leaves.contains(&target) {
        divider
            .second_leaves
            .iter()
            .copied()
            .find(|id| *id != target)
            .or_else(|| divider.second_leaves.first().copied())?
    } else {
        divider
            .first_leaves
            .iter()
            .copied()
            .find(|id| *id != target)
            .or_else(|| divider.first_leaves.first().copied())?
    };

    (source != target).then_some((source, target))
}

pub fn link_button_rect(divider: &SplitDivider) -> Rect {
    Rect::from_center_size(divider.rect.center(), Vec2::splat(LINK_SIZE))
}

pub fn divider_hit_rect(divider: &SplitDivider) -> Rect {
    divider.rect.expand(3.0)
}

pub fn paint_link_button(
    ui: &mut egui::Ui,
    divider: &SplitDivider,
    linked: bool,
    hovered: bool,
) -> egui::Response {
    let rect = link_button_rect(divider);
    let response = ui.interact(
        rect,
        ui.scope_id().with(("claude-link", divider.path.clone())),
        Sense::click(),
    );
    let fill = if linked {
        ACCENT
    } else if hovered || response.hovered() {
        Color32::from_rgb(0x2A, 0x31, 0x44)
    } else {
        BG
    };
    ui.painter().circle_filled(rect.center(), LINK_SIZE * 0.5, fill);
    ui.painter().circle_stroke(
        rect.center(),
        LINK_SIZE * 0.5,
        Stroke::new(1.0, if linked { ACCENT } else { BORDER }),
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "C",
        FontId::proportional(10.0),
        TEXT,
    );
    response
}

pub fn show_menu(ui: &mut egui::Ui, menu: &mut ClaudeMenu) -> ClaudeMenuAction {
    let mut action = ClaudeMenuAction::None;
    let pos = menu.anchor + Vec2::new(10.0, 10.0);
    egui::Area::new(ui.scope_id().with("claude-link-menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(BG)
                .stroke(Stroke::new(1.0, BORDER))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(MENU_W);
                    ui.label(
                        egui::RichText::new("Share context with Claude")
                            .color(TEXT)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    if menu.claude_choices.len() > 1 {
                        ui.label(egui::RichText::new("Claude pane").color(MUTED).small());
                        for (id, label) in &menu.claude_choices {
                            let selected = *id == menu.target;
                            if ui
                                .selectable_label(selected, label)
                                .clicked()
                            {
                                action = ClaudeMenuAction::SelectTarget(*id);
                            }
                        }
                        ui.add_space(6.0);
                    }
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Last lines").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut menu.lines)
                                .desired_width(56.0)
                                .hint_text("50"),
                        );
                    });
                    ui.checkbox(&mut menu.include_meta, "Include cwd / git summary");
                    ui.checkbox(&mut menu.submit_enter, "Submit with Enter");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Send context").clicked() {
                            action = ClaudeMenuAction::Send;
                        }
                        if ui.button("Unlink").clicked() {
                            action = ClaudeMenuAction::Unlink;
                        }
                        if ui.button("Close").clicked() {
                            action = ClaudeMenuAction::Close;
                        }
                    });
                    ui.label(
                        egui::RichText::new("Uses the selection if the source pane has one.")
                            .color(MUTED)
                            .small(),
                    );
                });
        });
    action
}

pub fn build_payload(
    body: &str,
    cwd: Option<&str>,
    include_meta: bool,
) -> String {
    let mut out = String::new();
    if include_meta {
        out.push_str("[Rubby context]\n");
        if let Some(cwd) = cwd.filter(|value| !value.is_empty()) {
            out.push_str("cwd: ");
            out.push_str(cwd);
            out.push('\n');
            if let Some(summary) = git_summary(cwd) {
                out.push_str("git: ");
                out.push_str(&summary);
                out.push('\n');
            }
        }
        out.push_str("---\n");
    }
    out.push_str(body.trim_end());
    out
}

pub fn git_summary(cwd: &str) -> Option<String> {
    let branch = sidebar::read_git_branch(Path::new(cwd));
    let status = Command::new("git")
        .args(["-C", cwd, "status", "--short", "--branch"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().replace('\n', "; "))
        .filter(|text| !text.is_empty());
    match (branch, status) {
        (Some(branch), Some(status)) => Some(format!("{branch} ({status})")),
        (Some(branch), None) => Some(branch),
        (None, Some(status)) => Some(status),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::tabs::{Layout, SplitDir};

    fn pane(id: u64, command: &str, title: &str) -> PaneMeta {
        let mut pane = Pane::local(
            id,
            80,
            24,
            title.into(),
            command.into(),
            Vec::new(),
            &AppConfig::default(),
        );
        pane.title = title.into();
        PaneMeta::from_pane(&pane)
    }

    #[test]
    fn detects_claude_from_command_or_title() {
        assert!(is_claude_pane(&pane(1, "claude", "shell")));
        assert!(is_claude_pane(&pane(2, "cmd.exe", "Claude Code")));
        assert!(!is_claude_pane(&pane(3, "cmd.exe", "CMD")));
    }

    #[test]
    fn resolves_adjacent_source_to_claude_target() {
        let mut layout = Layout::Leaf(1);
        assert!(layout.split_leaf(1, SplitDir::Horizontal, 2));
        let bounds = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(200.0, 80.0));
        let mut dividers = Vec::new();
        layout.split_dividers(bounds, &mut dividers);
        let panes = vec![pane(1, "cmd.exe", "CMD"), pane(2, "claude", "Claude")];
        assert_eq!(
            resolve_link_panes(&dividers[0], 1, &panes),
            Some((1, 2))
        );
    }

    #[test]
    fn payload_can_include_cwd_without_requiring_git() {
        let payload = build_payload("hello", Some("C:\\tmp\\not-a-repo"), true);
        assert!(payload.contains("cwd: C:\\tmp\\not-a-repo"));
        assert!(payload.contains("hello"));
        let plain = build_payload("hello", Some("C:\\tmp"), false);
        assert_eq!(plain, "hello");
    }
}
