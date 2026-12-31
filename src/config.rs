//! User settings: load and save `rubby/config.json` in the OS config directory.

use std::fs;
use std::path::PathBuf;

use directories::BaseDirs;
use serde::{Deserialize, Serialize};

pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 32.0;
pub const MIN_OPACITY: f32 = 0.35;
pub const MAX_SCROLLBACK: usize = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Dark,
    CatppuccinMocha,
    TokyoNight,
    Dracula,
    OneDark,
    Light,
}

impl ThemePreset {
    pub const ALL: [Self; 6] = [
        Self::Dark,
        Self::CatppuccinMocha,
        Self::TokyoNight,
        Self::Dracula,
        Self::OneDark,
        Self::Light,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::CatppuccinMocha => "Catppuccin Mocha",
            Self::TokyoNight => "Tokyo Night",
            Self::Dracula => "Dracula",
            Self::OneDark => "One Dark",
            Self::Light => "Light",
        }
    }

    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Block,
    Underline,
    Beam,
}

impl CursorStyle {
    pub const ALL: [Self; 3] = [Self::Block, Self::Underline, Self::Beam];

    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "Block",
            Self::Underline => "Underline",
            Self::Beam => "Beam",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub font_size: f32,
    pub font_family: String,
    pub theme: ThemePreset,
    pub default_shell: String,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub scrollback_lines: usize,
    pub opacity: f32,
    pub sidebar_open: bool,
    pub editor_command: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            font_family: String::new(),
            theme: ThemePreset::Dark,
            default_shell: default_shell(),
            cursor_style: CursorStyle::Block,
            cursor_blink: false,
            scrollback_lines: 10_000,
            opacity: 1.0,
            sidebar_open: true,
            editor_command: default_editor(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Self>(&text)
                .unwrap_or_default()
                .sanitized(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(&self.clone().sanitized())
            .map_err(|err| format!("could not encode settings: {err}"))?;
        fs::write(&path, json)
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
        Ok(path)
    }

    pub fn sanitized(mut self) -> Self {
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.opacity = self.opacity.clamp(MIN_OPACITY, 1.0);
        self.scrollback_lines = self.scrollback_lines.min(MAX_SCROLLBACK);
        self.font_family = self.font_family.trim().to_string();
        self.default_shell = self.default_shell.trim().to_string();
        if self.default_shell.is_empty() {
            self.default_shell = default_shell();
        }
        self.editor_command = self.editor_command.trim().to_string();
        if self.editor_command.is_empty() {
            self.editor_command = default_editor();
        }
        self
    }
}

pub fn config_path() -> PathBuf {
    if let Some(dirs) = BaseDirs::new() {
        return dirs.config_dir().join("rubby").join("config.json");
    }
    fallback_config_dir().join("rubby").join("config.json")
}

fn fallback_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata);
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".config");
    }
    PathBuf::from(".")
}

pub fn default_editor() -> String {
    "cursor".into()
}

pub fn editor_label(command: &str) -> String {
    let stem = PathBuf::from(command.trim())
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or(command)
        .trim()
        .to_string();
    if stem.eq_ignore_ascii_case("cursor") {
        "Cursor".into()
    } else if stem.eq_ignore_ascii_case("code") {
        "VS Code".into()
    } else if stem.eq_ignore_ascii_case("code-insiders") {
        "VS Code Insiders".into()
    } else if stem.is_empty() {
        "Cursor".into()
    } else {
        stem
    }
}

pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        "powershell.exe".into()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/bash".into()
            }
        })
    }
}

pub fn shell_choices() -> &'static [(&'static str, &'static str)] {
    #[cfg(windows)]
    {
        &[
            ("PowerShell", "powershell.exe"),
            ("CMD", "cmd.exe"),
            ("pwsh", "pwsh.exe"),
        ]
    }
    #[cfg(not(windows))]
    {
        &[
            ("Bash", "/bin/bash"),
            ("Zsh", "/bin/zsh"),
            ("sh", "/bin/sh"),
        ]
    }
}
