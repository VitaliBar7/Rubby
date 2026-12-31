//! Embedded Lucide SVG icons, rasterized through egui's SVG loader.

use eframe::egui::{self, Color32, Rect, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Settings,
    Plus,
    ExternalLink,
    Minimize2,
    Columns2,
    Rows2,
    X,
    SquareTerminal,
    Terminal,
    GitBranch,
    Usb,
    Server,
    Code,
    PanelLeft,
    Folder,
    Bot,
    ArrowLeftRight,
    ArrowRightLeft,
    ArrowUpDown,
    ArrowDownUp,
}

impl Icon {
    fn uri_stem(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Plus => "plus",
            Self::ExternalLink => "external-link",
            Self::Minimize2 => "minimize-2",
            Self::Columns2 => "columns-2",
            Self::Rows2 => "rows-2",
            Self::X => "x",
            Self::SquareTerminal => "square-terminal",
            Self::Terminal => "terminal",
            Self::GitBranch => "git-branch",
            Self::Usb => "usb",
            Self::Server => "server",
            Self::Code => "code",
            Self::PanelLeft => "panel-left",
            Self::Folder => "folder",
            Self::Bot => "bot",
            Self::ArrowLeftRight => "arrow-left-right",
            Self::ArrowRightLeft => "arrow-right-left",
            Self::ArrowUpDown => "arrow-up-down",
            Self::ArrowDownUp => "arrow-down-up",
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Settings => include_bytes!("../assets/icons/settings.svg"),
            Self::Plus => include_bytes!("../assets/icons/plus.svg"),
            Self::ExternalLink => include_bytes!("../assets/icons/external-link.svg"),
            Self::Minimize2 => include_bytes!("../assets/icons/minimize-2.svg"),
            Self::Columns2 => include_bytes!("../assets/icons/columns-2.svg"),
            Self::Rows2 => include_bytes!("../assets/icons/rows-2.svg"),
            Self::X => include_bytes!("../assets/icons/x.svg"),
            Self::SquareTerminal => include_bytes!("../assets/icons/square-terminal.svg"),
            Self::Terminal => include_bytes!("../assets/icons/terminal.svg"),
            Self::GitBranch => include_bytes!("../assets/icons/git-branch.svg"),
            Self::Usb => include_bytes!("../assets/icons/usb.svg"),
            Self::Server => include_bytes!("../assets/icons/server.svg"),
            Self::Code => include_bytes!("../assets/icons/code.svg"),
            Self::PanelLeft => include_bytes!("../assets/icons/panel-left.svg"),
            Self::Folder => include_bytes!("../assets/icons/folder.svg"),
            Self::Bot => include_bytes!("../assets/icons/bot.svg"),
            Self::ArrowLeftRight => include_bytes!("../assets/icons/arrow-left-right.svg"),
            Self::ArrowRightLeft => include_bytes!("../assets/icons/arrow-right-left.svg"),
            Self::ArrowUpDown => include_bytes!("../assets/icons/arrow-up-down.svg"),
            Self::ArrowDownUp => include_bytes!("../assets/icons/arrow-down-up.svg"),
        }
    }
}

pub fn install(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);
}

/// Paint a Lucide icon, inheriting `stroke="currentColor"` from `color`.
///
/// resvg cannot resolve `currentColor`, so the SVG stroke is baked to white and
/// egui's texture tint multiplies in the active/hover/muted color.
pub fn paint(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    let svg = inherit_stroke(icon.bytes());
    let uri = format!("bytes://rubby-{}.svg", icon.uri_stem());
    egui::Image::from_bytes(uri, svg)
        .fit_to_exact_size(rect.size())
        .tint(color)
        .paint_at(ui, rect);
}

fn inherit_stroke(svg: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(svg)
        .replace("currentColor", "#ffffff")
        .into_bytes()
}
