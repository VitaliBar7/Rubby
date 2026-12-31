#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bidi;
mod claude_link;
mod clipboard;
mod config;
mod daemon_client;
mod icons;
mod links;
mod logo;
mod palette;
mod profile_picker;
mod profiles;
mod saved_layouts;
mod search_ui;
mod settings_ui;
mod sidebar;
mod tabs;
mod terminal;

fn main() -> eframe::Result {
    let config = config::AppConfig::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([960.0, 600.0])
        .with_min_inner_size([320.0, 200.0])
        .with_title("Rubby")
        .with_transparent(config.opacity < 0.999);
    if let Some(icon) = logo::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        clipboard_shortcuts: false,
        ..Default::default()
    };

    eframe::run_native(
        "Rubby",
        options,
        Box::new(|cc| Ok(Box::new(app::RubbyApp::new(cc)))),
    )
}
