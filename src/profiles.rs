//! Built-in launch profiles detected on the current machine.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    LocalShell,
    Wsl,
    Serial,
    SshPlaceholder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconType {
    PowerShell,
    Cmd,
    GitBash,
    Wsl,
    VisualStudio,
    Serial,
    #[cfg(not(windows))]
    UnixShell,
    Ssh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub category: String,
    pub icon_type: IconType,
    pub kind: ProfileKind,
}

impl Profile {
    fn local(
        id: &str,
        name: &str,
        command: impl Into<String>,
        args: Vec<String>,
        icon_type: IconType,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            args,
            category: "Built-in".into(),
            icon_type,
            kind: ProfileKind::LocalShell,
        }
    }

    pub fn command_label(&self) -> String {
        if self.args.is_empty() {
            self.command.clone()
        } else {
            format!("{} {}", self.command, self.args.join(" "))
        }
    }

    pub fn matches_query(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let q = query.to_ascii_lowercase();
        self.name.to_ascii_lowercase().contains(&q)
            || self.command.to_ascii_lowercase().contains(&q)
            || self.category.to_ascii_lowercase().contains(&q)
            || self
                .args
                .iter()
                .any(|arg| arg.to_ascii_lowercase().contains(&q))
    }
}

pub fn detect_profiles() -> Vec<Profile> {
    let mut profiles = Vec::new();

    #[cfg(windows)]
    detect_windows(&mut profiles);

    #[cfg(not(windows))]
    detect_unix(&mut profiles);

    profiles.push(Profile {
        id: "ssh-new".into(),
        name: "New SSH Connection...".into(),
        command: String::new(),
        args: Vec::new(),
        category: "Built-in".into(),
        icon_type: IconType::Ssh,
        kind: ProfileKind::SshPlaceholder,
    });

    profiles
}

#[cfg(windows)]
fn detect_windows(profiles: &mut Vec<Profile>) {
    if let Some(path) = find_windows_exe("pwsh.exe") {
        profiles.push(Profile::local(
            "pwsh",
            "PowerShell",
            path,
            vec!["-NoLogo".into()],
            IconType::PowerShell,
        ));
    }
    if let Some(path) = find_windows_exe("powershell.exe") {
        profiles.push(Profile::local(
            "powershell",
            "Windows PowerShell",
            path,
            vec!["-NoLogo".into()],
            IconType::PowerShell,
        ));
    }
    if let Some(path) = find_windows_exe("cmd.exe") {
        profiles.push(Profile::local(
            "cmd",
            "Command Prompt",
            path,
            Vec::new(),
            IconType::Cmd,
        ));
    }
    if let Some(path) = find_git_bash() {
        profiles.push(Profile::local(
            "git-bash",
            "Git Bash",
            path,
            vec!["--login".into(), "-i".into()],
            IconType::GitBash,
        ));
    }
    if let Some(path) = find_windows_exe("wsl.exe") {
        profiles.push(Profile {
            id: "wsl".into(),
            name: "WSL".into(),
            command: path,
            args: Vec::new(),
            category: "Built-in".into(),
            icon_type: IconType::Wsl,
            kind: ProfileKind::Wsl,
        });
    }
    if let Some(vsdev) = find_vs_dev_cmd()
        && let Some(cmd) = find_windows_exe("cmd.exe")
    {
        profiles.push(Profile::local(
            "vs-dev",
            "Developer Command Prompt",
            cmd,
            vec!["/k".into(), vsdev],
            IconType::VisualStudio,
        ));
    }

    for port in serial_ports() {
        profiles.push(Profile {
            id: format!("serial-{port}"),
            name: format!("Serial {port}"),
            command: port,
            args: Vec::new(),
            category: "Built-in".into(),
            icon_type: IconType::Serial,
            kind: ProfileKind::Serial,
        });
    }
}

