//! In-memory pane registry: PTY, bounded scrollback, and status.

use std::collections::HashMap;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use rubby_protocol::{LayoutSnapshot, PaneActivity, PaneInfo, PaneSnapshot};

use crate::cwd::take_cwd;
use crate::layout_store::{load_layout, save_layout};
use crate::proc::{descendant_commands, process_table};
use crate::pty::{PtyEvent, PtySession, default_shell, default_shell_args};
use crate::status::classify;

const FOREGROUND_SCAN_EVERY: Duration = Duration::from_millis(400);

const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
const MIN_LOG_BYTES: usize = 64 * 1024;
const MAX_LOG_BYTES: usize = 2 * 1024 * 1024;

pub struct DaemonPane {
    pub id: u64,
    pub title: String,
    pub badge: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub seq: u64,
    pub exited: bool,
    pub error: Option<String>,
    pub status: PaneActivity,
    pub foreground: Option<String>,
    log: Vec<u8>,
    log_limit: usize,
    last_output: Option<Instant>,
    pty: Option<PtySession>,
    osc_carry: Vec<u8>,
}

impl DaemonPane {
    pub fn info(&self) -> PaneInfo {
        PaneInfo {
            pane_id: self.id,
            title: self.title.clone(),
            badge: self.badge.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            cwd: self.cwd.clone(),
            status: self.status,
            exited: self.exited,
            error: self.error.clone(),
            cols: self.cols,
            rows: self.rows,
            seq: self.seq,
            foreground: self.foreground.clone(),
        }
    }

    pub fn snapshot(&self, _scrollback_lines: usize) -> PaneSnapshot {
        PaneSnapshot {
            pane_id: self.id,
            seq: self.seq,
            cols: self.cols,
            rows: self.rows,
            output: self.log.clone(),
            status: self.status,
            exited: self.exited,
            title: self.title.clone(),
            error: self.error.clone(),
        }
    }

    fn append_output(&mut self, bytes: &[u8]) {
        self.log.extend_from_slice(bytes);
        if self.log.len() > self.log_limit {
            let overflow = self.log.len() - self.log_limit;
            let cut = self.log[overflow..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|idx| overflow + idx + 1)
                .unwrap_or(overflow);
            self.log.drain(..cut.min(self.log.len()));
        }
        self.seq = self.seq.saturating_add(1);
        self.last_output = Some(Instant::now());
        if let Some(cwd) = take_cwd(&mut self.osc_carry, bytes, tail(&self.log)) {
            self.cwd = Some(cwd);
        }
        self.refresh_status();
    }

    fn refresh_status(&mut self) {
        self.status = classify(
            self.exited,
            self.last_output,
            tail(&self.log),
            Instant::now(),
        );
    }
}

pub struct SessionHost {
    panes: HashMap<u64, DaemonPane>,
    layout: Option<LayoutSnapshot>,
    revision: u64,
    last_foreground_scan: Instant,
}

impl SessionHost {
    pub fn new() -> Self {
        Self {
            panes: HashMap::new(),
            layout: load_layout(),
            revision: 0,
            last_foreground_scan: Instant::now()
                .checked_sub(FOREGROUND_SCAN_EVERY)
                .unwrap_or_else(Instant::now),
        }
    }

