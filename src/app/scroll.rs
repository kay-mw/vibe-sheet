//! Grid geometry and scrolling, as plain numbers so it can be tested
//! without a window.
//!
//! Content coordinates: x = 0 is the left edge of the row-number gutter, and
//! y = 0 the top of the header row. Both the gutter and the header are pinned,
//! so on screen a column sits at `col_x(c) - scroll.0` and a data row at
//! `row_y(r) - scroll.1`, drawn underneath the pinned strips.

use super::{Align, App, HEADER_H, ROW_H};

impl App {
    /// Width of the row-number gutter; grows with the number of digits.
    pub fn gutter(&self) -> f32 {
        let digits = (self.sheet.rows().max(1) as f32).log10().floor() + 1.0;
        (digits * 9.0 + 16.0).max(44.0)
    }

    /// Left edge of every column, plus the right edge of the last one.
    pub fn col_edges(&self) -> Vec<f32> {
        let mut xs = Vec::with_capacity(self.widths.len() + 1);
        let mut x = self.gutter();
        for &w in &self.widths {
            xs.push(x);
            x += w;
        }
        xs.push(x);
        xs
    }

    /// Top of data row `r` (r >= 1), in content coordinates.
    pub fn row_y(r: usize) -> f32 {
        HEADER_H + (r as f32 - 1.0) * ROW_H
    }

    /// The scrollable size: every column and row, plus a little slack.
    pub fn content_size(&self) -> (f32, f32) {
        let w = self.col_edges().last().copied().unwrap_or(0.0) + 40.0;
        let h = HEADER_H + (self.sheet.rows() as f32 - 1.0) * ROW_H + ROW_H * 2.0;
        (w, h)
    }

    pub fn clamp_scroll(&mut self) {
        let (cw, ch) = self.content_size();
        let max_x = (cw - self.view.0).max(0.0);
        let max_y = (ch - self.view.1).max(0.0);
        self.scroll.0 = self.scroll.0.clamp(0.0, max_x);
        self.scroll.1 = self.scroll.1.clamp(0.0, max_y);
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.scroll.0 += dx;
        self.scroll.1 += dy;
        self.clamp_scroll();
    }

    /// Bring the cursor cell into view (just enough, like Vim). Going to the
    /// header row means "go to the top", since the header is pinned anyway.
    pub fn scroll_sel_into_view(&mut self) {
        let (r, c) = self.sel;
        let xs = self.col_edges();
        let gutter = self.gutter();
        if c + 1 < xs.len() {
            let (left, right) = (xs[c], xs[c + 1]);
            if right - self.scroll.0 > self.view.0 {
                self.scroll.0 = right - self.view.0;
            }
            if left - self.scroll.0 < gutter {
                self.scroll.0 = left - gutter;
            }
        }
        if r == 0 {
            self.scroll.1 = 0.0;
        } else {
            let top = Self::row_y(r);
            let bottom = top + ROW_H;
            if bottom - self.scroll.1 > self.view.1 {
                self.scroll.1 = bottom - self.view.1;
            }
            if top - self.scroll.1 < HEADER_H {
                self.scroll.1 = top - HEADER_H;
            }
        }
        self.clamp_scroll();
    }

    /// `zz` / `zt` / `zb`: put the cursor row in the middle / at the top /
    /// at the bottom of the rows below the pinned header.
    pub fn align_sel(&mut self, align: Align) {
        let top = Self::row_y(self.sel.0.max(1));
        self.scroll.1 = match align {
            Align::Center => top + ROW_H / 2.0 - (HEADER_H + self.view.1) / 2.0,
            Align::Top => top - HEADER_H,
            Align::Bottom => top + ROW_H - self.view.1,
        };
        self.clamp_scroll();
    }

    /// Apply scrolling that key commands asked for. The UI calls this once
    /// it knows the view's size.
    pub fn apply_scroll_requests(&mut self, view: (f32, f32)) {
        self.view = view;
        if std::mem::take(&mut self.scroll_to_sel) {
            self.scroll_sel_into_view();
        }
        if let Some(align) = self.scroll_align.take() {
            self.align_sel(align);
        }
        self.clamp_scroll();
    }

    /// Which data rows (start..end) and columns (start..end) are on screen.
    pub fn visible(&self) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let rows = self.sheet.rows();
        let first_row = (((self.scroll.1) / ROW_H).floor().max(0.0) as usize + 1).min(rows);
        let last_row = (((self.scroll.1 + self.view.1 - HEADER_H) / ROW_H)
            .ceil()
            .max(0.0) as usize
            + 2)
        .min(rows);
        let xs = self.col_edges();
        let cols = self.sheet.cols().min(xs.len().saturating_sub(1));
        let left = self.scroll.0 + self.gutter();
        let right = self.scroll.0 + self.view.0;
        let first_col = xs[..cols].partition_point(|&x| x < left).saturating_sub(1);
        let last_col = xs[..cols].partition_point(|&x| x < right).min(cols);
        (first_row..last_row, first_col..last_col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::vim_tests_support::keys;

    /// 300 rows in an 800×600 view.
    fn tall() -> App {
        let mut a = App::blank();
        let mut cells = vec![vec!["h".to_owned()]];
        cells.extend((1..=300).map(|i| vec![i.to_string()]));
        a.sheet.restore(cells);
        a.widths = vec![100.0];
        a.view = (800.0, 600.0);
        a
    }

    /// Where the cursor row's top is on screen.
    fn cursor_y(a: &App) -> f32 {
        App::row_y(a.sel.0) - a.scroll.1
    }

    #[test]
    fn jumps_scroll_the_cursor_into_view_and_gg_goes_to_the_top() {
        let mut a = tall();
        keys(&mut a, "G");
        a.apply_scroll_requests(a.view);
        let y = cursor_y(&a);
        assert!(y >= HEADER_H && y + ROW_H <= 600.0, "row at {y}");
        keys(&mut a, "gg");
        a.apply_scroll_requests(a.view);
        assert_eq!(a.scroll.1, 0.0);
        assert_eq!(a.sel.0, 0);
    }

    #[test]
    fn zz_zt_zb_place_the_cursor_row() {
        let mut a = tall();
        keys(&mut a, "150G");
        a.apply_scroll_requests(a.view);
        keys(&mut a, "zz");
        a.apply_scroll_requests(a.view);
        let middle = (HEADER_H + 600.0) / 2.0;
        assert!((cursor_y(&a) + ROW_H / 2.0 - middle).abs() < 1.0);
        keys(&mut a, "zt");
        a.apply_scroll_requests(a.view);
        assert!((cursor_y(&a) - HEADER_H).abs() < 1.0);
        keys(&mut a, "zb");
        a.apply_scroll_requests(a.view);
        assert!((cursor_y(&a) + ROW_H - 600.0).abs() < 1.0);
        assert_eq!(a.sel.0, 150); // only the view moved
    }

    #[test]
    fn scrolling_stops_at_the_edges() {
        let mut a = tall();
        a.scroll_by(0.0, -50.0);
        assert_eq!(a.scroll, (0.0, 0.0));
        a.scroll_by(500.0, 1e9);
        let (_, ch) = a.content_size();
        assert_eq!(a.scroll, (0.0, ch - 600.0)); // narrow sheet: no sideways scroll
    }

    #[test]
    fn visible_rows_follow_the_scroll() {
        let mut a = tall();
        a.scroll.1 = ROW_H * 100.0;
        let (rows, cols) = a.visible();
        assert!(rows.contains(&101) && !rows.contains(&99));
        assert_eq!(cols, 0..1);
    }
}
