mod support;

use rubby_protocol::{
    LAYOUT_VERSION, LayoutNode, LayoutSnapshot, Message, PaneActivity, PaneLayout, TabSnapshot,
};
use support::{TestDaemon, persist_command};

#[test]
fn layout_save_and_restore_across_daemon_restart() {
    let daemon = TestDaemon::start();
    let runtime = daemon.runtime.clone();
    let mut client = daemon.connect();
    let _ = client.attach();

    let (command, args) = persist_command();
    match client.request(Message::CreatePane {
        pane_id: 3,
        cols: 80,
        rows: 24,
        command: command.clone(),
        args: args.clone(),
        cwd: None,
        badge: "CMD".into(),
        scrollback_lines: 200,
    }) {
        Message::PaneCreated { pane } => assert_eq!(pane.pane_id, 3),
        other => panic!("create failed: {other:?}"),
    }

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
                command: command.clone(),
                args: args.clone(),
                cwd: None,
                badge: "CMD".into(),
                title: "CMD".into(),
                last_status: PaneActivity::Running,
                env_tag: None,
            }],
            env_tag: None,
        }],
    };
    match client.request(Message::SaveLayout {
        layout: layout.clone(),
    }) {
        Message::LayoutSaved { revision } => assert!(revision >= 1),
        other => panic!("save layout failed: {other:?}"),
    }
    drop(client);

    let saved = std::fs::read_to_string(runtime.join("layout.json")).unwrap();
    let on_disk: LayoutSnapshot = serde_json::from_str(&saved).unwrap();
    assert_eq!(on_disk.tabs[0].panes[0].id, 3);
    assert_eq!(on_disk.active_tab_id, 2);

    let (runtime, pipe) = daemon.stop_keep_files();
    let restarted = TestDaemon::start_at(runtime, pipe, true);
    let mut client = restarted.connect();
    let (panes, restored) = client.attach();
    let restored = restored.expect("layout restored");
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.tabs[0].focused_pane_id, 3);
    assert_eq!(restored.tabs[0].panes[0].command, command);
    assert!(panes.iter().any(|pane| pane.pane_id == 3));

    let snapshot = client.snapshot(3);
    if snapshot
        .output
        .windows(4)
        .any(|window| window == b"\x1b[6n")
    {
        let _ = client.request(Message::SendInput {
            pane_id: 3,
            bytes: b"\x1b[1;1R".to_vec(),
        });
    }
    match client.request(Message::SendInput {
        pane_id: 3,
        bytes: b"echo RUBBY_RESTORE_OK\r".to_vec(),
    }) {
        Message::InputAck { pane_id } => assert_eq!(pane_id, 3),
        other => panic!("input failed: {other:?}"),
    }
    let snapshot = support::wait_for_output(&mut client, 3, "RUBBY_RESTORE_OK");
    let text = String::from_utf8_lossy(&snapshot.output);
    assert!(
        text.contains("RUBBY_RESTORE_OK"),
        "restored pane did not accept input: {text}"
    );
}
