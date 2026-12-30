mod support;

use rubby_protocol::Message;
use support::{TestDaemon, marker_command, wait_for_output};

#[test]
fn reconnect_rehydrates_scrollback_after_detach() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect();
    let _ = client.attach();
    let (command, args) = marker_command();
    match client.request(Message::CreatePane {
        pane_id: 11,
        cols: 80,
        rows: 24,
        command,
        args,
        cwd: None,
        badge: "CMD".into(),
        scrollback_lines: 200,
    }) {
        Message::PaneCreated { pane } => assert_eq!(pane.pane_id, 11),
        other => panic!("create failed: {other:?}"),
    }
    wait_for_output(&mut client, 11, "RUBBY_RECONNECT_OK");
    match client.request(Message::Detach) {
        Message::Detached => {}
        other => panic!("detach failed: {other:?}"),
    }
    drop(client);

    let mut client = daemon.connect();
    let (panes, _) = client.attach();
    assert!(panes.iter().any(|pane| pane.pane_id == 11));
    let snapshot = client.snapshot(11);
    let text = String::from_utf8_lossy(&snapshot.output);
    assert!(
        text.contains("RUBBY_RECONNECT_OK"),
        "reattach snapshot missing marker: {text}"
    );
}
