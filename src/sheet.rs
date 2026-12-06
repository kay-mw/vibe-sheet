//! The spreadsheet data model: a rectangular grid of strings.
//! Row 0 is the header row.

use std::cmp::Ordering;
use std::path::Path;

#[derive(Clone)]
pub struct Sheet {
    cells: Vec<Vec<String>>,
    cols: usize,
}

impl Sheet {
    pub fn new_blank() -> Self {
        let mut s = Self {
            cells: vec![vec![
                "Column 1".into(),
                "Column 2".into(),
                "Column 3".into(),
            ]],
            cols: 3,
        };
        for _ in 0..20 {
            s.cells.push(vec![String::new(); 3]);
        }
        s
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let delimiter = delimiter_for(path);
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(delimiter)
            .from_path(path)
            .map_err(|e| e.to_string())?;

        let mut cells = Vec::new();
        for record in reader.records() {
            let record = record.map_err(|e| e.to_string())?;
            cells.push(record.iter().map(str::to_owned).collect::<Vec<_>>());
        }
        if cells.is_empty() {
            cells.push(vec!["Column 1".into()]);
        }
        let mut sheet = Self { cells, cols: 0 };
        sheet.normalize();
        Ok(sheet)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let delimiter = delimiter_for(path);
        // Write to a temp file then rename, so a crash never leaves a half-written CSV.
        let tmp = path.with_extension("vibe-sheet-tmp");
        {
            let mut w = csv::WriterBuilder::new()
                .delimiter(delimiter)
                .from_path(&tmp)
                .map_err(|e| e.to_string())?;
            // Trailing rows with nothing in them aren't worth writing out.
            let used = self
                .cells
                .iter()
                .rposition(|row| row.iter().any(|c| !c.is_empty()))
                .map_or(1, |last| last + 1);
            for row in &self.cells[..used] {
                w.write_record(row).map_err(|e| e.to_string())?;
            }
            w.flush().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    /// Pad every row to the same width.
    fn normalize(&mut self) {
        self.cols = self.cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for row in &mut self.cells {
            row.resize(self.cols, String::new());
        }
    }

    /// Total rows including the header row.
    pub fn rows(&self) -> usize {
        self.cells.len()
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn get(&self, r: usize, c: usize) -> &str {
        self.cells
            .get(r)
            .and_then(|row| row.get(c))
            .map_or("", String::as_str)
    }

    /// Sets a cell and returns the previous value.
    pub fn set(&mut self, r: usize, c: usize, value: String) -> String {
        std::mem::replace(&mut self.cells[r][c], value)
    }

    /// Grow the grid so (r, c) exists.
    pub fn ensure(&mut self, r: usize, c: usize) {
        if c >= self.cols {
            self.cols = c + 1;
            for row in &mut self.cells {
                row.resize(self.cols, String::new());
            }
        }
        while self.cells.len() <= r {
            self.cells.push(vec![String::new(); self.cols]);
        }
    }

    pub fn insert_row(&mut self, at: usize) {
        self.cells
            .insert(at.min(self.cells.len()), vec![String::new(); self.cols]);
    }

    /// A copy of one row.
    pub fn row(&self, r: usize) -> Vec<String> {
        self.cells[r].clone()
    }

    /// Insert a row with the given contents, padded or trimmed to fit.
    pub fn insert_row_with(&mut self, at: usize, mut row: Vec<String>) {
        row.resize(self.cols, String::new());
        self.cells.insert(at.min(self.cells.len()), row);
    }

    pub fn remove_row(&mut self, at: usize) {
        if at > 0 && at < self.cells.len() {
            self.cells.remove(at);
        }
    }

    pub fn insert_col(&mut self, at: usize) {
        let at = at.min(self.cols);
        for row in &mut self.cells {
            row.insert(at, String::new());
        }
        self.cols += 1;
    }

    pub fn remove_col(&mut self, at: usize) {
        if self.cols > 1 && at < self.cols {
            for row in &mut self.cells {
                row.remove(at);
            }
            self.cols -= 1;
        }
    }

    /// Sort data rows (not the header) by a column. Numbers sort numerically,
    /// text case-insensitively, and empty cells always go last.
    ///
    /// With `order` (a column's `one_of` list), listed values sort in the
    /// list's order (e.g. Low, Medium, High) ahead of anything unlisted.
    pub fn sort_by_col(&mut self, c: usize, ascending: bool, order: Option<&[String]>) {
        let rank = |v: &str| order?.iter().position(|o| o.eq_ignore_ascii_case(v));
        self.cells[1..].sort_by(|a, b| {
            let (a, b) = (a[c].trim(), b[c].trim());
            match (a.is_empty(), b.is_empty()) {
                (true, true) => return Ordering::Equal,
                (true, false) => return Ordering::Greater,
                (false, true) => return Ordering::Less,
                _ => {}
            }
            let ord = match (rank(a), rank(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => match (a.parse::<f64>(), b.parse::<f64>()) {
                    (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    _ => a.to_lowercase().cmp(&b.to_lowercase()),
                },
            };
            if ascending { ord } else { ord.reverse() }
        });
    }

    /// Whole-grid copy, used for undo of structural changes.
    pub fn snapshot(&self) -> Vec<Vec<String>> {
        self.cells.clone()
    }

    pub fn restore(&mut self, cells: Vec<Vec<String>>) {
        self.cells = cells;
        self.normalize();
    }
}

fn delimiter_for(path: &Path) -> u8 {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("tsv") => b'\t',
        _ => b',',
    }
}

pub fn looks_numeric(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.parse::<f64>().is_ok()
}

/// Byte ranges of web links (`http://…`, `https://…`) in `text`. A link runs
/// to the next whitespace, minus trailing punctuation from the surrounding
/// sentence ("see https://x.com." → no final dot; a `)` is kept only if the
/// link has a matching `(`, as in Wikipedia URLs).
pub fn link_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(i) = ["https://", "http://"]
        .iter()
        .filter_map(|p| text[from..].find(p))
        .min()
    {
        let start = from + i;
        let mut end = text[start..]
            .find(char::is_whitespace)
            .map_or(text.len(), |n| start + n);
        loop {
            let url = &text[start..end];
            let Some(last) = url.chars().last() else {
                break;
            };
            let trim = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | ']' | '}' | '>' => true,
                ')' => url.matches('(').count() < url.matches(')').count(),
                _ => false,
            };
            if !trim {
                break;
            }
            end -= last.len_utf8();
        }
        // Must have something after the scheme.
        if text[start..end]
            .split_once("://")
            .is_some_and(|(_, rest)| !rest.is_empty())
        {
            spans.push((start, end));
        }
        from = end.max(start + 1);
    }
    spans
}

/// The first web link in a cell, if any.
pub fn first_link(text: &str) -> Option<&str> {
    link_spans(text).first().map(|&(a, b)| &text[a..b])
}

/// An ISO 8601 calendar date, `YYYY-MM-DD`, with a real month and day.
pub fn looks_date(s: &str) -> bool {
    let b = s.trim().as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        b[r].iter().try_fold(0, |n, &d| {
            d.is_ascii_digit().then(|| n * 10 + u32::from(d - b'0'))
        })
    };
    let (Some(year), Some(month), Some(day)) = (num(0..4), num(5..7), num(8..10)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Spreadsheet-style column name: 0 -> A, 25 -> Z, 26 -> AA.
pub fn col_name(mut c: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn col_names() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(27), "AB");
    }

    #[test]
    fn round_trip_with_quotes_and_ragged_rows() {
        let dir = std::env::temp_dir().join(format!("vibe-sheet-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.csv");
        std::fs::write(&p, "a,b,c\n1,\"x, y\"\n\"multi\nline\",2,3,4\n").unwrap();
        let s = Sheet::load(&p).unwrap();
        assert_eq!(s.cols(), 4);
        assert_eq!(s.rows(), 3);
        assert_eq!(s.get(1, 1), "x, y");
        assert_eq!(s.get(2, 0), "multi\nline");
        s.save(&p).unwrap();
        let s2 = Sheet::load(&p).unwrap();
        assert_eq!(s2.snapshot(), s.snapshot());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sort_numeric_then_empty_last() {
        let mut s = Sheet::new_blank();
        s.restore(vec![
            vec!["h".into()],
            vec!["10".into()],
            vec!["".into()],
            vec!["9".into()],
            vec!["abc".into()],
        ]);
        s.sort_by_col(0, true, None);
        let col: Vec<_> = (1..s.rows()).map(|r| s.get(r, 0).to_owned()).collect();
        assert_eq!(col, ["9", "10", "abc", ""]);
        s.sort_by_col(0, false, None);
        let col: Vec<_> = (1..s.rows()).map(|r| s.get(r, 0).to_owned()).collect();
        assert_eq!(col, ["abc", "10", "9", ""]);
    }

    #[test]
    fn sort_follows_one_of_order() {
        let mut s = Sheet::new_blank();
        s.restore(
            ["h", "High", "", "low", "other", "Medium", "Low"]
                .iter()
                .map(|v| vec![(*v).to_owned()])
                .collect(),
        );
        let order: Vec<String> = ["Low", "Medium", "High"].map(String::from).into();
        s.sort_by_col(0, true, Some(&order));
        let col: Vec<_> = (1..s.rows()).map(|r| s.get(r, 0).to_owned()).collect();
        assert_eq!(col, ["low", "Low", "Medium", "High", "other", ""]);
        s.sort_by_col(0, false, Some(&order));
        let col: Vec<_> = (1..s.rows()).map(|r| s.get(r, 0).to_owned()).collect();
        assert_eq!(col, ["other", "High", "Medium", "low", "Low", ""]);
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn trailing_empty_rows_are_not_saved() {
        let dir = std::env::temp_dir().join(format!("vibe-sheet-trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.csv");
        let mut s = Sheet::new_blank(); // header + 20 empty rows
        s.set(2, 1, "x".into());
        s.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert_eq!(text, "Column 1,Column 2,Column 3\n,,\n,x,\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod date_tests {
    use super::looks_date;

    #[test]
    fn iso_dates() {
        assert!(looks_date("2026-12-04"));
        assert!(looks_date(" 2019-09-30 "));
        assert!(looks_date("2024-02-29")); // leap year
        assert!(!looks_date("2025-02-29"));
        assert!(!looks_date("2026-13-01"));
        assert!(!looks_date("2026-04-31"));
        assert!(!looks_date("2026-1-04"));
        assert!(!looks_date("2026/12/04"));
        assert!(!looks_date("04-12-2026"));
        assert!(!looks_date("2026-12-04T10:00"));
        assert!(!looks_date("abcd-ef-gh"));
    }
}

#[cfg(test)]
mod link_tests {
    use super::{first_link, link_spans};

    #[test]
    fn finds_links_in_text() {
        assert_eq!(
            first_link("https://rateyourmusic.com/release/album/x"),
            Some("https://rateyourmusic.com/release/album/x")
        );
        assert_eq!(
            first_link("see https://x.com/a, it's great."),
            Some("https://x.com/a")
        );
        assert_eq!(first_link("(https://x.com/a)"), Some("https://x.com/a"));
        assert_eq!(
            first_link("https://en.wikipedia.org/wiki/Animals_(album)"),
            Some("https://en.wikipedia.org/wiki/Animals_(album)")
        );
        assert_eq!(first_link("http://old.example"), Some("http://old.example"));
        assert_eq!(first_link("no link here"), None);
        assert_eq!(first_link("https://"), None);
        assert_eq!(link_spans("a http://x.y b https://z.w").len(), 2);
        assert_eq!(
            first_link("日本 https://例え.jp/パス 終"),
            Some("https://例え.jp/パス")
        );
    }
}
