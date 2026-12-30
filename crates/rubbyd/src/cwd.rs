//! Working-directory hints from OSC sequences and shell prompts.

const CARRY_LIMIT: usize = 512;

pub fn take_cwd(carry: &mut Vec<u8>, chunk: &[u8], tail: &[u8]) -> Option<String> {
    carry.extend_from_slice(chunk);
    if carry.len() > CARRY_LIMIT * 4 {
        let drain = carry.len() - CARRY_LIMIT * 4;
        carry.drain(..drain);
    }
    let found = osc_cwd(carry).or_else(|| prompt_cwd(tail));
    if carry.len() > CARRY_LIMIT {
        let drain = carry.len() - CARRY_LIMIT;
        carry.drain(..drain);
    }
    found
}

pub fn prompt_cwd(tail: &[u8]) -> Option<String> {
    let text = strip_controls(&String::from_utf8_lossy(tail));
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())?
        .trim();
    parse_prompt_line(line)
}

fn osc_cwd(bytes: &[u8]) -> Option<String> {
    let mut found = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b']' {
            let start = i + 2;
            if let Some((payload, end)) = osc_payload(bytes, start) {
                if let Some(cwd) = parse_osc_payload(payload) {
                    found = Some(cwd);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    found
}

fn osc_payload(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == 0x07 {
            return Some((&bytes[start..i], i + 1));
        }
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
            return Some((&bytes[start..i], i + 2));
        }
        i += 1;
    }
    None
}

fn parse_osc_payload(payload: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(payload);
    if let Some(rest) = text.strip_prefix("7;") {
        return file_url_to_path(rest);
    }
    if let Some(rest) = text.strip_prefix("9;9;") {
        return normalize_path(rest);
    }
    None
}

fn file_url_to_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let path = if rest.starts_with('/') {
        rest.to_string()
    } else if let Some(idx) = rest.find('/') {
        rest[idx..].to_string()
    } else {
        rest.to_string()
    };
    let decoded = percent_decode(&path);
    if let Some(stripped) = decoded.strip_prefix('/')
        && stripped.len() >= 2
        && stripped.as_bytes()[1] == b':'
    {
        return normalize_path(stripped);
    }
    normalize_path(&decoded)
}

fn parse_prompt_line(line: &str) -> Option<String> {
    let line = last_prompt_segment(line);
    let line = line.trim_end_matches(['>', '$', '#', '%']).trim_end();
    if let Some(rest) = line.strip_prefix("PS ") {
        return normalize_path(prompt_path(rest));
    }
    if looks_like_windows_path(line) {
        return normalize_path(prompt_path(line));
    }
    if let Some((_, path)) = line.rsplit_once(':') {
        let path = path.trim();
        if path.starts_with('/') || path.starts_with('~') {
            return normalize_path(path);
        }
    }
    None
}

fn last_prompt_segment(line: &str) -> &str {
    if let Some(index) = line.rfind("PS ") {
        return line[index..].trim();
    }
    line.trim()
}

fn prompt_path(value: &str) -> &str {
    value.split('>').next().unwrap_or(value).trim()
}

fn looks_like_windows_path(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn normalize_path(path: &str) -> Option<String> {
    let mut value = path.trim().trim_matches('"').to_string();
    if value.is_empty() {
        return None;
    }
    if let Some(stripped) = value.strip_prefix("Microsoft.PowerShell.Core\\FileSystem::") {
        value = stripped.to_string();
    }
    #[cfg(windows)]
    {
        value = value.replace('/', "\\");
        while value.ends_with('\\') && value.len() > 3 {
            value.pop();
        }
    }
    #[cfg(not(windows))]
    {
        while value.ends_with('/') && value.len() > 1 {
            value.pop();
        }
    }
    if value.is_empty() { None } else { Some(value) }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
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
            out.push('\n');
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
    fn parses_powershell_and_cmd_prompts() {
        let powershell = prompt_cwd(b"PS C:\\Users\\Helpdesk\\Desktop\\Rubby> ");
        assert!(
            powershell
                .as_deref()
                .is_some_and(|cwd| cwd.ends_with("Rubby") && cwd.contains("Desktop"))
        );
        assert_eq!(
            prompt_cwd(b"C:\\Users\\Helpdesk>").as_deref(),
            Some("C:\\Users\\Helpdesk")
        );
        assert_eq!(
            prompt_cwd(b"C:\\Users\\Helpdesk>\rPS C:\\Users\\Helpdesk> ").as_deref(),
            Some("C:\\Users\\Helpdesk")
        );
        assert_eq!(
            prompt_cwd(b"C:\\Users\\Helpdesk> PS C:\\Users\\Helpdesk").as_deref(),
            Some("C:\\Users\\Helpdesk")
        );
    }

    #[test]
    fn parses_osc7_file_url() {
        let mut carry = Vec::new();
        let cwd = take_cwd(
            &mut carry,
            b"\x1b]7;file://localhost/C:/Users/Helpdesk/Desktop/Rubby\x07",
            b"",
        );
        assert!(
            cwd.as_deref()
                .is_some_and(|path| path.ends_with("Rubby") && path.contains("Desktop"))
        );
    }
}
