//! Font setup.
//!
//! - Text (cells, headers, buttons): bundled IBM Plex Sans, the font Zed uses
//!   for its UI. SemiBold for column headers.
//! - Monospace (row numbers, cell reference): the desktop's monospace font,
//!   asked from fontconfig the way terminals do, so stylix / GNOME / fonts.conf
//!   settings are respected. Falls back to bundled JetBrains Mono.
//! - Fallbacks for characters Plex doesn't have (Japanese, Korean, Chinese,
//!   symbols): fonts already installed on the system, found via fontconfig,
//!   the way browsers fill in missing characters. Plex's own JP/KR versions
//!   are preferred so they match the rest of the text.

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use fontconfig::Fontconfig;

const SANS_REGULAR: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf");
const SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf");
const MONO_FALLBACK: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// System fonts to fill gaps, in order. Each entry is a list of families to
/// try; the first one installed is used. Missing ones are simply skipped.
const FALLBACKS: &[&[&str]] = &[
    // Japanese (kana + kanji), matching Plex.
    &[
        "IBM Plex Sans JP",
        "Noto Sans CJK JP",
        "Noto Sans JP",
        "Source Han Sans JP",
    ],
    // Korean (Hangul), matching Plex.
    &["IBM Plex Sans KR", "Noto Sans CJK KR", "Noto Sans KR"],
    // Everything else in CJK (e.g. simplified Chinese characters).
    &["Noto Sans CJK SC", "Noto Sans SC", "Source Han Sans SC"],
];

/// Font family for bold text (column headers).
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn load(path: &std::path::Path, index: Option<i32>) -> Option<FontData> {
    let mut data = FontData::from_owned(std::fs::read(path).ok()?);
    // Fontconfig packs a variable font's named instance into the high bits;
    // the face number in a collection is the low 16.
    data.index = (index.unwrap_or(0).max(0) as u32) & 0xffff;
    Some(data)
}

/// An installed font of exactly this family (fontconfig always answers with
/// *something*, so check it's really the one asked for).
fn installed(fc: &Fontconfig, family: &str) -> Option<(String, FontData)> {
    let font = fc.find(family, None).ok()?;
    if !font.name.to_lowercase().starts_with(&family.to_lowercase()) {
        return None;
    }
    Some((
        font.path.display().to_string(),
        load(&font.path, font.index)?,
    ))
}

/// Gap-filling fonts: one per `FALLBACKS` group, then the system sans-serif
/// (good symbol coverage, e.g. DejaVu). Skips files already loaded.
fn system_fallbacks(fc: &Fontconfig) -> Vec<FontData> {
    let mut seen = Vec::new();
    let mut fonts = Vec::new();
    for group in FALLBACKS {
        if let Some((path, data)) = group.iter().find_map(|f| installed(fc, f))
            && !seen.contains(&path)
        {
            seen.push(path);
            fonts.push(data);
        }
    }
    if let Ok(sans) = fc.find("sans-serif", None)
        && !seen.contains(&sans.path.display().to_string())
        && let Some(data) = load(&sans.path, sans.index)
    {
        fonts.push(data);
    }
    fonts
}

pub fn install(ctx: &egui::Context) {
    let fc = Fontconfig::new();
    let mono = fc
        .as_ref()
        .and_then(|fc| {
            let font = fc.find("monospace", None).ok()?;
            load(&font.path, font.index)
        })
        .unwrap_or_else(|| FontData::from_static(MONO_FALLBACK));
    let extra = fc.as_ref().map(system_fallbacks).unwrap_or_default();

    let mut defs = FontDefinitions::default();
    // egui's built-ins (emoji etc.) stay at the very end.
    let builtin = defs.families[&FontFamily::Proportional].clone();

    defs.font_data
        .insert("sans".into(), Arc::new(FontData::from_static(SANS_REGULAR)));
    defs.font_data.insert(
        "sans-semibold".into(),
        Arc::new(FontData::from_static(SANS_SEMIBOLD)),
    );
    defs.font_data.insert("mono".into(), Arc::new(mono));
    let mut fallbacks = Vec::new();
    for (i, data) in extra.into_iter().enumerate() {
        let name = format!("fallback-{i}");
        defs.font_data.insert(name.clone(), Arc::new(data));
        fallbacks.push(name);
    }
    fallbacks.extend(builtin);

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

#[cfg(test)]
mod tests {
    use super::*;

    /// On a machine with the CJK fonts, Japanese, Korean and Chinese text all
    /// lay out without "missing glyph" boxes. (Skipped if they're absent.)
    #[test]
    fn cjk_text_finds_glyphs() {
        let Some(fc) = Fontconfig::new() else { return };
        if installed(&fc, "IBM Plex Sans JP").is_none() {
            return;
        }
        let ctx = egui::Context::default();
        install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        for text in [
            "ぼくのりりっくのぼうよみ",
            "아이유",
            "中华人民共和国",
            "★ ✓ ●",
        ] {
            let missing = ctx.fonts_mut(|f| {
                let font = egui::FontId::proportional(14.0);
                text.chars()
                    .filter(|&c| !f.has_glyph(&font, c))
                    .collect::<String>()
            });
            assert!(missing.is_empty(), "no glyph for {missing:?} in {text:?}");
        }
    }
}
