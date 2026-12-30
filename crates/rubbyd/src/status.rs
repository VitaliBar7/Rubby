//! Pane activity heuristics derived from recent PTY output.

use std::time::{Duration, Instant};

use rubby_protocol::PaneActivity;

const RUNNING_WINDOW: Duration = Duration::from_millis(450);
const PROMPT_IDLE: Duration = Duration::from_millis(350);

pub fn classify(
    exited: bool,
    last_output: Option<Instant>,
    tail: &[u8],
    now: Instant,
) -> PaneActivity {
    if exited {
        return PaneActivity::Idle;
    }
    let idle_for = last_output
        .map(|stamp| now.saturating_duration_since(stamp))
        .unwrap_or(Duration::from_secs(60));
    if idle_for <= RUNNING_WINDOW {
        return PaneActivity::Running;
    }
    if idle_for >= PROMPT_IDLE && looks_like_prompt(tail) {
        return PaneActivity::NeedsInput;
    }
    PaneActivity::Idle
}

pub fn looks_like_prompt(tail: &[u8]) -> bool {
    let text = String::from_utf8_lossy(tail);
    let stripped = strip_controls(&text);
    let line = stripped
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim_end();
    if line.is_empty() {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    line.ends_with('>')
        || line.ends_with('$')
        || line.ends_with('#')
        || line.ends_with('%')
        || line.ends_with(':')
        || lower.contains("password")
        || lower.ends_with("? ")
        || lower.ends_with("[y/n]")
        || lower.ends_with("[y/n]?")
}

fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\u{7}' {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            }
            continue;
        }
        if ch == '\r' {
            continue;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_detects_powershell_and_cmd() {
        assert!(looks_like_prompt(b"PS C:\\Users\\Helpdesk> "));
        assert!(looks_like_prompt(b"C:\\Users\\Helpdesk>"));
        assert!(looks_like_prompt(b"user@host:~$ "));
        assert!(!looks_like_prompt(b"compiling rubbyd\n"));
    }
}
