//! Minimal session daemon: owns PTYs, bounded scrollback, and layout snapshots.

mod cwd;
mod layout_store;
mod proc;
mod pty;
mod session;
mod status;

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rubby_protocol::conn::FramedConn;
use rubby_protocol::ipc::{LocalListener, LocalStream};
use rubby_protocol::paths::{ensure_runtime_dir, generate_token, instance_mutex_name, write_token};
use rubby_protocol::{Envelope, Message, PROTOCOL_VERSION};

use crate::session::SessionHost;

struct Shared {
    host: SessionHost,
    token: String,
    attached: Option<Sender<Envelope>>,
}

pub fn start() {
    if let Err(err) = run() {
        eprintln!("rubbyd: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    if !claim_instance() {
        return Ok(());
    }
    ensure_runtime_dir()?;
    let token = generate_token();
    write_token(&token)?;
    let listener = LocalListener::bind().map_err(|err| format!("failed to bind IPC: {err}"))?;

    let mut host = SessionHost::new();
    host.restore_from_layout();
    let shared = Arc::new(Mutex::new(Shared {
        host,
        token,
        attached: None,
    }));

    let poll_shared = Arc::clone(&shared);
    thread::Builder::new()
        .name("rubbyd-poll".into())
        .spawn(move || poll_loop(poll_shared))
        .map_err(|err| format!("failed to start poll thread: {err}"))?;

    loop {
        match listener.accept() {
            Ok(stream) => {
                let shared = Arc::clone(&shared);
                thread::Builder::new()
                    .name("rubbyd-client".into())
                    .spawn(move || {
                        if let Err(err) = serve_client(stream, shared) {
                            eprintln!("rubbyd client: {err}");
                        }
                    })
                    .ok();
            }
            Err(err) => {
                eprintln!("rubbyd accept: {err}");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn claim_instance() -> bool {
    #[cfg(windows)]
    {
        claim_windows_instance()
    }
    #[cfg(not(windows))]
    {
        let _ = instance_mutex_name();
        true
    }
}

#[cfg(windows)]
fn claim_windows_instance() -> bool {
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    static HELD: OnceLock<isize> = OnceLock::new();
    let name = instance_mutex_name();
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, wide.as_ptr()) };
    if handle.is_null() {
        return true;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        return false;
    }
    let _ = HELD.set(handle as isize);
    let _ = handle as HANDLE;
    true
}

fn poll_loop(shared: Arc<Mutex<Shared>>) {
    loop {
        thread::sleep(Duration::from_millis(12));
        let (batches, changed, attached) = {
            let mut guard = match shared.lock() {
                Ok(guard) => guard,
                Err(_) => continue,
            };
            let (batches, changed) = guard.host.poll();
            (batches, changed, guard.attached.clone())
        };
        let Some(tx) = attached else {
            continue;
        };
        for (pane_id, seq, bytes) in batches {
            let _ = tx.send(Envelope::event(Message::OutputBatch {
                pane_id,
                seq,
                bytes,
            }));
        }
        for pane in changed {
            let _ = tx.send(Envelope::event(Message::PaneStatus { pane }));
        }
    }
}

fn serve_client(stream: LocalStream, shared: Arc<Mutex<Shared>>) -> Result<(), String> {
    let conn = Arc::new(FramedConn::new(stream).map_err(|err| err.to_string())?);
    let hello = conn.read_envelope().map_err(|err| err.to_string())?;
    match hello.body {
        Message::Hello {
            version,
            token,
            client_kind: _,
        } => {
            let expected = shared
                .lock()
                .map_err(|_| "daemon lock poisoned".to_string())?
                .token
                .clone();
            if version != PROTOCOL_VERSION || token != expected {
                let _ = conn.write_envelope(&Envelope::new(
                    hello.request_id,
                    Message::Error {
                        message: "hello rejected".into(),
                    },
                ));
                return Err("hello rejected".into());
            }
        }
        _ => return Err("first frame must be Hello".into()),
    }
    conn.write_envelope(&Envelope::new(
        hello.request_id,
        Message::HelloOk {
            version: PROTOCOL_VERSION,
        },
    ))
    .map_err(|err| err.to_string())?;

    let (event_tx, event_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();
    let writer = Arc::clone(&conn);
    thread::Builder::new()
        .name("rubbyd-writer".into())
        .spawn(move || write_outbound(writer, reply_rx, event_rx))
        .map_err(|err| format!("writer thread: {err}"))?;

    let mut attached_here = false;
    loop {
        let envelope = match conn.read_envelope() {
            Ok(envelope) => envelope,
            Err(_) => break,
        };
        let reply = handle_request(
            &shared,
            envelope.request_id,
            envelope.body,
            &event_tx,
            &mut attached_here,
        );
        if let Some(reply) = reply
            && reply_tx.send(reply).is_err()
        {
            break;
        }
    }

    if attached_here && let Ok(mut guard) = shared.lock() {
        guard.attached = None;
    }
    Ok(())
}

fn write_outbound(
    conn: Arc<FramedConn>,
    replies: Receiver<Envelope>,
    events: Receiver<Envelope>,
) {
    loop {
        let mut wrote_reply = false;
        loop {
            match replies.try_recv() {
                Ok(envelope) => {
                    if conn.write_envelope(&envelope).is_err() {
                        return;
                    }
                    wrote_reply = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    while let Ok(envelope) = events.try_recv() {
                        if conn.write_envelope(&envelope).is_err() {
                            return;
                        }
                    }
                    return;
                }
            }
        }
        match events.try_recv() {
            Ok(envelope) => {
                if conn.write_envelope(&envelope).is_err() {
                    return;
                }
            }
            Err(mpsc::TryRecvError::Empty) => {
                if !wrote_reply {
                    match replies.recv_timeout(Duration::from_millis(4)) {
                        Ok(envelope) => {
                            if conn.write_envelope(&envelope).is_err() {
                                return;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
        }
    }
}

fn handle_request(
    shared: &Arc<Mutex<Shared>>,
    request_id: u64,
    body: Message,
    event_tx: &Sender<Envelope>,
    attached_here: &mut bool,
) -> Option<Envelope> {
    let mut guard = match shared.lock() {
        Ok(guard) => guard,
        Err(_) => {
            return Some(Envelope::new(
                request_id,
                Message::Error {
                    message: "daemon lock poisoned".into(),
                },
            ));
        }
    };

    let response = match body {
        Message::Attach => {
            guard.attached = Some(event_tx.clone());
            *attached_here = true;
            Message::Attached {
                panes: guard.host.pane_infos(),
                layout: guard.host.layout(),
                revision: guard.host.revision(),
            }
        }
        Message::Detach => {
            if *attached_here {
                guard.attached = None;
                *attached_here = false;
            }
            Message::Detached
        }
        Message::CreatePane {
            pane_id,
            cols,
            rows,
            command,
            args,
            cwd,
            badge,
            scrollback_lines,
        } => match guard.host.create_pane(
            pane_id,
            cols,
            rows,
            command,
            args,
            cwd,
            badge,
            scrollback_lines,
        ) {
            Ok(pane) => Message::PaneCreated { pane },
            Err(message) => Message::Error { message },
        },
        Message::ClosePane { pane_id } => {
            guard.host.close_pane(pane_id);
            Message::PaneClosed { pane_id }
        }
        Message::SendInput { pane_id, bytes } => match guard.host.send_input(pane_id, &bytes) {
            Ok(()) => Message::InputAck { pane_id },
            Err(message) => Message::Error { message },
        },
        Message::Resize {
            pane_id,
            cols,
            rows,
            px_w,
            px_h,
        } => match guard.host.resize(pane_id, cols, rows, px_w, px_h) {
            Ok(()) => Message::ResizeAck { pane_id },
            Err(message) => Message::Error { message },
        },
        Message::GetSnapshot {
            pane_id,
            scrollback_lines,
        } => match guard.host.snapshot(pane_id, scrollback_lines) {
            Ok(snapshot) => Message::Snapshot(snapshot),
            Err(message) => Message::Error { message },
        },
        Message::SaveLayout { layout } => match guard.host.save_layout(layout) {
            Ok(revision) => Message::LayoutSaved { revision },
            Err(message) => Message::Error { message },
        },
        Message::Ping => Message::Pong,
        Message::Hello { .. } => Message::Error {
            message: "already authenticated".into(),
        },
        other => Message::Error {
            message: format!("unexpected client message: {other:?}"),
        },
    };

    Some(Envelope::new(request_id, response))
}
