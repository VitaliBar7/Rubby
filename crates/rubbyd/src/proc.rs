//! Descendant process names for a PTY shell, used to recognize CLIs started inside it.

pub fn process_table() -> Vec<(u32, u32, String)> {
    load_process_table()
}

pub fn descendant_commands(root_pid: u32, table: &[(u32, u32, String)]) -> Option<String> {
    let names = descendant_names(root_pid, table);
    if names.is_empty() {
        None
    } else {
        Some(names.join(" "))
    }
}

fn descendant_names(root_pid: u32, table: &[(u32, u32, String)]) -> Vec<String> {
    let mut names = Vec::new();
    let mut stack = vec![root_pid];
    let mut seen = std::collections::HashSet::new();
    seen.insert(root_pid);
    while let Some(pid) = stack.pop() {
        for (child_pid, parent_pid, name) in table {
            if *parent_pid == pid && seen.insert(*child_pid) {
                if !name.is_empty() {
                    names.push(name.clone());
                }
                stack.push(*child_pid);
            }
        }
    }
    names
}

#[cfg(windows)]
fn load_process_table() -> Vec<(u32, u32, String)> {
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut rows = Vec::new();
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                rows.push((
                    entry.th32ProcessID,
                    entry.th32ParentProcessID,
                    wchar_to_string(&entry.szExeFile),
                ));
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    rows
}

#[cfg(windows)]
fn wchar_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|ch| *ch == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(not(windows))]
fn load_process_table() -> Vec<(u32, u32, String)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let Some(parent) = parent_from_stat(&stat) else {
            continue;
        };
        let name = std::fs::read_to_string(entry.path().join("comm"))
            .unwrap_or_default()
            .trim()
            .to_string();
        rows.push((pid, parent, name));
    }
    rows
}

#[cfg(not(windows))]
fn parent_from_stat(stat: &str) -> Option<u32> {
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(1)?.parse().ok()
}
