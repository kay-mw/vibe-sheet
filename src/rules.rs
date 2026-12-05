//! Per-column rules from `vibe-sheet.toml` in the workbook folder:
//! conditional colours, validation, and dropdown suggestions.
//!
//! ```toml
//! [albums.Rating]                 # sheet (file name without .csv), column header
//! colour = "scale"                # red → yellow → green across the column's range
//! validate = { min = 0, max = 10 }
//!
//! [songs.Mood]
//! validate = { one_of = ["chill", "hype", "sad"] }   # dropdown while editing
//! colour = { equals = { hype = "red", chill = "blue" } }
//!
//! [songs.Rating]
//! colour = { at_least = { "9" = "green", "7" = "yellow", "0" = "red" } }
//!
//! [albums.Comments]
//! suggest = false                 # no dropdown of existing values here
//! ```
//!
//! Rules are matched by column *header*, so they follow a column when it moves.
//! Colours are Kanagawa names (red, orange, yellow, green, aqua, blue, violet,
//! pink, gray) or "#rrggbb".

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::Color32;
use serde::Deserialize;

use crate::sheet::{looks_date, looks_numeric};
use crate::theme as t;

pub const FILE_NAME: &str = "vibe-sheet.toml";

/// Sheet name → column header → rule.
pub type Rules = HashMap<String, HashMap<String, ColumnRule>>;

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ColumnRule {
    #[serde(default)]
    colour: Option<ColourSpec>,
    #[serde(default)]
    validate: Option<Validate>,
    /// Offer existing values from the column while typing (default on).
    #[serde(default)]
    suggest: Option<bool>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
enum ColourSpec {
    /// `colour = "scale"`
    Named(String),
    Table(ColourTable),
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct ColourTable {
    /// `scale = [low, high]`: red at low, green at high.
    scale: Option<[f64; 2]>,
    /// Exact text → colour (case-insensitive).
    equals: Option<HashMap<String, String>>,
    /// Number threshold → colour; the highest threshold the value reaches wins.
    at_least: Option<HashMap<String, String>>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(deny_unknown_fields)]
struct Validate {
    min: Option<f64>,
    max: Option<f64>,
    one_of: Option<Vec<String>>,
}

/// Parse colour names / hex. Unknown names fall back to gray.
fn colour(name: &str) -> Color32 {
    let n = name.trim().to_lowercase();
    if let Some(hex) = n.strip_prefix('#')
        && hex.len() == 6
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    }
    match n.as_str() {
        "red" => t::RED,
        "orange" => t::ORANGE,
        "yellow" => t::YELLOW,
        "green" => t::GREEN,
        "aqua" | "cyan" | "teal" => t::AQUA,
        "blue" => t::BLUE,
        "violet" | "purple" => t::VIOLET,
        "pink" => t::PINK,
        _ => t::GRAY,
    }
}

fn lerp(a: Color32, b: Color32, f: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Red → yellow → green for `f` in 0..=1.
fn scale_colour(f: f32) -> Color32 {
    let f = f.clamp(0.0, 1.0);
    if f < 0.5 {
        lerp(t::RED, t::YELLOW, f * 2.0)
    } else {
        lerp(t::YELLOW, t::GREEN, (f - 0.5) * 2.0)
    }
}

fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() { None } else { s.parse().ok() }
}

impl ColumnRule {
    /// Does this rule colour cells by a scale whose range comes from the data?
    pub fn wants_data_range(&self) -> bool {
        matches!(&self.colour, Some(ColourSpec::Named(n)) if n == "scale")
            && self.range_from_validation().is_none()
    }

    fn range_from_validation(&self) -> Option<(f64, f64)> {
        let v = self.validate.as_ref()?;
        Some((v.min?, v.max?))
    }

    /// Background colour for a cell value. `data_range` is the column's
    /// min/max, used by `colour = "scale"` when there's no validation range.
    pub fn fill(&self, value: &str, data_range: Option<(f64, f64)>) -> Option<Color32> {
        let spec = self.colour.as_ref()?;
        let scale = |lo: f64, hi: f64| {
            let v = number(value)?;
            let f = if hi > lo { (v - lo) / (hi - lo) } else { 1.0 };
            Some(scale_colour(f as f32))
        };
        match spec {
            ColourSpec::Named(n) if n == "scale" => {
                let (lo, hi) = self.range_from_validation().or(data_range)?;
                scale(lo, hi)
            }
            ColourSpec::Named(_) => None,
            ColourSpec::Table(table) => {
                if let Some([lo, hi]) = table.scale
                    && let Some(c) = scale(lo, hi)
                {
                    return Some(c);
                }
                if let Some(map) = &table.equals {
                    let v = value.trim();
                    if let Some((_, c)) = map.iter().find(|(k, _)| k.eq_ignore_ascii_case(v)) {
                        return Some(colour(c));
                    }
                }
                if let Some(map) = &table.at_least {
                    let v = number(value)?;
                    return map
                        .iter()
                        .filter_map(|(k, c)| Some((k.trim().parse::<f64>().ok()?, c)))
                        .filter(|(k, _)| v >= *k)
                        .max_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, c)| colour(c));
                }
                None
            }
        }
    }

    /// Check a value about to be entered. Empty is always fine. Returns the
    /// value to store (a list entry's own spelling), or what's wrong.
    pub fn check(&self, value: &str) -> Result<String, String> {
        let Some(v) = &self.validate else {
            return Ok(value.to_owned());
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        if v.min.is_some() || v.max.is_some() {
            let Some(n) = number(trimmed) else {
                return Err(format!("must be a number{}", range_text(v.min, v.max)));
            };
            if v.min.is_some_and(|m| n < m) || v.max.is_some_and(|m| n > m) {
                return Err(format!("must be{}", range_text(v.min, v.max)));
            }
        }
        if let Some(list) = &v.one_of {
            return match list.iter().find(|o| o.eq_ignore_ascii_case(trimmed)) {
                Some(o) => Ok(o.clone()),
                None => Err(format!("must be one of: {}", list.join(", "))),
            };
        }
        Ok(value.to_owned())
    }

    /// The allowed values, if this column has a list.
    pub fn one_of(&self) -> Option<&[String]> {
        self.validate.as_ref()?.one_of.as_deref()
    }

    pub fn suggests(&self) -> bool {
        self.suggest.unwrap_or(true)
    }

    fn has_number_rule(&self) -> bool {
        self.validate
            .as_ref()
            .is_some_and(|v| v.min.is_some() || v.max.is_some())
    }
}