    pub fn restore_from_layout(&mut self) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        for tab in layout.tabs {
            for pane in tab.panes {
                if self.panes.contains_key(&pane.id) {
                    continue;
                }
                let _ = self.create_pane(
                    pane.id,
                    80,
                    24,
                    pane.command,
                    pane.args,
                    pane.cwd,
                    pane.badge,
                    DEFAULT_SCROLLBACK_LINES,
                );
            }
        }
    }

    pub fn layout(&self) -> Option<LayoutSnapshot> {
        self.layout.clone()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pane_infos(&self) -> Vec<PaneInfo> {
        let mut panes: Vec<_> = self.panes.values().map(DaemonPane::info).collect();
        panes.sort_by_key(|pane| pane.pane_id);
        panes
    }

    pub fn create_pane(
        &mut self,
        pane_id: u64,
        cols: u16,
        rows: u16,
        command: String,
        args: Vec<String>,
        cwd: Option<String>,
        badge: String,
        scrollback_lines: usize,
    ) -> Result<PaneInfo, String> {
        if let Some(existing) = self.panes.get(&pane_id) {
            return Ok(existing.info());
        }
        let command = if command.trim().is_empty() {
            default_shell()
        } else {
            command
        };
        let args = if args.is_empty() {
            default_shell_args(&command)
        } else {
            args
        };
        let cols = cols.max(2);
        let rows = rows.max(1);
        let cwd = cwd
            .filter(|value| !value.is_empty())
            .or_else(home_dir_string);
        let mut pane = DaemonPane {
            id: pane_id,
            title: badge.clone(),
            badge,
            command: command.clone(),
            args: args.clone(),
            cwd: cwd.clone(),
            cols,
            rows,
            seq: 0,
            exited: false,
            error: None,
            status: PaneActivity::Running,
            foreground: None,
            log: Vec::new(),
            log_limit: log_limit(scrollback_lines),
            last_output: None,
            pty: None,
            osc_carry: Vec::new(),
        };
        match PtySession::spawn(cols, rows, &command, &args, cwd.as_deref()) {
            Ok(session) => pane.pty = Some(session),
            Err(err) => {
                pane.error = Some(err.clone());
                pane.exited = true;
                pane.append_output(
                    format!("\r\nRubby failed to start the shell: {err}\r\n").as_bytes(),
                );
            }
        }
        let info = pane.info();
        self.panes.insert(pane_id, pane);
        Ok(info)
    }

    pub fn close_pane(&mut self, pane_id: u64) -> bool {
        self.panes.remove(&pane_id).is_some()
    }

    pub fn send_input(&mut self, pane_id: u64, bytes: &[u8]) -> Result<(), String> {
        let pane = self
            .panes
            .get_mut(&pane_id)
            .ok_or_else(|| format!("unknown pane {pane_id}"))?;
        if let Some(pty) = pane.pty.as_mut() {
            pty.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn resize(
        &mut self,
        pane_id: u64,
        cols: u16,
        rows: u16,
        px_w: u16,
        px_h: u16,
    ) -> Result<(), String> {
        let pane = self
            .panes
            .get_mut(&pane_id)
            .ok_or_else(|| format!("unknown pane {pane_id}"))?;
        let cols = cols.max(2);
        let rows = rows.max(1);
        if pane.cols == cols && pane.rows == rows {
            return Ok(());
        }
        pane.cols = cols;
        pane.rows = rows;
        if let Some(pty) = pane.pty.as_ref() {
            pty.resize(cols, rows, px_w, px_h)?;
        }
        Ok(())
    }

    pub fn snapshot(&self, pane_id: u64, scrollback_lines: usize) -> Result<PaneSnapshot, String> {
        self.panes
            .get(&pane_id)
            .map(|pane| pane.snapshot(scrollback_lines))
            .ok_or_else(|| format!("unknown pane {pane_id}"))
    }

    pub fn save_layout(&mut self, layout: LayoutSnapshot) -> Result<u64, String> {
        save_layout(&layout)?;
        self.layout = Some(layout);
        self.revision = self.revision.saturating_add(1);
        Ok(self.revision)
    }

    /// Drain PTY output into bounded logs. Returns `(pane_id, seq, bytes)` batches
    /// and panes whose status or exit flag changed.
    pub fn poll(&mut self) -> (Vec<(u64, u64, Vec<u8>)>, Vec<PaneInfo>) {
        let mut batches = Vec::new();
        let mut changed = Vec::new();
        let scan_foreground = self.last_foreground_scan.elapsed() >= FOREGROUND_SCAN_EVERY;
        let process_snapshot = if scan_foreground {
            self.last_foreground_scan = Instant::now();
            Some(process_table())
        } else {
            None
        };
        let ids: Vec<u64> = self.panes.keys().copied().collect();
        for id in ids {
            let Some(pane) = self.panes.get_mut(&id) else {
                continue;
            };
            let before = (
                pane.status,
                pane.exited,
                pane.title.clone(),
                pane.cwd.clone(),
                pane.foreground.clone(),
            );
            let mut combined = Vec::new();
            loop {
                let event = match pane.pty.as_ref() {
                    Some(pty) => pty.try_recv(),
                    None => break,
                };
                match event {
                    Ok(PtyEvent::Output(bytes)) => {
                        pane.append_output(&bytes);
                        combined.extend_from_slice(&bytes);
                    }
                    Ok(PtyEvent::Closed) => {
                        pane.exited = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        pane.exited = true;
                        break;
                    }
                }
            }
            if !combined.is_empty() {
                batches.push((pane.id, pane.seq, combined));
            }
            if let Some(pty) = pane.pty.as_mut()
                && pty.child_exited()
            {
                pane.exited = true;
            }
            if let Some(table) = process_snapshot.as_ref() {
                pane.foreground = pane
                    .pty
                    .as_ref()
                    .and_then(PtySession::process_id)
                    .and_then(|pid| descendant_commands(pid, table));
            }
            pane.refresh_status();
            if before
                != (
                    pane.status,
                    pane.exited,
                    pane.title.clone(),
                    pane.cwd.clone(),
                    pane.foreground.clone(),
                )
            {
                changed.push(pane.info());
            }
        }
        (batches, changed)
    }
}

fn log_limit(scrollback_lines: usize) -> usize {
    scrollback_lines
        .saturating_mul(160)
        .clamp(MIN_LOG_BYTES, MAX_LOG_BYTES)
}

fn tail(log: &[u8]) -> &[u8] {
    let start = log.len().saturating_sub(512);
    &log[start..]
}

fn home_dir_string() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("USERPROFILE").ok()
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").ok()
    }
}
