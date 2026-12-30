//! Embedded Rubby brand mark. The PNG is compiled into the binary so launches
//! never depend on an external asset path.

use eframe::egui;

const LOGO_PNG: &[u8] = include_bytes!("../assets/rubby-logo.png");
const WINDOW_CROP_PAD: usize = 56;

pub fn window_icon() -> Option<egui::IconData> {
    decode_logo().map(crop_window_icon)
}

fn decode_logo() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(LOGO_PNG).ok()
}

fn crop_window_icon(icon: egui::IconData) -> egui::IconData {
    let width = icon.width as usize;
    let height = icon.height as usize;
    if width == 0 || height == 0 || icon.rgba.len() != width * height * 4 {
        return icon;
    }

    let Some((min_x, min_y, max_x, max_y)) = gem_bounds(&icon.rgba, width, height) else {
        return icon;
    };

    let gem_w = max_x - min_x + 1;
    let gem_h = max_y - min_y + 1;
    let mut side = gem_w.max(gem_h) + WINDOW_CROP_PAD * 2;
    side = side.min(width).min(height);
    side -= side % 4;
    if side < 4 {
        return icon;
    }

    let cx = (min_x + max_x) / 2;
    let cy = (min_y + max_y) / 2;
    let left = cx.saturating_sub(side / 2).min(width - side);
    let top = cy.saturating_sub(side / 2).min(height - side);

    let mut rgba = Vec::with_capacity(side * side * 4);
    for y in top..top + side {
        let start = (y * width + left) * 4;
        rgba.extend_from_slice(&icon.rgba[start..start + side * 4]);
    }

    egui::IconData {
        rgba,
        width: side as u32,
        height: side as u32,
    }
}

fn gem_bounds(rgba: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            if is_gem_pixel(rgba[i], rgba[i + 1], rgba[i + 2]) {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    (min_x <= max_x && min_y <= max_y).then_some((min_x, min_y, max_x, max_y))
}

fn is_gem_pixel(r: u8, g: u8, b: u8) -> bool {
    (r > 70 && r > g.saturating_add(20) && r > b.saturating_add(10))
        || (r > 180 && g > 180 && b > 180)
}