fn fmt(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        x.to_string()
    }
}

fn range_text(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(a), Some(b)) => format!(" from {} to {}", fmt(a), fmt(b)),
        (Some(a), None) => format!(" of at least {}", fmt(a)),
        (None, Some(b)) => format!(" of at most {}", fmt(b)),
        (None, None) => String::new(),
    }
}

/// Dropdown options while typing `typed` into a column: the rule's list if it
/// has one, otherwise distinct text values already in the column. Prefix
/// matches first, then other matches; case-insensitive.
pub fn completions<'a>(
    rule: Option<&ColumnRule>,
    column: impl Iterator<Item = &'a str>,
    typed: &str,
) -> Vec<String> {
    let typed_l = typed.trim().to_lowercase();
    let pool: Vec<String> = match rule.and_then(ColumnRule::one_of) {
        Some(list) => list.to_vec(),
        None => {
            if typed_l.is_empty() || rule.is_some_and(|r| !r.suggests() || r.has_number_rule()) {
                return Vec::new();
            }
            // Existing text in the column, most used first.
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for v in column {
                let v = v.trim();
                if !v.is_empty() && !looks_numeric(v) && !looks_date(v) && !v.contains('\n') {
                    *counts.entry(v).or_default() += 1;
                }
            }
            let mut vals: Vec<_> = counts.into_iter().collect();
            vals.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            vals.into_iter().map(|(v, _)| v.to_owned()).collect()
        }
    };
    let (mut prefix, mut inner): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for v in pool {
        let l = v.to_lowercase();
        if l == typed_l && rule.and_then(ColumnRule::one_of).is_none() {
            continue; // already typed exactly; nothing to suggest
        }
        if l.starts_with(&typed_l) {
            prefix.push(v);
        } else if l.contains(&typed_l) {
            inner.push(v);
        }
    }
    prefix.append(&mut inner);
    prefix.truncate(8);
    prefix
}

