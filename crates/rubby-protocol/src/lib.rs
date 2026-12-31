//! Versioned local protocol shared by the Rubby UI and `rubbyd`.

pub mod conn;
pub mod framing;
pub mod ipc;
pub mod layout;
pub mod messages;
pub mod paths;

pub use framing::{FrameError, MAX_FRAME_LEN, read_frame, write_frame};
pub use layout::{
    EnvTag, LAYOUT_VERSION, LayoutNode, LayoutSnapshot, PaneLayout, SplitDirWire, TabSnapshot,
};
pub use messages::{
    ClientKind, Envelope, Message, PROTOCOL_VERSION, PaneActivity, PaneInfo, PaneSnapshot,
};
pub use paths::{endpoint_name, instance_mutex_name, layout_path, runtime_dir, token_path};
