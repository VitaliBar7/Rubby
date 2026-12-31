//! Load and save `layout.json`.

use std::fs;
use std::path::Path;

use rubby_protocol::layout_path;
use rubby_protocol::{LAYOUT_VERSION, LayoutSnapshot};

pub fn load_layout() -> Option<LayoutSnapshot> {
    load_layout_from(&layout_path())
}

pub fn load_layout_from(path: &Path) -> Option<LayoutSnapshot> {
    let text = fs::read_to_string(path).ok()?;
    let layout: LayoutSnapshot = serde_json::from_str(&text).ok()?;
    if layout.version == 0 {
        return None;
    }
    Some(layout)
}

pub fn save_layout(layout: &LayoutSnapshot) -> Result<(), String> {
    save_layout_to(&layout_path(), layout)
}

pub fn save_layout_to(path: &Path, layout: &LayoutSnapshot) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    let mut snapshot = layout.clone();
    snapshot.version = LAYOUT_VERSION;
    let json = serde_json::to_string_pretty(&snapshot)
        .map_err(|err| format!("could not encode layout: {err}"))?;
    fs::write(path, json).map_err(|err| format!("could not write {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubby_protocol::{LayoutNode, PaneActivity, PaneLayout, TabSnapshot};

    #[test]
    fn layout_save_restore_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "rubbyd-layout-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");
        let layout = LayoutSnapshot {
            version: LAYOUT_VERSION,
            next_id: 4,
            active_tab_id: 2,
            tile_all: false,
            tabs: vec![TabSnapshot {
                id: 2,
                badge: "CMD".into(),
                name: "tab1".into(),
                focused_pane_id: 3,
                layout: LayoutNode::Leaf { pane_id: 3 },
                panes: vec![PaneLayout {
                    id: 3,
                    command: "cmd.exe".into(),
                    args: vec!["/k".into()],
                    cwd: Some("C:\\Users\\Helpdesk".into()),
                    badge: "CMD".into(),
                    title: "CMD".into(),
                    last_status: PaneActivity::Idle,
                    env_tag: None,
                }],
                env_tag: None,
            }],
        };
        save_layout_to(&path, &layout).unwrap();
        let restored = load_layout_from(&path).unwrap();
        assert_eq!(restored, layout);
        let _ = fs::remove_dir_all(&dir);
    }
}