/// Loaded rules per workbook folder, reloaded when the file changes.
#[derive(Default)]
pub struct Store {
    folders: HashMap<PathBuf, Loaded>,
    last_check: Option<Instant>,
}

#[derive(Default)]
struct Loaded {
    rules: Rules,
    modified: Option<SystemTime>,
}

impl Store {
    /// Look at the rule files again (at most every half second). Returns a
    /// message if a file failed to parse.
    pub fn refresh(&mut self, folder: &Path) -> Option<String> {
        let due = self
            .last_check
            .is_none_or(|t| t.elapsed() > Duration::from_millis(500));
        if !due && self.folders.contains_key(folder) {
            return None;
        }
        self.last_check = Some(Instant::now());
        let path = folder.join(FILE_NAME);
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let entry = self.folders.entry(folder.to_path_buf()).or_default();
        if entry.modified == modified && (modified.is_some() || entry.rules.is_empty()) {
            return None;
        }
        entry.modified = modified;
        let Some(_) = modified else {
            entry.rules.clear(); // file was removed
            return None;
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => return Some(format!("{FILE_NAME}: {e}")),
        };
        match toml::from_str::<Rules>(&text) {
            Ok(rules) => {
                entry.rules = rules;
                None
            }
            // Keep the last good rules; just say what's wrong.
            Err(e) => Some(format!("{FILE_NAME}: {}", e.message())),
        }
    }

