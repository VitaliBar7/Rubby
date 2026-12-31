//! Detect HTTP(S) URLs and `file:line` references in terminal text.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::editor_label;
use crate::terminal::{DetectedLink, LinkHit, LogicalLine};

pub fn link_at_grid(lines: &[LogicalLine], line: i32, col: usize) -> Option<LinkHit> {
    for logical in lines {
        if !logical
            .cells
            .iter()
            .any(|(cell_line, cell_col)| *cell_line == line && *cell_col == col)
        {
            continue;
        }
        for hit in detect_links(logical) {
            if hit
                .cells
                .iter()
                .any(|(hit_line, hit_col)| *hit_line == line && *hit_col == col)
            {
                return Some(hit);
            }
        }
        return None;
    }
    None
}

pub fn detect_links(line: &LogicalLine) -> Vec<LinkHit> {
    let chars: Vec<char> = line.text.chars().collect();
    if chars.len() != line.cells.len() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if let Some((end, link)) = match_url(&chars, index).or_else(|| match_file(&chars, index)) {
            hits.push(LinkHit {
                link,
                cells: line.cells[index..end].to_vec(),
            });
            index = end;
        } else {
            index += 1;
        }
    }
    hits
}

pub fn open_link(link: &DetectedLink, cwd: Option<&str>, editor: &str) -> Result<String, String> {
    match link {
        DetectedLink::Url(url) => {
            open_url(url)?;
            Ok(format!("Opened {url}"))
        }
        DetectedLink::File { path, line, column } => {
            let resolved = resolve_path(path, cwd);
            open_in_editor(&resolved, *line, *column, editor)?;
            let editor_name = editor_label(editor);
            Ok(match line {
                Some(line) => format!("Opened {}:{line} in {editor_name}", resolved.display()),
                None => format!("Opened {} in {editor_name}", resolved.display()),
            })
        }
    }
}

pub fn open_folder(path: &Path, editor: &str) -> Result<String, String> {
    spawn_editor(editor, &[path.display().to_string()])?;
    Ok(format!(
        "Opened {} in {}",
        path.display(),
        editor_label(editor)
    ))
}

fn match_url(chars: &[char], start: usize) -> Option<(usize, DetectedLink)> {
    let rest: String = chars[start..].iter().collect();
    let lower = rest.to_ascii_lowercase();
    let prefix = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else if lower.starts_with("www.") {
        4
    } else {
        return None;
    };
    if start > 0 && is_url_body(chars[start - 1]) {
        return None;
    }
    let mut end = start + prefix;
    while end < chars.len() && is_url_body(chars[end]) {
        end += 1;
    }
    while end > start + prefix && is_url_trailer(chars[end - 1]) {
        end -= 1;
    }
    if end <= start + prefix {
        return None;
    }
    let raw: String = chars[start..end].iter().collect();
    let url = if raw.to_ascii_lowercase().starts_with("www.") {
        format!("https://{raw}")
    } else {
        raw
    };
    Some((end, DetectedLink::Url(url)))
}

fn match_file(chars: &[char], start: usize) -> Option<(usize, DetectedLink)> {
    if start > 0 && is_path_char(chars[start - 1]) {
        return None;
    }
    let mut end = start;
    while end < chars.len() && is_path_or_locator(chars[end]) {
        end += 1;
    }
    while end > start && is_url_trailer(chars[end - 1]) {
        end -= 1;
    }
    if end - start < 3 {
        return None;
    }
    let token: String = chars[start..end].iter().collect();
    parse_file_ref(&token).map(|link| (end, link))
}

fn parse_file_ref(token: &str) -> Option<DetectedLink> {
    let trimmed = token.trim_matches(|ch| matches!(ch, '"' | '\'' | '`' | '(' | ')' | '[' | ']'));
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }

    let (path, line, column) = split_file_locator(trimmed);
    if !looks_like_path(path) {
        return None;
    }
    Some(DetectedLink::File {
        path: path.to_string(),
        line,
        column,
    })
}

fn split_file_locator(token: &str) -> (&str, Option<u32>, Option<u32>) {
    let mut parts = token.rsplitn(3, ':');
    let last = parts.next().unwrap_or(token);
    let mid = parts.next();
    let first = parts.next();

    if let (Some(mid), Some(first)) = (mid, first)
        && last.chars().all(|ch| ch.is_ascii_digit())
        && mid.chars().all(|ch| ch.is_ascii_digit())
        && !mid.is_empty()
        && !last.is_empty()
        && looks_like_path(first)
    {
        return (first, mid.parse().ok(), last.parse().ok());
    }

    if let Some(mid) = mid
        && last.chars().all(|ch| ch.is_ascii_digit())
        && !last.is_empty()
        && looks_like_path(mid)
        && !is_windows_drive_only(mid)
    {
        return (mid, last.parse().ok(), None);
    }

    (token, None, None)
}

