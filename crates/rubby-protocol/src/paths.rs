//! Runtime paths for the daemon token, layout snapshot, and IPC endpoint.

use std::env;
use std::fs;
use std::path::PathBuf;

pub fn runtime_dir() -> PathBuf {
    if let Ok(dir) = env::var("RUBBY_RUNTIME_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    config_dir()
}

pub fn token_path() -> PathBuf {
    runtime_dir().join("rubbyd.token")
}

pub fn layout_path() -> PathBuf {
    runtime_dir().join("layout.json")
}

pub fn endpoint_name() -> String {
    if let Ok(name) = env::var("RUBBYD_PIPE")
        && !name.trim().is_empty()
    {
        return name;
    }
    default_endpoint()
}

pub fn instance_mutex_name() -> String {
    let safe: String = endpoint_name()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!(r"Local\rubbyd-{safe}")
}

pub fn ensure_runtime_dir() -> Result<PathBuf, String> {
    let dir = runtime_dir();
    fs::create_dir_all(&dir).map_err(|err| format!("could not create {}: {err}", dir.display()))?;
    Ok(dir)
}

pub fn read_token() -> Result<String, String> {
    let path = token_path();
    fs::read_to_string(&path)
        .map(|text| text.trim().to_string())
        .map_err(|err| format!("could not read {}: {err}", path.display()))
}

pub fn write_token(token: &str) -> Result<(), String> {
    ensure_runtime_dir()?;
    let path = token_path();
    fs::write(&path, token).map_err(|err| format!("could not write {}: {err}", path.display()))
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn fill_random(bytes: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut file) = fs::File::open("/dev/urandom")
            && file.read_exact(bytes).is_ok()
        {
            return;
        }
    }
    #[cfg(windows)]
    {
        if windows_random(bytes) {
            return;
        }
    }
    let fallback = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    for (index, slot) in bytes.iter_mut().enumerate() {
        *slot = ((fallback >> ((index % 16) * 8)) as u8)
            ^ (std::process::id() as u8)
            ^ (index as u8).wrapping_mul(31);
    }
}

#[cfg(windows)]
fn windows_random(bytes: &mut [u8]) -> bool {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn SystemFunction036(random_buffer: *mut u8, random_buffer_length: u32) -> u8;
    }
    unsafe { SystemFunction036(bytes.as_mut_ptr(), bytes.len() as u32) != 0 }
}

fn default_endpoint() -> String {
    #[cfg(windows)]
    {
        let user = env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let safe: String = user
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect();
        format!(r"\\.\pipe\rubbyd-{safe}")
    }
    #[cfg(not(windows))]
    {
        runtime_dir()
            .join("rubbyd.sock")
            .to_string_lossy()
            .into_owned()
    }
}

fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("rubby");
        }
    }
    if let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".config").join("rubby");
    }
    PathBuf::from(".").join("rubby")
}