    /// Rules for each column of a sheet, by header name.
    pub fn for_columns<'a>(
        &self,
        folder: &Path,
        sheet: &str,
        headers: impl Iterator<Item = &'a str>,
    ) -> Vec<Option<ColumnRule>> {
        let cols = self.folders.get(folder).and_then(|l| l.rules.get(sheet));
        headers
            .map(|h| cols.and_then(|c| c.get(h.trim())).cloned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(toml_text: &str) -> Rules {
        toml::from_str(toml_text).unwrap()
    }

    fn rule(toml_text: &str) -> ColumnRule {
        rules(&format!("[s.c]\n{toml_text}"))["s"]["c"].clone()
    }

    #[test]
    fn parses_the_documented_examples() {
        let r = rules(
            r#"
            [albums.Rating]
            colour = "scale"
            validate = { min = 0, max = 10 }

            [songs.Mood]
            validate = { one_of = ["chill", "hype", "sad"] }
            colour = { equals = { hype = "red", chill = "blue" } }

            [songs.Rating]
            colour = { at_least = { "9" = "green", "7" = "yellow", "0" = "red" } }

            [albums.Comments]
            suggest = false
            "#,
        );
        assert_eq!(r.len(), 2);
        assert!(!r["albums"]["Comments"].suggests());
    }

    #[test]
    fn all_toml_nesting_styles_mean_the_same() {
        let dotted_headers = rules(
            "[ratings.Rating]\ncolour = \"scale\"\nvalidate = { min = 0, max = 10 }\n\
             [ratings.Comments]\nsuggest = false\n",
        );
        let dotted_keys = rules(
            "[ratings]\nRating.colour = \"scale\"\nRating.validate = { min = 0, max = 10 }\n\
             Comments.suggest = false\n",
        );
        let inline = rules(
            "[ratings]\nRating = { colour = \"scale\", validate = { min = 0, max = 10 } }\n\
             Comments = { suggest = false }\n",
        );
        for r in [&dotted_headers, &dotted_keys, &inline] {
            assert_eq!(
                r["ratings"]["Rating"].check("11"),
                Err("must be from 0 to 10".into())
            );
            assert!(r["ratings"]["Rating"].fill("10", None).is_some());
            assert!(!r["ratings"]["Comments"].suggests());
        }
    }
    #[test]
    fn rejects_typos_in_keys() {
        assert!(toml::from_str::<Rules>("[s.c]\nvalidte = { min = 0 }").is_err());
    }

    #[test]
    fn number_range_validation() {
        let r = rule("validate = { min = 0, max = 10 }");
        assert_eq!(r.check("7.5"), Ok("7.5".into()));
        assert_eq!(r.check(""), Ok("".into()));
        assert_eq!(r.check("11"), Err("must be from 0 to 10".into()));
        assert_eq!(
            r.check("great"),
            Err("must be a number from 0 to 10".into())
        );
    }

    #[test]
    fn list_validation_uses_the_lists_spelling() {
        let r = rule(r#"validate = { one_of = ["Chill", "Hype"] }"#);
        assert_eq!(r.check("hype"), Ok("Hype".into()));
        assert!(r.check("sad").is_err());
    }

    #[test]
    fn colour_scale_and_thresholds() {
        let scale = rule("colour = \"scale\"\nvalidate = { min = 0, max = 10 }");
        assert_eq!(scale.fill("0", None), Some(t::RED));
        assert_eq!(scale.fill("5", None), Some(t::YELLOW));
        assert_eq!(scale.fill("10", None), Some(t::GREEN));
        assert_eq!(scale.fill("n/a", None), None);

        let data = rule("colour = \"scale\"");
        assert!(data.wants_data_range());
        assert_eq!(data.fill("4", Some((2.0, 4.0))), Some(t::GREEN));

        let steps = rule(r#"colour = { at_least = { "9" = "green", "7" = "yellow" } }"#);
        assert_eq!(steps.fill("9.5", None), Some(t::GREEN));
        assert_eq!(steps.fill("8", None), Some(t::YELLOW));
        assert_eq!(steps.fill("3", None), None);

        let words = rule(r##"colour = { equals = { hype = "red", calm = "#000000" } }"##);
        assert_eq!(words.fill("Hype", None), Some(t::RED));
        assert_eq!(words.fill("calm", None), Some(Color32::BLACK));
    }

    #[test]
    fn completions_from_list_or_column() {
        let list = rule(r#"validate = { one_of = ["chill", "hype", "sad"] }"#);
        let none: [&str; 0] = [];
        assert_eq!(
            completions(Some(&list), none.into_iter(), ""),
            ["chill", "hype", "sad"]
        );
        assert_eq!(
            completions(Some(&list), none.into_iter(), "h"),
            ["hype", "chill"]
        );

        let col = [
            "Pink Floyd",
            "Radiohead",
            "Pink Floyd",
            "pinkpantheress",
            "9",
            "2024-01-01",
        ];
        assert_eq!(
            completions(None, col.into_iter(), "pi"),
            ["Pink Floyd", "pinkpantheress"]
        );
        assert!(completions(None, col.into_iter(), "").is_empty());
        assert!(completions(None, col.into_iter(), "Pink Floyd").is_empty());
        let off = rule("suggest = false");
        assert!(completions(Some(&off), col.into_iter(), "pi").is_empty());
    }

    #[test]
    fn store_loads_and_reloads() {
        let dir = std::env::temp_dir().join(format!("vibe-sheet-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::default();
        assert!(store.refresh(&dir).is_none());
        assert!(store.for_columns(&dir, "a", ["X"].into_iter())[0].is_none());

        std::fs::write(dir.join(FILE_NAME), "[a.X]\nvalidate = { min = 1 }\n").unwrap();
        store.last_check = None;
        assert!(store.refresh(&dir).is_none());
        assert!(store.for_columns(&dir, "a", ["X"].into_iter())[0].is_some());

        // A broken edit keeps the old rules and reports the problem.
        std::fs::write(dir.join(FILE_NAME), "[a.X\n").unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let f = std::fs::File::options()
            .write(true)
            .open(dir.join(FILE_NAME))
            .unwrap();
        f.set_modified(later).unwrap();
        store.last_check = None;
        assert!(store.refresh(&dir).is_some());
        assert!(store.for_columns(&dir, "a", ["X"].into_iter())[0].is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
