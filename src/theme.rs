//! Kanagawa Dragon, from rebelot/kanagawa.nvim.

use eframe::egui::{self, Color32, CornerRadius, Stroke};

/// An sRGB colour with straight (not premultiplied) alpha. Kept as bytes so
/// the rest of the app (rules, tests) can compare colours exactly; the UI
/// converts with `c()` when painting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Colour {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// The same colour with its opacity scaled by `f` (0..=1).
    pub fn fade(self, f: f32) -> Self {
        Self {
            a: (self.a as f32 * f.clamp(0.0, 1.0)).round() as u8,
            ..self
        }
    }
}

impl From<Colour> for Color32 {
    fn from(c: Colour) -> Self {
        Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
    }
}

/// A theme colour as egui's colour type.
pub fn c(colour: Colour) -> Color32 {
    colour.into()
}

const fn hex(c: u32) -> Colour {
    Colour::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const fn hexa(c: u32, a: u8) -> Colour {
    Colour { a, ..hex(c) }
}

// Palette.
pub const BLACK0: Colour = hex(0x0d0c0c);
pub const BLACK1: Colour = hex(0x12120f);
pub const BLACK2: Colour = hex(0x1d1c19);
pub const BLACK3: Colour = hex(0x181616);
pub const BLACK4: Colour = hex(0x282727);
pub const BLACK5: Colour = hex(0x393836);
pub const BLACK6: Colour = hex(0x625e5a);
pub const WHITE: Colour = hex(0xc5c9c5);
pub const GRAY: Colour = hex(0xa6a69c);
pub const PINK: Colour = hex(0xa292a3);
pub const YELLOW: Colour = hex(0xc4b28a);
pub const ORANGE: Colour = hex(0xb6927b);
pub const RED: Colour = hex(0xc4746e);
pub const GREEN: Colour = hex(0x87a987);
pub const AQUA: Colour = hex(0x8ea4a2);
pub const BLUE: Colour = hex(0x8ba4b0);
pub const VIOLET: Colour = hex(0x8992a7);
pub const WAVE_BLUE: Colour = hex(0x2d4f67);

// Roles used by the grid.
pub const GRID_BG: Colour = BLACK3;
pub const CHROME_BG: Colour = BLACK0;
pub const BAR_BG: Colour = BLACK4; // toolbar + status bar
pub const BAR_LINE: Colour = BLACK3; // dividers on the bars
pub const BAR_HINT: Colour = hex(0x7a8382);
pub const HEADER_BG: Colour = BLACK1; // column header + row numbers
pub const GRIDLINE: Colour = BLACK4;
pub const STRIPE: Colour = hexa(0xffffff, 4);
pub const CURSOR_LINE: Colour = hexa(0x393836, 90);
pub const RANGE_FILL: Colour = hexa(0x2d4f67, 110);
pub const MATCH_FILL: Colour = hexa(0xc4b28a, 22); // cells with a search match
pub const MATCH_TEXT: Colour = hexa(0xc4b28a, 95); // the matching text itself
pub const YANK_FILL: Colour = hexa(0xb6927b, 140); // highlight on yank
pub const HEADER_SEL: Colour = BLACK4;
pub const SHADOW: Colour = hexa(0x000000, 120);
pub const ACCENT: Colour = YELLOW;
pub const TEXT: Colour = WHITE;
pub const NUMBER: Colour = PINK;
pub const DATE: Colour = AQUA; // YYYY-MM-DD cells
pub const HEADER_TEXT: Colour = BLUE;
pub const DIM: Colour = BLACK6;

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();

    v.panel_fill = c(CHROME_BG);
    v.window_fill = c(BLACK1);
    v.extreme_bg_color = c(BLACK2);
    v.faint_bg_color = c(BLACK2);
    v.window_stroke = Stroke::new(1.0, c(BLACK5));
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.hyperlink_color = c(BLUE);
    v.warn_fg_color = c(ORANGE);
    v.error_fg_color = c(RED);
    v.selection.bg_fill = c(WAVE_BLUE);
    v.selection.stroke = Stroke::new(1.0, c(WHITE));
    v.text_cursor.stroke = Stroke::new(2.0, c(YELLOW));

    let r = CornerRadius::same(4);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = c(BLACK1);
    w.noninteractive.weak_bg_fill = c(BLACK1);
    w.noninteractive.bg_stroke = Stroke::new(1.0, c(BLACK4)); // separators
    w.noninteractive.fg_stroke = Stroke::new(1.0, c(WHITE)); // labels
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = c(BLACK2);
    w.inactive.weak_bg_fill = c(BLACK2);
    w.inactive.bg_stroke = Stroke::new(1.0, c(BLACK4));
    w.inactive.fg_stroke = Stroke::new(1.0, c(WHITE));
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = c(BLACK4);
    w.hovered.weak_bg_fill = c(BLACK4);
    w.hovered.bg_stroke = Stroke::new(1.0, c(BLACK6));
    w.hovered.fg_stroke = Stroke::new(1.5, c(WHITE));
    w.hovered.corner_radius = r;

    w.active.bg_fill = c(BLACK5);
    w.active.weak_bg_fill = c(BLACK5);
    w.active.bg_stroke = Stroke::new(1.0, c(YELLOW));
    w.active.fg_stroke = Stroke::new(1.5, c(WHITE));
    w.active.corner_radius = r;

    w.open.bg_fill = c(BLACK4);
    w.open.weak_bg_fill = c(BLACK4);
    w.open.bg_stroke = Stroke::new(1.0, c(BLACK6));
    w.open.fg_stroke = Stroke::new(1.0, c(WHITE));
    w.open.corner_radius = r;

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
}