fn looks_like_path(path: &str) -> bool {
    if path.is_empty() || path.chars().all(|ch| ch.is_ascii_digit() || ch == ':') {
        return false;
    }
    let has_sep = path.contains('/') || path.contains('\\');
    let has_ext = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| !ext.is_empty() && ext.len() <= 8);
    let dotted = path.starts_with("./")
        || path.starts_with("../")
        || path.starts_with(".\\")
        || path.starts_with("..\\")
        || path.starts_with("~/");
    has_sep || has_ext || dotted || is_windows_drive_path(path)
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_windows_drive_only(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_url_body(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(
            ch,
            '-' | '.'
                | '_'
                | '~'
                | ':'
                | '/'
                | '?'
                | '#'
                | '['
                | ']'
                | '@'
                | '!'
                | '$'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | ';'
                | '='
                | '%'
        )
}

fn is_url_trailer(ch: char) -> bool {
    matches!(ch, '.' | ',' | ';' | ':' | ')' | ']' | '}' | '"' | '\'')
}

fn is_path_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(ch, '.' | '_' | '-' | '/' | '\\' | '~' | '+' | '@')
        || (!ch.is_ascii() && !ch.is_whitespace())
}

fn is_path_or_locator(ch: char) -> bool {
    is_path_char(ch) || ch == ':'
}

fn resolve_path(path: &str, cwd: Option<&str>) -> PathBuf {
    let candidate = PathBuf::from(path);
    if candidate.is_absolute() {
        return candidate;
    }
    if let Some(cwd) = cwd {
        return PathBuf::from(cwd).join(candidate);
    }
    candidate
}

fn open_url(url: &str) -> Result<(), String> {
    spawn_open(url)
}

fn open_in_editor(
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
    editor: &str,
) -> Result<(), String> {
    let spec = match (line, column) {
        (Some(line), Some(column)) => format!("{}:{line}:{column}", path.display()),
        (Some(line), None) => format!("{}:{line}", path.display()),
        _ => path.display().to_string(),
    };
    if line.is_some() {
        spawn_editor(editor, &[goto_flag(editor).to_string(), spec])
    } else {
        spawn_editor(editor, &[spec])
    }
}

fn goto_flag(editor: &str) -> &'static str {
    let name = Path::new(editor)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(editor)
        .to_ascii_lowercase();
    if name.contains("cursor") {
        "-g"
    } else {
        "--goto"
    }
}

fn spawn_editor(editor: &str, args: &[String]) -> Result<(), String> {
    let editor = editor.trim();
    if editor.is_empty() {
        return Err("No editor command is configured.".into());
    }
    let mut candidates = vec![editor.to_string()];
    #[cfg(windows)]
    {
        let path = Path::new(editor);
        if path.extension().is_none() && !editor.contains(['/', '\\']) {
            candidates.push(format!("{editor}.cmd"));
            candidates.push(format!("{editor}.exe"));
        }
    }
    let mut last_err = None;
    for candidate in candidates {
        match Command::new(&candidate).args(args).spawn() {
            Ok(_) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(format!(
        "Could not open in {}: {}",
        editor_label(editor),
        last_err
            .map(|err| err.to_string())
            .unwrap_or_else(|| "editor command failed".into())
    ))
}

fn spawn_open(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "start", "", target])
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("could not open {target}: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("could not open {target}: {err}"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("could not open {target}: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::LogicalLine;

    fn logical(text: &str) -> LogicalLine {
        LogicalLine {
            text: text.into(),
            cells: text.chars().enumerate().map(|(col, _)| (0, col)).collect(),
        }
    }

    #[test]
    fn detects_https_and_www_urls() {
        let hits = detect_links(&logical(
            "see https://example.com/a?b=1 and www.rust-lang.org.",
        ));
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].link,
            DetectedLink::Url("https://example.com/a?b=1".into())
        );
        assert_eq!(
            hits[1].link,
            DetectedLink::Url("https://www.rust-lang.org".into())
        );
    }

    #[test]
    fn detects_windows_and_relative_file_lines() {
        let hits = detect_links(&logical(
            r"error C:\Users\Helpdesk\src\app.rs:42:3 and src/links.rs:10",
        ));
        assert_eq!(hits.len(), 2);
        assert_eq!(
            hits[0].link,
            DetectedLink::File {
                path: r"C:\Users\Helpdesk\src\app.rs".into(),
                line: Some(42),
                column: Some(3),
            }
        );
        assert_eq!(
            hits[1].link,
            DetectedLink::File {
                path: "src/links.rs".into(),
                line: Some(10),
                column: None,
            }
        );
    }

    #[test]
    fn ignores_clock_times() {
        let hits = detect_links(&logical("started at 12:30:01"));
        assert!(hits.is_empty());
    }

    #[test]
    fn cursor_uses_dash_g_and_vscode_uses_goto() {
        assert_eq!(goto_flag("cursor"), "-g");
        assert_eq!(goto_flag("cursor.cmd"), "-g");
        assert_eq!(goto_flag("code"), "--goto");
        assert_eq!(goto_flag(r"C:\Tools\code.exe"), "--goto");
    }
}
