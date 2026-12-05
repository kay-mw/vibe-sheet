//! Kanagawa Dragon, from rebelot/kanagawa.nvim.

use eframe::egui::{self, Color32, CornerRadius, Stroke};

const fn hex(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const fn hexa(c: u32, a: u8) -> Color32 {
    // Premultiplied, so scale the channels by alpha.
    const fn s(v: u32, a: u8) -> u8 {
        ((v & 0xff) * a as u32 / 255) as u8
    }
    Color32::from_rgba_premultiplied(s(c >> 16, a), s(c >> 8, a), s(c, a), a)
}

// Palette.
pub const BLACK0: Color32 = hex(0x0d0c0c);
pub const BLACK1: Color32 = hex(0x12120f);
pub const BLACK2: Color32 = hex(0x1d1c19);
pub const BLACK3: Color32 = hex(0x181616);
pub const BLACK4: Color32 = hex(0x282727);
pub const BLACK5: Color32 = hex(0x393836);
pub const BLACK6: Color32 = hex(0x625e5a);
pub const WHITE: Color32 = hex(0xc5c9c5);
pub const GRAY: Color32 = hex(0xa6a69c);
pub const PINK: Color32 = hex(0xa292a3);
pub const YELLOW: Color32 = hex(0xc4b28a);
pub const ORANGE: Color32 = hex(0xb6927b);
pub const RED: Color32 = hex(0xc4746e);
pub const GREEN: Color32 = hex(0x87a987);
pub const AQUA: Color32 = hex(0x8ea4a2);
pub const BLUE: Color32 = hex(0x8ba4b0);
pub const VIOLET: Color32 = hex(0x8992a7);
pub const WAVE_BLUE: Color32 = hex(0x2d4f67);

// Roles used by the grid.
pub const GRID_BG: Color32 = BLACK3;
pub const CHROME_BG: Color32 = BLACK0;
pub const BAR_BG: Color32 = BLACK4; // toolbar + status bar
pub const BAR_LINE: Color32 = BLACK3; // dividers on the bars
pub const BAR_HINT: Color32 = hex(0x7a8382);
pub const HEADER_BG: Color32 = BLACK1; // column header + row numbers
pub const GRIDLINE: Color32 = BLACK4;
pub const STRIPE: Color32 = hexa(0xffffff, 4);
pub const CURSOR_LINE: Color32 = hexa(0x393836, 90);
pub const RANGE_FILL: Color32 = hexa(0x2d4f67, 110);
pub const MATCH_FILL: Color32 = hexa(0xc4b28a, 22); // cells with a search match
pub const MATCH_TEXT: Color32 = hexa(0xc4b28a, 95); // the matching text itself
pub const YANK_FILL: Color32 = hexa(0xb6927b, 140); // highlight on yank
pub const HEADER_SEL: Color32 = BLACK4;
pub const ACCENT: Color32 = YELLOW;
pub const TEXT: Color32 = WHITE;
pub const NUMBER: Color32 = PINK;
pub const DATE: Color32 = AQUA; // YYYY-MM-DD cells
pub const HEADER_TEXT: Color32 = BLUE;
pub const DIM: Color32 = BLACK6;

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();

    v.panel_fill = CHROME_BG;
    v.window_fill = BLACK1;
    v.extreme_bg_color = BLACK2;
    v.faint_bg_color = BLACK2;
    v.window_stroke = Stroke::new(1.0, BLACK5);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.hyperlink_color = BLUE;
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    v.selection.bg_fill = WAVE_BLUE;
    v.selection.stroke = Stroke::new(1.0, WHITE);
    v.text_cursor.stroke = Stroke::new(2.0, YELLOW);

    let r = CornerRadius::same(4);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BLACK1;
    w.noninteractive.weak_bg_fill = BLACK1;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BLACK4); // separators
    w.noninteractive.fg_stroke = Stroke::new(1.0, WHITE); // labels
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = BLACK2;
    w.inactive.weak_bg_fill = BLACK2;
    w.inactive.bg_stroke = Stroke::new(1.0, BLACK4);
    w.inactive.fg_stroke = Stroke::new(1.0, WHITE);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = BLACK4;
    w.hovered.weak_bg_fill = BLACK4;
    w.hovered.bg_stroke = Stroke::new(1.0, BLACK6);
    w.hovered.fg_stroke = Stroke::new(1.5, WHITE);
    w.hovered.corner_radius = r;

    w.active.bg_fill = BLACK5;
    w.active.weak_bg_fill = BLACK5;
    w.active.bg_stroke = Stroke::new(1.0, YELLOW);
    w.active.fg_stroke = Stroke::new(1.5, WHITE);
    w.active.corner_radius = r;

    w.open.bg_fill = BLACK4;
    w.open.weak_bg_fill = BLACK4;
    w.open.bg_stroke = Stroke::new(1.0, BLACK6);
    w.open.fg_stroke = Stroke::new(1.0, WHITE);
    w.open.corner_radius = r;

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
}