#[cfg(not(windows))]
fn detect_unix(profiles: &mut Vec<Profile>) {
    for (id, name, candidates) in [
        ("bash", "bash", &["/bin/bash", "/usr/bin/bash"][..]),
        ("zsh", "zsh", &["/bin/zsh", "/usr/bin/zsh"][..]),
        ("sh", "sh", &["/bin/sh", "/usr/bin/sh"][..]),
        (
            "fish",
            "fish",
            &[
                "/usr/bin/fish",
                "/usr/local/bin/fish",
                "/opt/homebrew/bin/fish",
            ][..],
        ),
    ] {
        if let Some(path) = find_unix_shell(candidates) {
            profiles.push(Profile::local(
                id,
                name,
                path,
                Vec::new(),
                IconType::UnixShell,
            ));
        }
    }
}

#[cfg(windows)]
fn find_windows_exe(name: &str) -> Option<String> {
    if let Some(path) = find_in_path(name) {
        return Some(path);
    }
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let candidate = PathBuf::from(system_root).join("System32").join(name);
    candidate
        .is_file()
        .then(|| candidate.to_string_lossy().into_owned())
}

fn find_in_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate.to_string_lossy().into_owned());
        }
        #[cfg(windows)]
        {
            if !name.to_ascii_lowercase().ends_with(".exe") {
                let exe = dir.join(format!("{name}.exe"));
                if exe.is_file() {
                    return Some(exe.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn find_git_bash() -> Option<String> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\bin\bash.exe"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\Git\bin\bash.exe"));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn find_vs_dev_cmd() -> Option<String> {
    let roots = [
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
    ];
    for root in roots.into_iter().flatten() {
        let vs_root = root.join("Microsoft Visual Studio");
        if let Some(found) = find_vs_dev_cmd_under(&vs_root) {
            return Some(found);
        }
    }
    None
}

#[cfg(windows)]
fn find_vs_dev_cmd_under(vs_root: &Path) -> Option<String> {
    let years = std::fs::read_dir(vs_root).ok()?;
    for year in years.flatten() {
        let editions = match std::fs::read_dir(year.path()) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for edition in editions.flatten() {
            let candidate = edition.path().join(r"Common7\Tools\VsDevCmd.bat");
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[cfg(windows)]
fn serial_ports() -> Vec<String> {
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
    };

    let subkey: Vec<u16> = "HARDWARE\\DEVICEMAP\\SERIALCOMM\0".encode_utf16().collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    let opened =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if opened != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut ports = Vec::new();
    let mut index = 0;
    loop {
        let mut name = [0u16; 256];
        let mut name_len = name.len() as u32;
        let mut data = [0u8; 512];
        let mut data_len = data.len() as u32;
        let mut value_type = 0u32;
        let status = unsafe {
            RegEnumValueW(
                hkey,
                index,
                name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                &mut value_type,
                data.as_mut_ptr(),
                &mut data_len,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        if let Some(port) = utf16_reg_sz(&data, data_len)
            && port.to_ascii_uppercase().starts_with("COM")
            && !ports.iter().any(|existing| existing == &port)
        {
            ports.push(port);
        }
        index += 1;
    }
    unsafe {
        RegCloseKey(hkey);
    }
    ports
}

#[cfg(windows)]
fn utf16_reg_sz(data: &[u8], data_len: u32) -> Option<String> {
    let byte_len = (data_len as usize).min(data.len());
    if byte_len < 2 {
        return None;
    }
    let mut units = Vec::with_capacity(byte_len / 2);
    for chunk in data[..byte_len].chunks_exact(2) {
        units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    if units.last() == Some(&0) {
        units.pop();
    }
    let port = String::from_utf16_lossy(&units);
    (!port.is_empty()).then_some(port)
}

#[cfg(not(windows))]
fn find_unix_shell(candidates: &[&str]) -> Option<String> {
    for candidate in candidates {
        if Path::new(candidate).is_file() {
            return Some((*candidate).to_string());
        }
    }
    let name = Path::new(candidates[0])
        .file_name()
        .and_then(|name| name.to_str())?;
    find_in_path(name)
}
