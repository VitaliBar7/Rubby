//! UI-side client for `rubbyd`: connect, reconnect, attach, and pane I/O.

use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rubby_protocol::conn::FramedConn;
use rubby_protocol::ipc::LocalStream;
use rubby_protocol::paths::read_token;
use rubby_protocol::{
    ClientKind, Envelope, LayoutSnapshot, Message, PROTOCOL_VERSION, PaneInfo, PaneSnapshot,
};

pub struct AttachedSession {
    pub client: DaemonClient,
    pub panes: Vec<PaneInfo>,
    pub layout: Option<LayoutSnapshot>,
    pub snapshots: Vec<PaneSnapshot>,
}

pub struct DaemonClient {
    conn: Arc<FramedConn>,
    pending: Arc<Mutex<std::collections::HashMap<u64, Sender<Message>>>>,
    events: Receiver<Message>,
    next_id: u64,
    alive: Arc<Mutex<bool>>,
}

impl DaemonClient {
    pub fn connect_or_spawn(on_event: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let on_event = Arc::new(on_event);
        if let Ok(client) = Self::connect_with({
            let on_event = Arc::clone(&on_event);
            move || on_event()
        }) {
            return Ok(client);
        }
        if !LocalStream::endpoint_ready() {
            spawn_daemon()?;
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut delay = 50;
        loop {
            match Self::connect_with({
                let on_event = Arc::clone(&on_event);
                move || on_event()
            }) {
                Ok(client) => return Ok(client),
                Err(err) => {
                    if Instant::now() > deadline {
                        return Err(err);
                    }
                    thread::sleep(Duration::from_millis(delay));
                    delay = (delay * 2).min(500);
                }
            }
        }
    }

    fn connect_with(on_event: impl Fn() + Send + 'static) -> Result<Self, String> {
        let stream = LocalStream::connect().map_err(|err| format!("connect rubbyd: {err}"))?;
        let conn =
            Arc::new(FramedConn::new(stream).map_err(|err| format!("ipc stream: {err}"))?);
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (event_tx, events) = mpsc::channel();
        let alive = Arc::new(Mutex::new(true));

        let pending_reader = Arc::clone(&pending);
        let alive_reader = Arc::clone(&alive);
        let conn_reader = Arc::clone(&conn);
        thread::Builder::new()
            .name("rubby-daemon-reader".into())
            .spawn(move || {
                read_loop(
                    conn_reader,
                    pending_reader,
                    event_tx,
                    alive_reader,
                    on_event,
                )
            })
            .map_err(|err| format!("reader thread: {err}"))?;

        let mut client = Self {
            conn,
            pending,
            events,
            next_id: 1,
            alive,
        };
        let token = read_token()?;
        match client.request(Message::Hello {
            version: PROTOCOL_VERSION,
            token,
            client_kind: ClientKind::Ui,
        })? {
            Message::HelloOk { version } if version == PROTOCOL_VERSION => {}
            Message::Error { message } => return Err(message),
            other => return Err(format!("unexpected hello reply: {other:?}")),
        }
        Ok(client)
    }

    pub fn is_connected(&self) -> bool {
        self.alive.lock().map(|alive| *alive).unwrap_or(false)
    }

    pub fn attach(&mut self) -> Result<(Vec<PaneInfo>, Option<LayoutSnapshot>), String> {
        match self.request(Message::Attach)? {
            Message::Attached { panes, layout, .. } => Ok((panes, layout)),
            Message::Error { message } => Err(message),
            other => Err(format!("unexpected attach reply: {other:?}")),
        }
    }

    pub fn detach(&mut self) {
        let _ = self.request(Message::Detach);
    }

    pub fn create_pane(
        &mut self,
        pane_id: u64,
        cols: u16,
        rows: u16,
        command: String,
        args: Vec<String>,
        badge: String,
        scrollback_lines: usize,
        cwd: Option<String>,
    ) -> Result<PaneInfo, String> {
        match self.request(Message::CreatePane {
            pane_id,
            cols,
            rows,
            command,
            args,
            cwd,
            badge,
            scrollback_lines,
        })? {
            Message::PaneCreated { pane } => Ok(pane),
            Message::Error { message } => Err(message),
            other => Err(format!("unexpected create reply: {other:?}")),
        }
    }

    pub fn close_pane(&mut self, pane_id: u64) {
        let _ = self.send(Message::ClosePane { pane_id }, true);
    }

    pub fn send_input(&mut self, pane_id: u64, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let _ = self.send(Message::SendInput { pane_id, bytes }, false);
    }

    pub fn resize(&mut self, pane_id: u64, cols: u16, rows: u16, px_w: u16, px_h: u16) {
        let _ = self.send(
            Message::Resize {
                pane_id,
                cols,
                rows,
                px_w,
                px_h,
            },
            false,
        );
    }

    pub fn attach_and_snapshot(
        mut self,
        scrollback_lines: usize,
    ) -> Result<AttachedSession, String> {
        let (panes, layout) = self.attach()?;
        let mut snapshots = Vec::new();
        for pane in &panes {
            if let Ok(snapshot) = self.snapshot(pane.pane_id, scrollback_lines) {
                snapshots.push(snapshot);
            }
        }
        Ok(AttachedSession {
            client: self,
            panes,
            layout,
            snapshots,
        })
    }

    pub fn snapshot(
        &mut self,
        pane_id: u64,
        scrollback_lines: usize,
    ) -> Result<PaneSnapshot, String> {
        match self.request(Message::GetSnapshot {
            pane_id,
            scrollback_lines,
        })? {
            Message::Snapshot(snapshot) => Ok(snapshot),
            Message::Error { message } => Err(message),
            other => Err(format!("unexpected snapshot reply: {other:?}")),
        }
    }

    pub fn save_layout(&mut self, layout: LayoutSnapshot) {
        let _ = self.send(Message::SaveLayout { layout }, false);
    }

    pub fn try_event(&self) -> Option<Message> {
        self.events.try_recv().ok()
    }

    fn request(&mut self, body: Message) -> Result<Message, String> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| "pending lock poisoned".to_string())?
            .insert(id, tx);
        self.write(Envelope::new(id, body))?;
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(message) => Ok(message),
            Err(RecvTimeoutError::Timeout) => Err("rubbyd request timed out".into()),
            Err(RecvTimeoutError::Disconnected) => Err("rubbyd disconnected".into()),
        }
    }

    fn send(&mut self, body: Message, wait: bool) -> Result<(), String> {
        if wait {
            self.request(body).map(|_| ())
        } else {
            let id = self.next_id;
            self.next_id += 1;
            self.write(Envelope::new(id, body))
        }
    }

    fn write(&self, envelope: Envelope) -> Result<(), String> {
        self.conn
            .write_envelope(&envelope)
            .map_err(|err| err.to_string())
    }
}

