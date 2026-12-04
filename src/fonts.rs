//! Font setup.
//!
//! - Text (cells, headers, buttons): bundled IBM Plex Sans, the font Zed uses
//!   for its UI. SemiBold for column headers.
//! - Monospace (row numbers, cell reference): the desktop's monospace font,
//!   asked from fontconfig the way terminals do, so stylix / GNOME / fonts.conf
//!   settings are respected. Falls back to bundled JetBrains Mono.

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

const SANS_REGULAR: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf");
const SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf");
const MONO_FALLBACK: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// Font family for bold text (column headers).
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn system_monospace() -> Option<FontData> {
    let fc = fontconfig::Fontconfig::new()?;
    let font = fc.find("monospace", None).ok()?;
    let mut data = FontData::from_owned(std::fs::read(&font.path).ok()?);
    data.index = font.index.unwrap_or(0).max(0) as u32;
    Some(data)
}

pub fn install(ctx: &egui::Context) {
    let mono = system_monospace().unwrap_or_else(|| FontData::from_static(MONO_FALLBACK));

    let mut defs = FontDefinitions::default();
    // egui's built-ins stay behind ours as fallbacks for emoji and symbols.
    let fallbacks = defs.families[&FontFamily::Proportional].clone();

    defs.font_data
        .insert("sans".into(), Arc::new(FontData::from_static(SANS_REGULAR)));
    defs.font_data.insert(
        "sans-semibold".into(),
        Arc::new(FontData::from_static(SANS_SEMIBOLD)),
    );
    defs.font_data.insert("mono".into(), Arc::new(mono));

    let chain = |first: &[&str]| -> Vec<String> {
        first
            .iter()
            .map(|s| (*s).to_owned())
            .chain(fallbacks.iter().cloned())
            .collect()
    };
    defs.families
        .insert(FontFamily::Proportional, chain(&["sans"]));
    defs.families
        .insert(FontFamily::Monospace, chain(&["mono", "sans"]));
    defs.families
        .insert(bold(), chain(&["sans-semibold", "sans"]));

    ctx.set_fonts(defs);
}
