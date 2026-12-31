<p align="center">
  <img src="assets/readme/banner.png" alt="Rubby — native terminal for Windows" width="100%" />
</p>

<p align="center">
  <img src="assets/readme/logo.png" alt="Rubby logo" width="88" />
</p>

<h1 align="center">Rubby</h1>

<p align="center">
  A fast, native Windows terminal with tabs, splits, saved layouts, and a session daemon that keeps your shells alive.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows-0078D4?style=flat-square" alt="Windows" />
  <img src="https://img.shields.io/badge/language-Rust-DEA584?style=flat-square" alt="Rust" />
  <img src="https://img.shields.io/badge/license-MIT-3DA639?style=flat-square" alt="MIT" />
  <img src="https://img.shields.io/badge/version-0.1.0-1F7A63?style=flat-square" alt="0.1.0" />
</p>

<p align="center">
  <img src="assets/readme/workspace.png" alt="Rubby split workspace with the projects sidebar" width="100%" />
</p>

## Features

- **Tabs and splits.** Open sessions as `tab1`, `tab2`, `tab3`, rename them, and split a pane right or down. Drag a divider to resize.
- **Projects sidebar.** Keep projects, saved layouts, and running agents in one place. Restore a layout without stacking extra tabs.
- **Session daemon.** `rubbyd` owns the PTYs, so closing a tab or restarting the UI can bring the same terminal content back.
- **Search and links.** `Ctrl+F` searches scrollback. `Ctrl+click` opens URLs and `file:line` references.
- **Command palette.** `Ctrl+Shift+P` jumps to tabs, layouts, themes, and pane actions.
- **Themes.** Dark, Catppuccin Mocha, Tokyo Night, Dracula, One Dark, and Light, with ANSI, 256-color, and TrueColor.
- **Claude context link.** Click the swap control on a split divider to share selection or recent output with a Claude, Cursor, or Grok pane.
- **Status bar.** Transient messages stay on a slim bar at the bottom of the window.

## Screenshots

### Settings

Theme, font, cursor, opacity, terminal history, profiles, and shortcuts live in a dedicated Settings tab.

<p align="center">
  <img src="assets/readme/settings.png" alt="Rubby Settings appearance page" width="100%" />
</p>

### Search

Search the focused pane, then jump between matches with `F3` and `Shift+F3`.

<p align="center">
  <img src="assets/readme/search.png" alt="Scrollback search in Rubby" width="100%" />
</p>

### Command palette

Filter commands, layouts, and themes from one overlay.

<p align="center">
  <img src="assets/readme/palette.png" alt="Rubby command palette" width="100%" />
</p>

### Claude context link

Link adjacent panes, then send a selection or the last N lines, optionally with the working directory and git summary.

<p align="center">
  <img src="assets/readme/claude-link.png" alt="Sharing pane context with Claude" width="100%" />
</p>

## Requirements

- Windows 10 or later
- [Rust](https://rustup.rs/) with edition 2024 support
- `rubbyd.exe` next to `rubby.exe` (the UI build copies it automatically)

## Build

```powershell
cargo build --release
```

The release binaries land in `target\release\`:

- `rubby.exe` — the window
- `rubbyd.exe` — the session daemon

## Run

```powershell
.\target\release\rubby.exe
```

Keep both executables in the same folder. Rubby starts `rubbyd` if it is not already running.

To share a copy with another PC, zip `rubby.exe` and `rubbyd.exe` together. The other machine does not need Rust.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+,` | Open or focus Settings |
| `Ctrl+Shift+T` | New session |
| `Ctrl+B` | Toggle the projects sidebar |
| `Ctrl+C` | Copy the selection, or interrupt if nothing is selected |
| `Ctrl+V` / `Ctrl+Shift+V` | Paste into the focused pane |
| `Ctrl+F` | Search scrollback |
| `F3` / `Shift+F3` | Next or previous search match |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+click` | Open a URL or `file:line` link |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next or previous tab |
| `Ctrl+Shift+D` | Split right |
| `Ctrl+Shift+E` | Split down |
| `Ctrl+Shift+W` | Close focused pane or tab |
| `Ctrl+Shift+Delete` / `Alt+Delete` | Close focused pane |
| `Esc` | Close Settings, search, palette, or the profile picker |

## Architecture

Rubby is a Cargo workspace with three crates:

| Crate | Role |
| --- | --- |
| `rubby` | egui / eframe window, tabs, splits, sidebar, and terminal rendering via `alacritty_terminal` |
| `rubbyd` | Session daemon that owns PTYs through `portable-pty` |
| `rubby-protocol` | Versioned local protocol between the UI and the daemon |

Settings and layouts live under `%APPDATA%\rubby\`:

- `config.json` — appearance and terminal options
- `saved_layouts.json` — named layouts
- `layout.json` — live daemon layout
- `parked_sessions.json` — parked session index

## License

MIT
