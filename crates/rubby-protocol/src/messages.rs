//! Versioned request, response, and event messages.

use serde::{Deserialize, Serialize};

use crate::layout::LayoutSnapshot;

/// Wire protocol version. Increment when the envelope or message set changes.
pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Ui,
    Ctl,
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaneActivity {
    #[default]
    Running,
    Idle,
    NeedsInput,
}

impl PaneActivity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Idle => "Idle",
            Self::NeedsInput => "NeedsInput",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneInfo {
    pub pane_id: u64,
    pub title: String,
    pub badge: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub status: PaneActivity,
    pub exited: bool,
    pub error: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub seq: u64,
    #[serde(default)]
    pub foreground: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSnapshot {
    pub pane_id: u64,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub output: Vec<u8>,
    pub status: PaneActivity,
    pub exited: bool,
    pub title: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u16,
    pub request_id: u64,
    pub body: Message,
}

impl Envelope {
    pub fn new(request_id: u64, body: Message) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            request_id,
            body,
        }
    }

    pub fn event(body: Message) -> Self {
        Self::new(0, body)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        version: u16,
        token: String,
        client_kind: ClientKind,
    },
    HelloOk {
        version: u16,
    },
    Attach,
    Attached {
        panes: Vec<PaneInfo>,
        layout: Option<LayoutSnapshot>,
        revision: u64,
    },
    Detach,
    Detached,
    CreatePane {
        pane_id: u64,
        cols: u16,
        rows: u16,
        command: String,
        args: Vec<String>,
        cwd: Option<String>,
        badge: String,
        scrollback_lines: usize,
    },
    PaneCreated {
        pane: PaneInfo,
    },
    ClosePane {
        pane_id: u64,
    },
    PaneClosed {
        pane_id: u64,
    },
    SendInput {
        pane_id: u64,
        bytes: Vec<u8>,
    },
    InputAck {
        pane_id: u64,
    },
    Resize {
        pane_id: u64,
        cols: u16,
        rows: u16,
        px_w: u16,
        px_h: u16,
    },
    ResizeAck {
        pane_id: u64,
    },
    GetSnapshot {
        pane_id: u64,
        scrollback_lines: usize,
    },
    Snapshot(PaneSnapshot),
    SaveLayout {
        layout: LayoutSnapshot,
    },
    LayoutSaved {
        revision: u64,
    },
    OutputBatch {
        pane_id: u64,
        seq: u64,
        bytes: Vec<u8>,
    },
    PaneStatus {
        pane: PaneInfo,
    },
    Error {
        message: String,
    },
    Ping,
    Pong,
}
