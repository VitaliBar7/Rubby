//! `layout.json` types persisted by `rubbyd`.

use serde::{Deserialize, Serialize};

use crate::messages::PaneActivity;

pub const LAYOUT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirWire {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayoutNode {
    Leaf {
        pane_id: u64,
    },
    Split {
        dir: SplitDirWire,
        ratio: f32,
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaneLayout {
    pub id: u64,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub badge: String,
    pub title: String,
    pub last_status: PaneActivity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabSnapshot {
    pub id: u64,
    pub badge: String,
    pub focused_pane_id: u64,
    pub layout: LayoutNode,
    pub panes: Vec<PaneLayout>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutSnapshot {
    pub version: u32,
    pub next_id: u64,
    pub active_tab_id: u64,
    #[serde(default)]
    pub tile_all: bool,
    pub tabs: Vec<TabSnapshot>,
}

impl Default for LayoutSnapshot {
    fn default() -> Self {
        Self {
            version: LAYOUT_VERSION,
            next_id: 1,
            active_tab_id: 0,
            tile_all: false,
            tabs: Vec::new(),
        }
    }
}

impl LayoutSnapshot {
    pub fn pane_ids(&self) -> Vec<u64> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.panes.iter().map(|pane| pane.id))
            .collect()
    }
}