fn read_loop(
    conn: Arc<FramedConn>,
    pending: Arc<Mutex<std::collections::HashMap<u64, Sender<Message>>>>,
    events: Sender<Message>,
    alive: Arc<Mutex<bool>>,
    on_event: impl Fn(),
) {
    loop {
        match conn.read_envelope() {
            Ok(envelope) => {
                if envelope.request_id != 0 {
                    if let Ok(mut pending) = pending.lock()
                        && let Some(tx) = pending.remove(&envelope.request_id)
                    {
                        let _ = tx.send(envelope.body);
                        continue;
                    }
                }
                if events.send(envelope.body).is_err() {
                    break;
                }
                on_event();
            }
            Err(_) => break,
        }
    }
    on_event();
    if let Ok(mut alive) = alive.lock() {
        *alive = false;
    }
}

fn spawn_daemon() -> Result<(), String> {
    let exe = rubbyd_path()?;
    let mut command = Command::new(&exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x00000008;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to start {}: {err}", exe.display()))
}

fn rubbyd_path() -> Result<std::path::PathBuf, String> {
    let mut path = std::env::current_exe().map_err(|err| format!("current exe: {err}"))?;
    path.set_file_name(if cfg!(windows) {
        "rubbyd.exe"
    } else {
        "rubbyd"
    });
    if path.exists() {
        return Ok(path);
    }
    Err(format!("rubbyd not found next to {}", path.display()))
}
