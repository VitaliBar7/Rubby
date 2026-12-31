//! Named workspace layouts persisted next to `config.json`.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rubby_protocol::{EnvTag, LayoutNode, SplitDirWire};
use serde::{Deserialize, Serialize};

use crate::config::config_path;
use crate::tabs::{Layout, Pane, SplitDir, Tab, TerminalTab, Workspace};

const SAVED_LAYOUTS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayouts {
    pub version: u32,
    #[serde(default)]
    pub layouts: Vec<SavedLayout>,
}

impl Default for SavedLayouts {
    fn default() -> Self {
        Self {
            version: SAVED_LAYOUTS_VERSION,
            layouts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub project_cwd: Option<String>,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub badge: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub env_tag: Option<EnvTag>,
    pub focused_pane_id: u64,
    pub layout: LayoutNode,
    pub panes: Vec<SavedPane>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    pub id: u64,
    pub command: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub badge: String,
    #[serde(default)]
    pub env_tag: Option<EnvTag>,
}

impl SavedLayouts {
    pub fn load() -> Self {
        let path = saved_layouts_path();
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Self>(&text)
                .unwrap_or_default()
                .sanitized(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = saved_layouts_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(&self.clone().sanitized())
            .map_err(|err| format!("could not encode layouts: {err}"))?;
        fs::write(&path, json)
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
        Ok(path)
    }

    fn sanitized(mut self) -> Self {
        self.version = SAVED_LAYOUTS_VERSION;
        for layout in &mut self.layouts {
            layout.name = layout.name.trim().to_string();
            if layout.name.is_empty() {
                layout.name = "Layout".into();
            }
        }
        self.layouts.retain(|layout| !layout.tabs.is_empty());
        self
    }

    pub fn upsert(&mut self, layout: SavedLayout) {
        if let Some(existing) = self
            .layouts
            .iter_mut()
            .find(|item| item.name.eq_ignore_ascii_case(&layout.name))
        {
            *existing = layout;
        } else {
            self.layouts.push(layout);
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.layouts.retain(|layout| layout.id != id);
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<String, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Name cannot be empty.".into());
        }
        if self
            .layouts
            .iter()
            .any(|item| item.id != id && item.name.eq_ignore_ascii_case(&name))
        {
            return Err("A layout with that name already exists.".into());
        }
        let Some(layout) = self.layouts.iter_mut().find(|item| item.id == id) else {
            return Err("That layout is no longer saved.".into());
        };
        layout.name = name.clone();
        Ok(name)
    }

    pub fn get(&self, id: &str) -> Option<&SavedLayout> {
        self.layouts.iter().find(|layout| layout.id == id)
    }
}

pub fn saved_layouts_path() -> PathBuf {
    config_path()
        .parent()
        .map(|dir| dir.join("saved_layouts.json"))
        .unwrap_or_else(|| PathBuf::from("saved_layouts.json"))
}

pub fn capture_workspace(workspace: &Workspace, name: String) -> Option<SavedLayout> {
    let mut tabs = Vec::new();
    let mut project_cwd = None;
    for (index, tab) in workspace.tabs.iter().enumerate() {
        let Some(term) = tab.terminal_tab() else {
            continue;
        };
        if project_cwd.is_none() {
            project_cwd = term
                .focused_pane()
                .and_then(|pane| pane.cwd.clone())
                .or_else(|| term.panes.iter().find_map(|pane| pane.cwd.clone()));
        }
        tabs.push(SavedTab {
            badge: term.badge.clone(),
            name: workspace.tab_display_name(index),
            env_tag: term.env_tag,
            focused_pane_id: term.focused,
            layout: term.layout.to_node(),
            panes: term
                .panes
                .iter()
                .map(|pane| SavedPane {
                    id: pane.id,
                    command: pane.command.clone(),
                    args: pane.args.clone(),
                    cwd: pane.cwd.clone(),
                    badge: pane.badge.clone(),
                    env_tag: pane.env_tag,
                })
                .collect(),
        });
    }
    if tabs.is_empty() {
        return None;
    }
    Some(SavedLayout {
        id: new_layout_id(),
        name,
        project_cwd,
        tabs,
    })
}

pub fn default_layout_name(workspace: &Workspace) -> String {
    workspace
        .active_tab()
        .and_then(Tab::focused_pane)
        .and_then(|pane| pane.cwd.as_deref())
        .map(crate::sidebar::folder_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Layout".into())
}

pub fn first_leaf(node: &LayoutNode) -> Option<u64> {
    match node {
        LayoutNode::Leaf { pane_id } => Some(*pane_id),
        LayoutNode::Split { first, .. } => first_leaf(first),
    }
}

pub fn split_dir(dir: SplitDirWire) -> SplitDir {
    match dir {
        SplitDirWire::Horizontal => SplitDir::Horizontal,
        SplitDirWire::Vertical => SplitDir::Vertical,
    }
}

pub fn remap_layout(node: &LayoutNode, map: &[(u64, u64)]) -> Option<Layout> {
    match node {
        LayoutNode::Leaf { pane_id } => map
            .iter()
            .find(|(old, _)| old == pane_id)
            .map(|(_, new)| Layout::Leaf(*new)),
        LayoutNode::Split {
            dir,
            ratio,
            first,
            second,
        } => Some(Layout::Split {
            dir: split_dir(*dir),
            ratio: *ratio,
            first: Box::new(remap_layout(first, map)?),
            second: Box::new(remap_layout(second, map)?),
        }),
    }
}

pub fn tab_matches(term: &TerminalTab, saved: &SavedTab) -> bool {
    if term.panes.len() != saved.panes.len() {
        return false;
    }
    let mut used = vec![false; term.panes.len()];
    for saved_pane in &saved.panes {
        let Some(index) = term.panes.iter().enumerate().find_map(|(index, pane)| {
            (!used[index] && pane_matches(pane, saved_pane)).then_some(index)
        }) else {
            return false;
        };
        used[index] = true;
    }
    true
}

pub fn find_open_layout_tabs(
    workspace: &Workspace,
    detached: &[&Tab],
    layout: &SavedLayout,
) -> Option<Vec<u64>> {
    if layout.tabs.is_empty() {
        return None;
    }
    let mut candidates: Vec<(u64, &TerminalTab)> = workspace
        .tabs
        .iter()
        .filter_map(|tab| tab.terminal_tab().map(|term| (tab.id, term)))
        .collect();
    for tab in detached {
        if let Some(term) = tab.terminal_tab() {
            candidates.push((tab.id, term));
        }
    }
    let mut used = vec![false; candidates.len()];
    let mut ids = Vec::new();
    for saved_tab in &layout.tabs {
        let Some(index) = candidates
            .iter()
            .enumerate()
            .find_map(|(index, (_, term))| {
                (!used[index] && tab_matches(term, saved_tab)).then_some(index)
            })
        else {
            return None;
        };
        used[index] = true;
        ids.push(candidates[index].0);
    }
    if ids.len() == candidates.len() {
        Some(ids)
    } else {
        None
    }
}

pub fn find_layout_tabs(
    workspace: &Workspace,
    extra: &[&Tab],
    layout: &SavedLayout,
) -> Option<Vec<u64>> {
    if layout.tabs.is_empty() {
        return None;
    }
    let mut candidates: Vec<(u64, &TerminalTab)> = workspace
        .tabs
        .iter()
        .filter_map(|tab| tab.terminal_tab().map(|term| (tab.id, term)))
        .collect();
    for tab in extra {
        if let Some(term) = tab.terminal_tab() {
            candidates.push((tab.id, term));
        }
    }
    let mut used = vec![false; candidates.len()];
    let mut ids = Vec::new();
    for saved_tab in &layout.tabs {
        let Some(index) = candidates
            .iter()
            .enumerate()
            .find_map(|(index, (_, term))| {
                (!used[index] && tab_matches(term, saved_tab)).then_some(index)
            })
        else {
            return None;
        };
        used[index] = true;
        ids.push(candidates[index].0);
    }
    Some(ids)
}

pub fn workspace_matches_layout(
    workspace: &Workspace,
    detached: &[&Tab],
    layout: &SavedLayout,
) -> bool {
    find_open_layout_tabs(workspace, detached, layout).is_some()
}

fn cwd_eq(a: &str, b: &str) -> bool {
    a.replace('/', "\\")
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(b.replace('/', "\\").trim_end_matches('\\'))
}

fn pane_matches(pane: &Pane, saved: &SavedPane) -> bool {
    if !pane.command.eq_ignore_ascii_case(&saved.command) || pane.args != saved.args {
        return false;
    }
    match (pane.cwd.as_deref(), saved.cwd.as_deref()) {
        (Some(live), Some(saved)) => cwd_eq(live, saved),
        (None, _) | (_, None) => true,
    }
}

pub fn apply_saved_tab_meta(term: &mut TerminalTab, saved: &SavedTab, id_map: &[(u64, u64)]) {
    term.badge = saved.badge.clone();
    term.name = saved.name.trim().to_string();
    term.env_tag = saved.env_tag;
    if let Some(layout) = remap_layout(&saved.layout, id_map) {
        term.layout = layout;
    }
    if let Some((_, new_id)) = id_map.iter().find(|(old, _)| *old == saved.focused_pane_id) {
        term.focused = *new_id;
    }
    for pane in &mut term.panes {
        if let Some((old, _)) = id_map.iter().find(|(_, new)| *new == pane.id)
            && let Some(meta) = saved.panes.iter().find(|item| item.id == *old)
        {
            pane.env_tag = meta.env_tag;
        }
    }
}

fn new_layout_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("layout-{nanos}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubby_protocol::LayoutNode;

    #[test]
    fn first_leaf_walks_nested_splits() {
        let node = LayoutNode::Split {
            dir: SplitDirWire::Horizontal,
            ratio: 0.4,
            first: Box::new(LayoutNode::Split {
                dir: SplitDirWire::Vertical,
                ratio: 0.5,
                first: Box::new(LayoutNode::Leaf { pane_id: 7 }),
                second: Box::new(LayoutNode::Leaf { pane_id: 8 }),
            }),
            second: Box::new(LayoutNode::Leaf { pane_id: 9 }),
        };
        assert_eq!(first_leaf(&node), Some(7));
    }

    #[test]
    fn remap_layout_rewrites_pane_ids() {
        let node = LayoutNode::Split {
            dir: SplitDirWire::Horizontal,
            ratio: 0.6,
            first: Box::new(LayoutNode::Leaf { pane_id: 1 }),
            second: Box::new(LayoutNode::Leaf { pane_id: 2 }),
        };
        let layout = remap_layout(&node, &[(1, 11), (2, 22)]).unwrap();
        match layout {
            Layout::Split {
                first,
                second,
                ratio,
                ..
            } => {
                assert_eq!(ratio, 0.6);
                assert!(matches!(*first, Layout::Leaf(11)));
                assert!(matches!(*second, Layout::Leaf(22)));
            }
            Layout::Leaf(_) => panic!("expected split"),
        }
    }

    #[test]
    fn saved_layouts_roundtrip() {
        let mut store = SavedLayouts::default();
        store.upsert(SavedLayout {
            id: "layout-1".into(),
            name: "Rubby".into(),
            project_cwd: Some(r"C:\Users\Helpdesk\Desktop\Rubby".into()),
            tabs: vec![SavedTab {
                badge: "PowerShell".into(),
                name: "build".into(),
                env_tag: Some(EnvTag::Local),
                focused_pane_id: 3,
                layout: LayoutNode::Leaf { pane_id: 3 },
                panes: vec![SavedPane {
                    id: 3,
                    command: "powershell.exe".into(),
                    args: vec!["-NoLogo".into()],
                    cwd: Some(r"C:\Users\Helpdesk\Desktop\Rubby".into()),
                    badge: "PowerShell".into(),
                    env_tag: Some(EnvTag::Staging),
                }],
            }],
        });
        let json = serde_json::to_string(&store).unwrap();
        let restored: SavedLayouts = serde_json::from_str(&json).unwrap();
        assert_eq!(
            restored.layouts[0].tabs[0].panes[0].cwd.as_deref(),
            Some(r"C:\Users\Helpdesk\Desktop\Rubby")
        );
        assert_eq!(restored.layouts[0].tabs[0].env_tag, Some(EnvTag::Local));
        assert_eq!(restored.layouts[0].tabs[0].name, "build");
        store.rename("layout-1", "Office").unwrap();
        assert_eq!(store.layouts[0].name, "Office");
        store.upsert(SavedLayout {
            id: "layout-2".into(),
            name: "Helpdesk".into(),
            project_cwd: None,
            tabs: store.layouts[0].tabs.clone(),
        });
        assert!(store.rename("layout-1", "Helpdesk").is_err());
    }

    #[test]
    fn open_layout_matches_existing_tabs() {
        let config = crate::config::AppConfig::default();
        let mut pane = Pane::local(
            11,
            80,
            24,
            "CMD".into(),
            "cmd.exe".into(),
            Vec::new(),
            &config,
        );
        pane.cwd = Some(r"C:\Users\Helpdesk".into());
        let mut workspace = Workspace::empty();
        workspace.add_tab(pane);
        let layout = SavedLayout {
            id: "layout-1".into(),
            name: "Helpdesk".into(),
            project_cwd: Some(r"C:\Users\Helpdesk".into()),
            tabs: vec![SavedTab {
                badge: "CMD".into(),
                name: "tab1".into(),
                env_tag: None,
                focused_pane_id: 3,
                layout: LayoutNode::Leaf { pane_id: 3 },
                panes: vec![SavedPane {
                    id: 3,
                    command: "cmd.exe".into(),
                    args: Vec::new(),
                    cwd: Some(r"c:\users\helpdesk".into()),
                    badge: "CMD".into(),
                    env_tag: None,
                }],
            }],
        };
        let ids = find_open_layout_tabs(&workspace, &[], &layout).unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(ids, vec![workspace.tabs[0].id]);
        assert!(workspace_matches_layout(&workspace, &[], &layout));

        let mut extra = Pane::local(
            12,
            80,
            24,
            "CMD".into(),
            "cmd.exe".into(),
            Vec::new(),
            &config,
        );
        extra.cwd = Some(r"C:\Users\Helpdesk".into());
        workspace.add_tab(extra);
        assert!(find_open_layout_tabs(&workspace, &[], &layout).is_none());
        assert!(!workspace_matches_layout(&workspace, &[], &layout));
    }
}
