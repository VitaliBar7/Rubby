//! Shared helpers for daemon integration tests.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rubby_protocol::framing::{read_frame, write_frame};
use rubby_protocol::ipc::LocalStream;
use rubby_protocol::{
    ClientKind, Envelope, LayoutSnapshot, Message, PROTOCOL_VERSION, PaneInfo, PaneSnapshot,
};

pub struct TestDaemon {
    pub child: Child,
    pub runtime: PathBuf,
    pub pipe: String,
    cleanup: bool,
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.cleanup {
            let _ = std::fs::remove_dir_all(&self.runtime);
        }
    }
}

pub struct TestClient {
    reader: LocalStream,
    writer: LocalStream,
    next_id: u64,
}

impl TestDaemon {
    pub fn start() -> Self {
        let runtime = unique_runtime();
        std::fs::create_dir_all(&runtime).unwrap();
        Self::start_at(runtime, unique_pipe(), true)
    }

    pub fn start_at(runtime: PathBuf, pipe: String, cleanup: bool) -> Self {
        std::fs::create_dir_all(&runtime).unwrap();
        let exe = env!("CARGO_BIN_EXE_rubbyd");
        let child = Command::new(exe)
            .env("RUBBY_RUNTIME_DIR", &runtime)
            .env("RUBBYD_PIPE", &pipe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn rubbyd");
        let daemon = Self {
            child,
            runtime,
            pipe,
            cleanup,
        };
        daemon.wait_until_ready();
        daemon
    }

    pub fn stop_keep_files(mut self) -> (PathBuf, String) {
        self.cleanup = false;
        let runtime = self.runtime.clone();
        let pipe = self.pipe.clone();
        drop(self);
        (runtime, pipe)
    }

    fn wait_until_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if LocalStream::connect_to(&self.pipe).is_ok()
                && self.runtime.join("rubbyd.token").exists()
            {
                return;
            }
            if Instant::now() > deadline {
                panic!("rubbyd did not become ready");
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn connect(&self) -> TestClient {
        TestClient::connect(&self.pipe, &self.runtime)
    }
}

impl TestClient {
    pub fn connect(pipe: &str, runtime: &PathBuf) -> Self {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match LocalStream::connect_to(pipe) {
                Ok(stream) => break stream,
                Err(err) => {
                    if Instant::now() > deadline {
                        panic!("connect rubbyd: {err}");
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
        };
        let reader = stream.try_clone().unwrap();
        let mut client = Self {
            reader,
            writer: stream,
            next_id: 1,
        };
        let token = std::fs::read_to_string(runtime.join("rubbyd.token"))
            .expect("token")
            .trim()
            .to_string();
        match client.request(Message::Hello {
            version: PROTOCOL_VERSION,
            token,
            client_kind: ClientKind::Test,
        }) {
            Message::HelloOk { version } => assert_eq!(version, PROTOCOL_VERSION),
            other => panic!("hello failed: {other:?}"),
        }
        client
    }

    pub fn request(&mut self, body: Message) -> Message {
        let id = self.next_id;
        self.next_id += 1;
        write_frame(&mut self.writer, &Envelope::new(id, body)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let envelope = read_frame(&mut self.reader).expect("read reply");
            if envelope.request_id == id {
                return envelope.body;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for reply {id}");
            }
        }
    }

    pub fn attach(&mut self) -> (Vec<PaneInfo>, Option<LayoutSnapshot>) {
        match self.request(Message::Attach) {
            Message::Attached { panes, layout, .. } => (panes, layout),
            other => panic!("attach failed: {other:?}"),
        }
    }

    pub fn snapshot(&mut self, pane_id: u64) -> PaneSnapshot {
        match self.request(Message::GetSnapshot {
            pane_id,
            scrollback_lines: 200,
        }) {
            Message::Snapshot(snapshot) => snapshot,
            other => panic!("snapshot failed: {other:?}"),
        }
    }
}

pub fn wait_for_output(client: &mut TestClient, pane_id: u64, needle: &str) -> PaneSnapshot {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut replied_dsr = false;
    loop {
        let snapshot = client.snapshot(pane_id);
        if !replied_dsr
            && snapshot
                .output
                .windows(4)
                .any(|window| window == b"\x1b[6n")
        {
            let _ = client.request(Message::SendInput {
                pane_id,
                bytes: b"\x1b[1;1R".to_vec(),
            });
            replied_dsr = true;
        }
        let text = String::from_utf8_lossy(&snapshot.output);
        if text.contains(needle) {
            return snapshot;
        }
        if Instant::now() > deadline {
            panic!("did not see {needle:?} in pane output: {text}");
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn unique_runtime() -> PathBuf {
    std::env::temp_dir().join(format!(
        "rubbyd-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn unique_pipe() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\rubbyd-test-{}-{stamp}", std::process::id())
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir()
            .join(format!("rubbyd-test-{}-{stamp}.sock", std::process::id()))
            .to_string_lossy()
            .into_owned()
    }
}

pub fn marker_command() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd.exe".into(),
            vec!["/c".into(), "echo RUBBY_RECONNECT_OK".into()],
        )
    }
    #[cfg(not(windows))]
    {
        (
            "/bin/sh".into(),
            vec!["-c".into(), "echo RUBBY_RECONNECT_OK; sleep 2".into()],
        )
    }
}

pub fn persist_command() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        ("cmd.exe".into(), vec!["/k".into()])
    }
    #[cfg(not(windows))]
    {
        ("/bin/sh".into(), vec!["-i".into()])
    }
}
