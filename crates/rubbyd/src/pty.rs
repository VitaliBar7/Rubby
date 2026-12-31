//! Local PTY session owned by the daemon.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

const READ_BUF: usize = 8192;

#[derive(Debug)]
pub enum PtyEvent {
    Output(Vec<u8>),
    Closed,
}

pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    events: Receiver<PtyEvent>,
}

impl PtySession {
    pub fn spawn(
        cols: u16,
        rows: u16,
        command: &str,
        args: &[String],
        cwd: Option<&str>,
    ) -> Result<Self, String> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| format!("failed to open PTY: {err}"))?;

        let mut cmd = build_command(command, args);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(cwd) = cwd.filter(|value| !value.is_empty()) {
            cmd.cwd(cwd);
        } else if let Some(home) = home_dir() {
            cmd.cwd(home);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| format!("failed to spawn shell: {err}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| format!("failed to clone PTY reader: {err}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| format!("failed to take PTY writer: {err}"))?;

        let (tx, events) = mpsc::channel();
        thread::Builder::new()
            .name("rubbyd-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; READ_BUF];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.send(PtyEvent::Closed);
                            break;
                        }
                        Ok(n) => {
                            if tx.send(PtyEvent::Output(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            let _ = tx.send(PtyEvent::Closed);
                            break;
                        }
                    }
                }
            })
            .map_err(|err| format!("failed to start PTY reader thread: {err}"))?;

        let killer = child.clone_killer();
        Ok(Self {
            master: pair.master,
            writer,
            child,
            killer,
            events,
        })
    }

    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.writer
            .write_all(bytes)
            .and_then(|_| self.writer.flush())
            .map_err(|err| format!("PTY write failed: {err}"))
    }

    pub fn resize(
        &self,
        cols: u16,
        rows: u16,
        pixel_width: u16,
        pixel_height: u16,
    ) -> Result<(), String> {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width,
                pixel_height,
            })
            .map_err(|err| format!("PTY resize failed: {err}"))
    }

    pub fn try_recv(&self) -> Result<PtyEvent, TryRecvError> {
        self.events.try_recv()
    }

    pub fn child_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        "powershell.exe".into()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    }
}

pub fn default_shell_args(program: &str) -> Vec<String> {
    let lower = program.to_ascii_lowercase();
    if lower.ends_with("powershell.exe")
        || lower.ends_with("pwsh.exe")
        || lower == "powershell"
        || lower == "pwsh"
    {
        vec!["-NoLogo".into()]
    } else {
        Vec::new()
    }
}

fn build_command(command: &str, args: &[String]) -> CommandBuilder {
    let program = if command.trim().is_empty() {
        default_shell()
    } else {
        command.trim().to_string()
    };
    let mut cmd = CommandBuilder::new(&program);
    let resolved_args = if args.is_empty() {
        default_shell_args(&program)
    } else {
        args.to_vec()
    };
    for arg in resolved_args {
        cmd.arg(arg);
    }
    cmd
}

fn home_dir() -> Option<std::ffi::OsString> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
    }
}
