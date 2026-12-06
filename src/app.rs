use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, KeyboardShortcut,
    Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};

use crate::rules;
use crate::sheet::{Sheet, col_name, first_link, link_spans, looks_date, looks_numeric};
use crate::theme as t;

mod workbook;
use workbook::{Doc, NamePrompt};

const ROW_H: f32 = 28.0;
const HEADER_H: f32 = 32.0;
const PAD_X: f32 = 8.0;
const MIN_COL_W: f32 = 48.0;
const FONT_SIZE: f32 = 14.0;

type Cell = (usize, usize);

/// An undoable change. Undoing one produces its inverse, which goes on the redo stack.
enum Op {
    Cell {
        r: usize,
        c: usize,
        value: String,
    },
    Grid {
        cells: Vec<Vec<String>>,
        widths: Vec<f32>,
        sel: Cell,
        anchor: Cell,
    },
}

struct Editor {
    buf: String,
    /// First frame: grab focus and place the cursor.
    fresh: bool,
    /// Put the cursor at the start of the text (Vim `I`) instead of the end.
    cursor_at_start: bool,
    /// Highlighted dropdown entry, and the text it was picked for (typing
    /// more clears the highlight).
    pick: Option<usize>,
    pick_for: String,
}

struct SearchPrompt {
    buf: String,
    forward: bool,
    /// Where the cursor was when `/` was pressed; Esc goes back here.
    origin: (Cell, Cell),
    /// The query incremental search last jumped for.
    applied: String,
    fresh: bool,
}

/// Does `cell` contain `query`? Case-insensitive unless the query has a
/// capital letter (Vim's smartcase). `query_lower` is `query` lowercased.
fn cell_matches(cell: &str, query: &str, query_lower: &str) -> bool {
    if query.is_empty() {
        false
    } else if query.chars().any(char::is_uppercase) {
        cell.contains(query)
    } else {
        cell.to_lowercase().contains(query_lower)
    }
}

/// Vim leader key, as in most Neovim setups: Space.
const LEADER: char = ' ';

/// Vim visual mode.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Visual {
    Off,
    /// `v`: a rectangle of cells.
    Cells,
    /// `V`: whole rows.
    Rows,
}

/// What Vim's `y`/`d`/`x` put in the register, for `p` to paste back.
enum Register {
    Cell(String),
    Rows(Vec<Vec<String>>),
    /// A rectangle of cells from visual-mode `y`/`d`.
    Block(Vec<Vec<String>>),
    /// Whole columns (top to bottom, header included) from `dc`/`yc`, with
    /// their widths so a moved column keeps its size.
    Cols {
        cols: Vec<Vec<String>>,
        widths: Vec<f32>,
    },
}

/// Something that would throw away unsaved changes, waiting for the user to confirm.
enum Pending {
    Quit,
    CloseTab(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Cells,
    Rows,
}

/// Where the pointer is over the grid.
struct Hit {
    r: usize,
    c: usize,
    gutter: bool,
}

pub struct App {
    sheet: Sheet,
    path: Option<PathBuf>,
    dirty: bool,
    widths: Vec<f32>,
    needs_autofit: bool,
    /// The cursor cell (row, col); row 0 is the header.
    sel: Cell,
    /// The other corner of the selected range. Equal to `sel` for a single cell.
    anchor: Cell,
    dragging: Option<Drag>,
    editing: Option<Editor>,
    undo: Vec<Op>,
    redo: Vec<Op>,
    scroll_to_sel: bool,
    flash: Option<(String, f64, bool)>,
    /// Vim: first key of a two-key command (`g`, `d`, `y`) waiting for its second.
    vim_pending: Option<char>,
    visual: Visual,
    /// Space is physically held down this frame (hold-Space leader use).
    space_down: bool,
    /// A leader command ran while Space was held; releasing Space ends it.
    leader_used: bool,
    /// Vim: count typed before a command, e.g. the 5 in `5j`. 0 = none.
    vim_count: usize,
    register: Option<Register>,
    /// Text a Vim command wants on the system clipboard (needs the egui context).
    clipboard_out: Option<String>,
    /// Cells just yanked, flashed briefly: (top, left, bottom, right, start time).
    yank_flash: Option<(usize, usize, usize, usize, f64)>,
    /// The `/` or `?` command line, while it's open.
    search: Option<SearchPrompt>,
    /// Last confirmed search, for `n` / `N`.
    last_search: Option<(String, bool)>,
    /// Highlight matches of the last search (cleared with Esc, like `:noh`).
    hl_search: bool,
    pending: Option<Pending>,
    allow_close: bool,
    last_title: String,
    /// Every open sheet. `tabs[active]` is a placeholder: the active sheet's
    /// state lives in the fields above (see `workbook.rs`).
    tabs: Vec<Doc>,
    active: usize,
    /// Folder opened as a workbook, where new sheets go.
    folder: Option<PathBuf>,
    /// The "new sheet" name prompt, while it's open.
    naming: Option<NamePrompt>,
    /// When the last edit happened, for autosave.
    last_edit: Option<std::time::Instant>,
    /// Column rules from `vibe-sheet.toml`.
    rules: rules::Store,
    /// Where the edit dropdown was drawn, so clicking it doesn't end the edit.
    dropdown_rect: Option<Rect>,
    /// The last link opened (handy for tests; the browser does the rest).
    last_opened: Option<String>,
    /// How far the grid is scrolled down (for tests).
    scroll_top: f32,
    view_height: f32,
    /// `zz` / `zt` / `zb`: where to put the cursor row on the next draw.
    scroll_align: Option<Align>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: Vec<PathBuf>) -> Self {
        t::apply(&cc.egui_ctx);
        crate::fonts::install(&cc.egui_ctx);
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(6.0, 6.0);
            style.spacing.button_padding = vec2(10.0, 4.0);
            for (ts, font) in style.text_styles.iter_mut() {
                if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                    font.size = FONT_SIZE;
                }
            }
        });

        let mut app = Self::blank();
        // Files and/or folders; a folder opens every CSV in it as a tab.
        // A path that doesn't exist yet starts a blank sheet that saves there.
        app.open_args(paths);
        app
    }

    fn blank() -> Self {
        Self {
            sheet: Sheet::new_blank(),
            path: None,
            dirty: false,
            widths: Vec::new(),
            needs_autofit: true,
            sel: (1, 0),
            anchor: (1, 0),
            dragging: None,
            editing: None,
            undo: Vec::new(),
            redo: Vec::new(),
            scroll_to_sel: false,
            flash: None,
            vim_pending: None,
            visual: Visual::Off,
            space_down: false,
            leader_used: false,
            vim_count: 0,
            register: None,
            clipboard_out: None,
            yank_flash: None,
            search: None,
            last_search: None,
            hl_search: false,
            pending: None,
            allow_close: false,
            last_title: String::new(),
            tabs: vec![Doc::new(Sheet::new_blank(), None)],
            active: 0,
            folder: None,
            naming: None,
            last_edit: None,
            rules: rules::Store::default(),
            dropdown_rect: None,
            last_opened: None,
            scroll_top: 0.0,
            view_height: 0.0,
            scroll_align: None,
        }
    }

    // ---------------------------------------------------------------- files

    fn save(&mut self, save_as: bool) -> bool {
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv", "tsv"])
                    .set_file_name(self.file_name());
                if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
                    dialog = dialog.set_directory(dir);
                }
                let started = std::time::Instant::now();
                match dialog.save_file() {
                    Some(p) => p,
                    None => {
                        self.check_dialog_opened(started);
                        return false;
                    }
                }
            }
        };
        match self.sheet.save(&path) {
            Ok(()) => {
                self.flash(format!("Saved {}", path.display()), true);
                self.path = Some(path);
                self.dirty = false;
                true
            }
            Err(e) => {
                self.flash(format!("Save failed: {e}"), false);
                false
            }
        }
    }

    fn pick_file() -> Option<PathBuf> {
        rfd::FileDialog::new()
            .add_filter("CSV", &["csv", "tsv"])
            .add_filter("All files", &["*"])
            .pick_file()
    }

    /// Ctrl+O: pick a file and open it as a tab.
    fn open_dialog(&mut self) {
        self.commit_edit();
        let started = std::time::Instant::now();
        match Self::pick_file() {
            Some(p) => self.open_path(p),
            None => self.check_dialog_opened(started),
        }
    }

    /// A file dialog that "cancels" within a blink never actually appeared:
    /// the desktop has no file chooser (xdg-desktop-portal FileChooser).
    /// Say so instead of silently doing nothing.
    fn check_dialog_opened(&mut self, started: std::time::Instant) {
        if started.elapsed() < std::time::Duration::from_millis(250) {
            self.flash(
                "No file dialog available (desktop portal has no file chooser). \
                 Open files from the command line, or use Space t for a new sheet"
                    .into(),
                false,
            );
        }
    }

    fn file_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map_or_else(
            || "untitled.csv".into(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    fn flash(&mut self, msg: String, ok: bool) {
        self.flash = Some((msg, f64::NAN, ok)); // timestamp filled in on next frame
    }

    // ---------------------------------------------------------------- selection

    /// Selected range as (top, left, bottom, right), inclusive.
    fn range(&self) -> (usize, usize, usize, usize) {
        let (r0, r1) = (self.sel.0.min(self.anchor.0), self.sel.0.max(self.anchor.0));
        if self.visual == Visual::Rows {
            // `V` always covers whole rows.
            return (r0, 0, r1, self.sheet.cols() - 1);
        }
        (
            r0,
            self.sel.1.min(self.anchor.1),
            r1,
            self.sel.1.max(self.anchor.1),
        )
    }

    fn is_multi(&self) -> bool {
        let (r0, c0, r1, c1) = self.range();
        r0 != r1 || c0 != c1
    }

    /// Select a single cell (leaving visual mode).
    fn select(&mut self, cell: Cell) {
        self.sel = cell;
        self.anchor = cell;
        self.visual = Visual::Off;
        self.scroll_to_sel = true;
    }

    fn enter_visual(&mut self, mode: Visual) {
        if self.visual == Visual::Off {
            self.anchor = self.sel;
        }
        self.visual = mode;
    }

    /// Space was let go. If it was held for leader commands, leader mode ends;
    /// if it was just tapped, the leader keeps waiting for its next key.
    fn leader_released(&mut self) {
        if std::mem::take(&mut self.leader_used) && self.vim_pending == Some(LEADER) {
            self.vim_pending = None;
        }
    }

    /// Leave visual mode with the cursor on `cell`.
    fn exit_visual(&mut self, cell: Cell) {
        self.select(cell);
    }

    /// Mouse drags and Shift+arrows make a selection; treat that as visual
    /// mode so `y`/`d` work on it too.
    fn sync_visual(&mut self) {
        if self.visual == Visual::Off && self.sel != self.anchor {
            self.visual = Visual::Cells;
        }
    }

    fn select_range(&mut self, anchor: Cell, sel: Cell) {
        self.anchor = anchor;
        self.sel = sel;
        self.scroll_to_sel = true;
    }

    fn clamp_sel(&mut self) {
        let max = (self.sheet.rows() - 1, self.sheet.cols() - 1);
        self.sel = (self.sel.0.min(max.0), self.sel.1.min(max.1));
        self.anchor = (self.anchor.0.min(max.0), self.anchor.1.min(max.1));
    }

    fn move_sel(&mut self, dr: isize, dc: isize, extend: bool) {
        let r = (self.sel.0 as isize + dr).clamp(0, self.sheet.rows() as isize - 1);
        let c = (self.sel.1 as isize + dc).clamp(0, self.sheet.cols() as isize - 1);
        self.sel = (r as usize, c as usize);
        if !extend {
            self.anchor = self.sel;
        }
        self.scroll_to_sel = true;
    }

    /// Keep one width per column, even for a sheet that hasn't been drawn yet
    /// (its real widths are measured when it is), so column edits never index
    /// past the end.
    fn sync_widths(&mut self) {
        if self.widths.len() != self.sheet.cols() {
            self.widths.resize(self.sheet.cols(), 140.0);
        }
    }

    /// `gx` / Ctrl+click: open the first link in the cursor's cell in the
    /// default browser.
    fn open_link_in_cell(&mut self) {
        let text = self.sheet.get(self.sel.0, self.sel.1);
        let Some(url) = first_link(text).map(str::to_owned) else {
            self.flash("No link in this cell".into(), false);
            return;
        };
        self.flash(format!("Opening {url}"), true);
        self.last_opened = Some(url.clone());
        #[cfg(not(test))]
        open_in_browser(url);
    }

    /// A Vim normal-mode keystroke. Unknown keys do nothing, so stray typing
    /// never edits a cell.
    fn vim_command(&mut self, ch: char) {
        self.sync_widths();
        // Leader (Space) commands. Space+1…9: jump to that column, keeping the row.
        if self.vim_pending == Some(LEADER) {
            if ch == LEADER {
                // Key repeat from holding Space: still waiting.
                return;
            }
            self.vim_count = 0;
            if ch == 't' {
                // Space t: new sheet (asks for its name).
                self.vim_pending = None;
                self.open_name_prompt();
                return;
            }
            if ch == 's' || ch == 'S' {
                // Space s / Space S: sort rows by this column, ascending / descending.
                self.vim_pending = None;
                let c = self.sel.1;
                self.sort(c, ch == 's');
                let arrow = if ch == 's' { "↑" } else { "↓" };
                self.flash(
                    format!("Sorted by {} {arrow} (u to undo)", self.column_title(c)),
                    true,
                );
                return;
            }
            if let Some(d) = ch.to_digit(10).filter(|&d| d >= 1) {
                let col = (d as usize - 1).min(self.sheet.cols() - 1);
                let ext = self.visual != Visual::Off;
                self.move_sel(0, col as isize - self.sel.1 as isize, ext);
                if self.space_down {
                    // Space is held: stay in leader mode for more digits.
                    self.leader_used = true;
                    return;
                }
            }
            self.vim_pending = None;
            return;
        }
        if ch == LEADER {
            self.vim_pending = Some(LEADER);
            return;
        }

        // Counts: `5j`, `3dd`. A leading 0 is the "first column" command instead.
        if let Some(d) = ch.to_digit(10)
            && (d != 0 || self.vim_count > 0)
        {
            self.vim_count = (self.vim_count * 10 + d as usize).min(99_999);
            return;
        }
        let explicit_count = self.vim_count;
        let n = std::mem::take(&mut self.vim_count).max(1);
        let pending = self.vim_pending.take();
        let (rows, cols) = (self.sheet.rows() as isize, self.sheet.cols() as isize);
        let (r, c) = (self.sel.0 as isize, self.sel.1 as isize);
        let ni = n as isize;
        // In visual mode, motions extend the selection instead of moving it.
        let ext = self.visual != Visual::Off;

        if ext && pending.is_none() {
            match ch {
                'v' | 'V' => {
                    let mode = if ch == 'v' {
                        Visual::Cells
                    } else {
                        Visual::Rows
                    };
                    if self.visual == mode {
                        self.exit_visual(self.sel);
                    } else {
                        self.visual = mode;
                    }
                    return;
                }
                'y' => return self.visual_yank(),
                'd' | 'x' => return self.visual_delete(),
                'o' => {
                    // Jump to the other corner of the selection.
                    std::mem::swap(&mut self.sel, &mut self.anchor);
                    self.scroll_to_sel = true;
                    return;
                }
                // Only motions and search work in visual mode.
                'h' | 'j' | 'k' | 'l' | 'g' | 'z' | 'G' | '0' | '^' | '$' | 'n' | 'N' | '/'
                | '?' => {}
                _ => return,
            }
        }

        match (pending, ch) {
            (Some('g'), 'g') => {
                // gg: first line (the header), or line N with a count.
                let target = if explicit_count > 0 { n as isize } else { 0 };
                self.move_sel(target - r, 0, ext);
            }
            (Some('g'), 'x') => self.open_link_in_cell(), // gx: open the link here
            (Some('z'), 'z') => self.scroll_align = Some(Align::Center),
            (Some('z'), 't') => self.scroll_align = Some(Align::Min),
            (Some('z'), 'b') => self.scroll_align = Some(Align::Max),
            (Some('g'), 't') if explicit_count > 0 => self.switch_tab(n - 1), // 3gt: tab 3
            (Some('g'), 't') => self.cycle_tab(true),
            (Some('g'), 'T') => {
                for _ in 0..n {
                    self.cycle_tab(false);
                }
            }
            (Some('d'), 'd') => self.vim_delete_rows(n),
            (Some('y'), 'y') => self.vim_yank_rows(n),
            (Some('d'), 'c') => self.vim_delete_cols(n),
            (Some('y'), 'c') => self.vim_yank_cols(n),
            (Some('y'), 'l') => {
                // yl: yank just this cell (also to the system clipboard).
                let (r, c) = self.sel;
                let value = self.sheet.get(r, c).to_owned();
                self.clipboard_out = Some(value.clone());
                self.register = Some(Register::Cell(value));
                self.yank_flash = Some((r, c, r, c, f64::NAN));
                self.flash("Yanked cell".into(), true);
            }
            // Any other pending combination is cancelled by this key.
            (Some(_), _) => {}

            (None, 'g' | 'd' | 'y' | 'z') => {
                self.vim_pending = Some(ch);
                self.vim_count = explicit_count; // keep the count for `3dd`
            }
            (None, 'h') => self.move_sel(0, -ni, ext),
            (None, 'j') => self.move_sel(ni, 0, ext),
            (None, 'k') => self.move_sel(-ni, 0, ext),
            (None, 'l') => self.move_sel(0, ni, ext),
            (None, 'G') => {
                // G: last line, or line N with a count.
                let target = if explicit_count > 0 { n as isize } else { rows };
                self.move_sel(target - r, 0, ext);
            }
            (None, '0' | '^') => self.move_sel(0, -c, ext),
            (None, '$') => self.move_sel(0, cols, ext),
            (None, 'i' | 'A') => self.start_edit(None),
            (None, 'a') => {
                // Like `o` for rows: open a new column to the right and start
                // by naming it (editing its header).
                let at = self.sel.1 + 1;
                self.insert_col(at);
                self.select((0, at));
                self.start_edit(None);
            }
            (None, 'I') => {
                self.start_edit(None);
                if let Some(ed) = &mut self.editing {
                    ed.cursor_at_start = true;
                }
            }
            (None, 'o') => {
                self.insert_row(self.sel.0 + 1);
                self.start_edit(None);
            }
            (None, 'O') => {
                self.insert_row(self.sel.0);
                self.start_edit(None);
            }
            (None, 'x') => {
                if self.is_multi() {
                    self.clear_range();
                } else {
                    let (r, c) = self.sel;
                    let old = self.sheet.get(r, c).to_owned();
                    self.register = Some(Register::Cell(old));
                    self.yank_flash = Some((r, c, r, c, f64::NAN));
                    self.set_cell(r, c, String::new());
                }
            }
            (None, '/' | '?') => {
                self.search = Some(SearchPrompt {
                    buf: String::new(),
                    forward: ch == '/',
                    origin: (self.sel, self.anchor),
                    applied: String::new(),
                    fresh: true,
                });
            }
            (None, 'n' | 'N') => {
                if let Some((query, forward)) = self.last_search.clone() {
                    let forward = forward == (ch == 'n');
                    self.hl_search = true;
                    let (anchor, visual) = (self.anchor, self.visual);
                    for _ in 0..n {
                        if !self.jump_to_match(&query, forward, self.sel, true) {
                            break;
                        }
                    }
                    if ext {
                        // In visual mode the jump extends the selection.
                        (self.anchor, self.visual) = (anchor, visual);
                    }
                }
            }
            (None, 'v') => self.enter_visual(Visual::Cells),
            (None, 'V') => self.enter_visual(Visual::Rows),
            (None, 'p') => self.vim_put(true),
            (None, 'P') => self.vim_put(false),
            (None, 'u') => {
                for _ in 0..n {
                    self.undo();
                }
            }
            _ => {}
        }
    }

    /// Find the next cell matching `query`, reading the sheet row by row
    /// (header included) and wrapping around. Returns the cell and whether
    /// it wrapped past the end (or start, going backwards).
    fn find_match(&self, query: &str, forward: bool, from: Cell) -> Option<(Cell, bool)> {
        let cols = self.sheet.cols();
        let total = self.sheet.rows() * cols;
        let lower = query.to_lowercase();
        let start = from.0 * cols + from.1;
        for k in 1..=total {
            let idx = if forward {
                (start + k) % total
            } else {
                (start + total - k) % total
            };
            let (r, c) = (idx / cols, idx % cols);
            if cell_matches(self.sheet.get(r, c), query, &lower) {
                let wrapped = if forward { idx <= start } else { idx >= start };
                return Some(((r, c), wrapped));
            }
        }
        None
    }

    /// Move to the next match. With `report`, says when the search wrapped
    /// or found nothing, like Vim's messages. Returns whether it moved.
    fn jump_to_match(&mut self, query: &str, forward: bool, from: Cell, report: bool) -> bool {
        match self.find_match(query, forward, from) {
            Some((cell, wrapped)) => {
                self.select(cell);
                if report && wrapped {
                    let msg = if forward {
                        "search hit BOTTOM, continuing at TOP"
                    } else {
                        "search hit TOP, continuing at BOTTOM"
                    };
                    self.flash(msg.into(), false);
                }
                true
            }
            None => {
                if report {
                    self.flash(format!("Pattern not found: {query}"), false);
                }
                false
            }
        }
    }

    /// Keys while the `/` command line is open. Typed text goes to its text box.
    fn handle_search_keys(&mut self, ctx: &egui::Context) {
        let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::Escape) {
            self.cancel_search();
        } else if key(Key::Enter) {
            self.confirm_search();
        }
    }

    /// Esc on the command line: back to where the search started.
    fn cancel_search(&mut self) {
        if let Some(s) = self.search.take() {
            (self.sel, self.anchor) = s.origin;
            self.scroll_to_sel = true;
        }
    }

    /// Enter on the command line: jump to the match and remember the search.
    fn confirm_search(&mut self) {
        let Some(s) = self.search.take() else { return };
        // Like Vim: an empty search repeats the last one.
        let query = if s.buf.is_empty() {
            match &self.last_search {
                Some((q, _)) => q.clone(),
                None => return,
            }
        } else {
            s.buf
        };
        self.last_search = Some((query.clone(), s.forward));
        self.hl_search = true;
        (self.sel, self.anchor) = s.origin;
        self.jump_to_match(&query, s.forward, s.origin.0, true);
    }

    /// Incremental search: as the query changes, jump to the first match from
    /// where the search started (or back to the start if nothing matches).
    fn update_incsearch(&mut self) {
        let Some(s) = &mut self.search else { return };
        if s.buf == s.applied {
            return;
        }
        s.applied = s.buf.clone();
        let (query, forward, origin) = (s.buf.clone(), s.forward, s.origin);
        if !self.jump_to_match(&query, forward, origin.0, false) {
            (self.sel, self.anchor) = origin;
            self.scroll_to_sel = true;
        }
    }

    /// `yy`: copy `n` rows into the register (and the system clipboard).
    fn vim_yank_rows(&mut self, n: usize) {
        let r0 = self.sel.0;
        let r1 = (r0 + n).min(self.sheet.rows());
        let rows: Vec<_> = (r0..r1).map(|r| self.sheet.row(r)).collect();
        let tsv = rows
            .iter()
            .map(|row| row.join("\t").replace(['\n', '\r'], " "))
            .collect::<Vec<_>>()
            .join("\n");
        self.clipboard_out = Some(tsv);
        let count = rows.len();
        if count > 0 {
            let last_col = self.sheet.cols() - 1;
            self.yank_flash = Some((r0, 0, r1 - 1, last_col, f64::NAN));
        }
        self.register = Some(Register::Rows(rows));
        self.flash(
            format!("Yanked {count} row{}", if count == 1 { "" } else { "s" }),
            true,
        );
    }

    /// Columns `sel.1 .. sel.1+n` (clamped) as a register, top to bottom.
    fn cols_register(&self, n: usize) -> (usize, usize, Register) {
        let c0 = self.sel.1;
        let c1 = (c0 + n).min(self.sheet.cols());
        let cols = (c0..c1)
            .map(|c| {
                (0..self.sheet.rows())
                    .map(|r| self.sheet.get(r, c).to_owned())
                    .collect()
            })
            .collect();
        let widths = self.widths[c0..c1].to_vec();
        (c0, c1, Register::Cols { cols, widths })
    }

    /// `yc`: copy `n` columns into the register (and the clipboard as TSV).
    fn vim_yank_cols(&mut self, n: usize) {
        let (c0, c1, reg) = self.cols_register(n);
        let last_row = self.sheet.rows() - 1;
        let tsv = (0..=last_row)
            .map(|r| {
                (c0..c1)
                    .map(|c| self.sheet.get(r, c).replace(['\t', '\n', '\r'], " "))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.clipboard_out = Some(tsv);
        self.register = Some(reg);
        self.yank_flash = Some((0, c0, last_row, c1 - 1, f64::NAN));
        let count = c1 - c0;
        self.flash(
            format!("Yanked {count} column{}", if count == 1 { "" } else { "s" }),
            true,
        );
    }

    /// `dc`: delete `n` columns, keeping them in the register for `p`.
    fn vim_delete_cols(&mut self, n: usize) {
        let (c0, c1, reg) = self.cols_register(n);
        if c1 - c0 >= self.sheet.cols() {
            self.flash("Can't delete every column".into(), false);
            return;
        }
        self.register = Some(reg);
        self.checkpoint();
        for c in (c0..c1).rev() {
            self.sheet.remove_col(c);
            self.widths.remove(c);
        }
        self.select((self.sel.0, c0));
        self.clamp_sel();
    }

    /// `dd`: delete `n` rows, keeping them in the register for `p`.
    fn vim_delete_rows(&mut self, n: usize) {
        if self.sel.0 == 0 {
            self.flash("The header row can't be deleted".into(), false);
            return;
        }
        let r0 = self.sel.0;
        let r1 = (r0 + n).min(self.sheet.rows());
        self.register = Some(Register::Rows(
            (r0..r1).map(|r| self.sheet.row(r)).collect(),
        ));
        self.checkpoint();
        for r in (r0..r1).rev() {
            self.sheet.remove_row(r);
        }
        self.select((r0, self.sel.1));
        self.clamp_sel();
    }

    /// Visual `y`: copy the selection, then back to normal mode at its top-left.
    fn visual_yank(&mut self) {
        let (r0, c0, r1, c1) = self.range();
        self.clipboard_out = Some(self.range_as_tsv());
        self.yank_flash = Some((r0, c0, r1, c1, f64::NAN));
        let rows: Vec<Vec<String>> = (r0..=r1)
            .map(|r| (c0..=c1).map(|c| self.sheet.get(r, c).to_owned()).collect())
            .collect();
        let n = rows.len();
        let msg = if self.visual == Visual::Rows {
            self.register = Some(Register::Rows(rows));
            format!("Yanked {n} row{}", if n == 1 { "" } else { "s" })
        } else {
            let cells = n * (c1 - c0 + 1);
            self.register = Some(Register::Block(rows));
            format!("Yanked {cells} cell{}", if cells == 1 { "" } else { "s" })
        };
        self.flash(msg, true);
        self.exit_visual((r0, c0));
    }

    /// Visual `d`/`x`: `v` clears the cells, `V` deletes the rows. Either way
    /// the contents go in the register for `p`.
    fn visual_delete(&mut self) {
        let (r0, c0, r1, c1) = self.range();
        if self.visual == Visual::Rows {
            if r1 == 0 {
                self.flash("The header row can't be deleted".into(), false);
                return;
            }
            let r0 = r0.max(1);
            self.register = Some(Register::Rows(
                (r0..=r1).map(|r| self.sheet.row(r)).collect(),
            ));
            self.checkpoint();
            for r in (r0..=r1).rev() {
                self.sheet.remove_row(r);
            }
            self.exit_visual((r0, self.sel.1));
            self.clamp_sel();
        } else {
            self.register = Some(Register::Block(
                (r0..=r1)
                    .map(|r| (c0..=c1).map(|c| self.sheet.get(r, c).to_owned()).collect())
                    .collect(),
            ));
            self.clear_range();
            self.exit_visual((r0, c0));
        }
    }

    /// `p` / `P`: paste rows below / above, a block at the cursor, or a
    /// cell's value into this cell.
    fn vim_put(&mut self, below: bool) {
        match &self.register {
            None => {}
            Some(Register::Cols { cols, widths }) => {
                let (cols, widths) = (cols.clone(), widths.clone());
                let at = if below { self.sel.1 + 1 } else { self.sel.1 };
                self.checkpoint();
                for (i, (col, width)) in cols.into_iter().zip(widths).enumerate() {
                    self.sheet.insert_col(at + i);
                    self.widths.insert((at + i).min(self.widths.len()), width);
                    for (r, value) in col.into_iter().enumerate() {
                        self.sheet.ensure(r, at + i);
                        self.sheet.set(r, at + i, value);
                    }
                }
                self.select((self.sel.0, at));
            }
            Some(Register::Block(block)) => {
                let block = block.clone();
                let (r0, c0) = self.sel;
                self.checkpoint();
                for (dr, row) in block.iter().enumerate() {
                    for (dc, value) in row.iter().enumerate() {
                        self.sheet.ensure(r0 + dr, c0 + dc);
                        self.sheet.set(r0 + dr, c0 + dc, value.clone());
                    }
                }
                self.widths.resize(self.sheet.cols(), 140.0);
            }
            Some(Register::Cell(value)) => {
                let value = value.clone();
                self.set_cell(self.sel.0, self.sel.1, value);
            }
            Some(Register::Rows(rows)) => {
                let rows = rows.clone();
                let at = if below { self.sel.0 + 1 } else { self.sel.0 }.max(1);
                self.checkpoint();
                for (i, row) in rows.into_iter().enumerate() {
                    self.sheet.insert_row_with(at + i, row);
                }
                self.select((at, self.sel.1));
            }
        }
    }

    fn range_as_tsv(&self) -> String {
        let (r0, c0, r1, c1) = self.range();
        let mut out = String::new();
        for r in r0..=r1 {
            for c in c0..=c1 {
                if c > c0 {
                    out.push('\t');
                }
                // Tabs/newlines inside a cell would break the TSV shape.
                out.push_str(&self.sheet.get(r, c).replace(['\t', '\n', '\r'], " "));
            }
            if r < r1 {
                out.push('\n');
            }
        }
        out
    }

    // ---------------------------------------------------------------- edits

    fn set_cell(&mut self, r: usize, c: usize, value: String) {
        if self.sheet.get(r, c) == value {
            return;
        }
        let old = self.sheet.set(r, c, value);
        self.push_undo(Op::Cell { r, c, value: old });
    }

    /// Call *before* a multi-cell or structural change so it can be undone.
    fn checkpoint(&mut self) {
        let op = Op::Grid {
            cells: self.sheet.snapshot(),
            widths: self.widths.clone(),
            sel: self.sel,
            anchor: self.anchor,
        };
        self.push_undo(op);
    }

    fn push_undo(&mut self, op: Op) {
        self.undo.push(op);
        if self.undo.len() > 500 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.last_edit = Some(std::time::Instant::now());
    }

    fn apply(&mut self, op: Op) -> Op {
        match op {
            Op::Cell { r, c, value } => {
                self.sheet.ensure(r, c);
                let old = self.sheet.set(r, c, value);
                self.select((r, c));
                Op::Cell { r, c, value: old }
            }
            Op::Grid {
                cells,
                widths,
                sel,
                anchor,
            } => {
                let inverse = Op::Grid {
                    cells: self.sheet.snapshot(),
                    widths: self.widths.clone(),
                    sel: self.sel,
                    anchor: self.anchor,
                };
                self.sheet.restore(cells);
                self.widths = widths;
                self.select_range(anchor, sel);
                inverse
            }
        }
    }

    fn undo(&mut self) {
        if let Some(op) = self.undo.pop() {
            let inv = self.apply(op);
            self.redo.push(inv);
            self.after_history_move();
        }
    }

    fn redo(&mut self) {
        if let Some(op) = self.redo.pop() {
            let inv = self.apply(op);
            self.undo.push(inv);
            self.after_history_move();
        }
    }

    fn after_history_move(&mut self) {
        self.dirty = true;
        self.last_edit = Some(std::time::Instant::now());
        self.widths.resize(self.sheet.cols(), 120.0);
        self.clamp_sel();
        self.scroll_to_sel = true;
    }

    fn clear_range(&mut self) {
        if !self.is_multi() {
            self.set_cell(self.sel.0, self.sel.1, String::new());
            return;
        }
        self.checkpoint();
        let (r0, c0, r1, c1) = self.range();
        for r in r0..=r1 {
            for c in c0..=c1 {
                self.sheet.set(r, c, String::new());
            }
        }
    }

    fn insert_row(&mut self, at: usize) {
        self.checkpoint();
        let at = at.max(1);
        self.sheet.insert_row(at);
        self.select((at, self.sel.1));
    }

    /// Delete every row in the selection (never the header).
    fn delete_rows(&mut self) {
        let (r0, _, r1, _) = self.range();
        if r1 == 0 {
            self.flash("The header row can't be deleted".into(), false);
            return;
        }
        self.checkpoint();
        let r0 = r0.max(1);
        for r in (r0..=r1).rev() {
            self.sheet.remove_row(r);
        }
        self.select((r0, self.sel.1));
        self.clamp_sel();
    }

    fn insert_col(&mut self, at: usize) {
        self.checkpoint();
        self.sheet.insert_col(at);
        let at = at.min(self.widths.len());
        self.widths.insert(at, 140.0);
        self.select((self.sel.0, at));
    }

    /// Delete every column in the selection (at least one must remain).
    fn delete_cols(&mut self) {
        let (_, c0, _, c1) = self.range();
        if c1 - c0 + 1 >= self.sheet.cols() {
            self.flash("Can't delete every column".into(), false);
            return;
        }
        self.checkpoint();
        for c in (c0..=c1).rev() {
            self.sheet.remove_col(c);
            self.widths.remove(c);
        }
        self.select((self.sel.0, c0));
        self.clamp_sel();
    }

    fn sort(&mut self, c: usize, ascending: bool) {
        let order = self
            .column_rule(c)
            .and_then(|r| r.one_of().map(<[String]>::to_vec));
        self.checkpoint();
        self.sheet.sort_by_col(c, ascending, order.as_deref());
    }

    /// Paste clipboard text. Tab/newline separated text (e.g. copied from
    /// another spreadsheet) fills a block starting at the top-left of the
    /// selection; a single value pasted over a range fills the whole range.
    fn paste(&mut self, text: &str) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let (r0, c0, r1, c1) = self.range();

        if !text.contains('\t') && !text.contains('\n') {
            if self.is_multi() {
                self.checkpoint();
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        self.sheet.set(r, c, text.to_owned());
                    }
                }
            } else {
                self.set_cell(r0, c0, text.to_owned());
            }
            return;
        }

        self.checkpoint();
        let (mut last_r, mut last_c) = (r0, c0);
        for (dr, line) in text.lines().enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            for (dc, value) in line.split('\t').enumerate() {
                self.sheet.ensure(r0 + dr, c0 + dc);
                self.sheet.set(r0 + dr, c0 + dc, value.to_owned());
                last_r = last_r.max(r0 + dr);
                last_c = last_c.max(c0 + dc);
            }
        }
        self.widths.resize(self.sheet.cols(), 140.0);
        self.select_range((last_r, last_c), (r0, c0));
    }

    // ---------------------------------------------------------------- editing

    fn start_edit(&mut self, initial: Option<String>) {
        self.visual = Visual::Off;
        self.anchor = self.sel;
        let buf = initial.unwrap_or_else(|| self.sheet.get(self.sel.0, self.sel.1).to_owned());
        self.editing = Some(Editor {
            buf,
            fresh: true,
            cursor_at_start: false,
            pick: None,
            pick_for: String::new(),
        });
    }

    /// Close the editor and keep what was typed. Used when the edit ends
    /// implicitly (clicking elsewhere, switching tabs…): a value that breaks
    /// the column's rules is still kept, never thrown away, and the cell gets
    /// a red underline until it's fixed.
    fn commit_edit(&mut self) {
        let Some(ed) = self.editing.take() else {
            return;
        };
        let (r, c) = self.sel;
        let value = match self.column_rule(c).filter(|_| r > 0) {
            Some(rule) => match rule.check(&ed.buf) {
                Ok(v) => v,
                Err(why) => {
                    self.flash(format!("Kept, but {} {why}", self.column_title(c)), false);
                    ed.buf
                }
            },
            None => ed.buf,
        };
        self.set_cell(r, c, value);
    }

    /// Enter / Tab / Esc: take the highlighted dropdown entry (with
    /// `take_pick`), then check the value against the column's rules. If it's
    /// not allowed, say why and keep the editor open. Returns whether the edit
    /// was committed.
    fn try_commit_edit(&mut self, take_pick: bool) -> bool {
        if take_pick
            && let Some(choice) = self.picked_completion()
            && let Some(ed) = &mut self.editing
        {
            ed.buf = choice;
        }
        let Some(ed) = &self.editing else {
            return true;
        };
        let (r, c) = self.sel;
        if r > 0
            && let Some(rule) = self.column_rule(c)
            && let Err(why) = rule.check(&ed.buf)
        {
            self.flash(format!("{} {why}", self.column_title(c)), false);
            return false;
        }
        self.commit_edit();
        true
    }

    /// A column's header, or its letter if the header is empty.
    fn column_title(&self, c: usize) -> String {
        match self.sheet.get(0, c).trim() {
            "" => format!("Column {}", col_name(c)),
            h => h.to_owned(),
        }
    }

    /// Where this sheet's `vibe-sheet.toml` would be.
    fn rules_folder(&self) -> Option<PathBuf> {
        self.path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .or_else(|| self.folder.clone())
    }

    /// The rule for every column of the active sheet (by header).
    fn column_rules(&self) -> Vec<Option<rules::ColumnRule>> {
        let (Some(folder), Some(path)) = (self.rules_folder(), &self.path) else {
            return vec![None; self.sheet.cols()];
        };
        let sheet = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let headers = (0..self.sheet.cols()).map(|c| self.sheet.get(0, c));
        self.rules.for_columns(&folder, &sheet, headers)
    }

    fn column_rule(&self, c: usize) -> Option<rules::ColumnRule> {
        self.column_rules().into_iter().nth(c).flatten()
    }

    /// Dropdown entries for the cell being edited.
    fn current_completions(&self) -> Vec<String> {
        let Some(ed) = &self.editing else {
            return Vec::new();
        };
        let (r, c) = self.sel;
        if r == 0 {
            return Vec::new(); // no suggestions for header names
        }
        let rule = self.column_rule(c);
        let column = (1..self.sheet.rows())
            .filter(|&row| row != r)
            .map(|row| self.sheet.get(row, c));
        rules::completions(rule.as_ref(), column, &ed.buf)
    }

    /// The dropdown entry Enter/Tab would take: the highlighted one, or for a
    /// list column the best match for what's typed.
    fn picked_completion(&self) -> Option<String> {
        let ed = self.editing.as_ref()?;
        let options = self.current_completions();
        match ed.pick {
            Some(i) if ed.pick_for == ed.buf => options.get(i).cloned(),
            _ => {
                let list = self
                    .column_rule(self.sel.1)
                    .is_some_and(|r| r.one_of().is_some());
                (list && !ed.buf.trim().is_empty())
                    .then(|| options.into_iter().next())
                    .flatten()
            }
        }
    }

    /// Ctrl+n / Ctrl+p / arrows move the highlight in the dropdown. Runs
    /// before the global shortcuts so Ctrl+n isn't "new tab" mid-edit.
    fn dropdown_keys(&mut self, ctx: &egui::Context) {
        let options = self.current_completions();
        if options.is_empty() {
            return;
        }
        let ctrl = |k| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, k));
        let plain = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let down = ctrl(Key::N) || plain(Key::ArrowDown);
        let up = !down && (ctrl(Key::P) || plain(Key::ArrowUp));
        if !(down || up) {
            return;
        }
        let Some(ed) = &mut self.editing else { return };
        let n = options.len();
        let current = ed.pick.filter(|_| ed.pick_for == ed.buf);
        ed.pick = Some(match (current, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
        ed.pick_for = ed.buf.clone();
    }

    // ---------------------------------------------------------------- input

    fn handle_keys(&mut self, ctx: &egui::Context, page_rows: isize) {
        self.sync_widths();
        if self.editing.is_some() {
            self.dropdown_keys(ctx);
        }
        let sc = |m, k| KeyboardShortcut::new(m, k);
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));

        // File shortcuts work in every mode. Shift variants first: egui matches
        // shortcuts "logically", so Ctrl+S would also match Ctrl+Shift+S.
        if pressed(sc(cmd_shift, Key::S)) {
            self.commit_edit();
            self.save(true);
        } else if pressed(sc(cmd, Key::S)) {
            self.commit_edit();
            self.save(false);
        }
        if pressed(sc(cmd, Key::O)) {
            self.open_dialog();
        }
        if pressed(sc(cmd, Key::N)) {
            self.new_untitled_tab();
        }

        if self.search.is_some() {
            self.handle_search_keys(ctx);
            return;
        }

        if self.editing.is_some() {
            // These must be taken before the TextEdit sees them.
            let key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            let shift_key = |k| ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, k));
            // Enter/Tab/Esc first take a highlighted dropdown entry, then
            // check the value against the column's rules. If it's not
            // allowed, the editor stays open with a message.
            if key(Key::Escape) {
                // Like Vim: Esc keeps what you typed and returns to normal mode.
                self.try_commit_edit(false);
            } else if key(Key::Enter) {
                if self.try_commit_edit(true) {
                    if self.sel.0 + 1 == self.sheet.rows() {
                        // Enter on the last row grows the sheet: quick data entry.
                        self.insert_row(self.sel.0 + 1);
                    } else {
                        self.move_sel(1, 0, false);
                    }
                }
            } else if shift_key(Key::Enter) {
                if self.try_commit_edit(true) {
                    self.move_sel(-1, 0, false);
                }
            } else if shift_key(Key::Tab) {
                if self.try_commit_edit(true) {
                    self.move_sel(0, -1, false);
                }
            } else if key(Key::Tab) && self.try_commit_edit(true) {
                self.move_sel(0, 1, false);
            }
            return;
        }

        if pressed(sc(cmd_shift, Key::Z)) || pressed(sc(cmd, Key::Y)) {
            self.redo();
        } else if pressed(sc(cmd, Key::Z)) {
            self.undo();
        }
        if pressed(sc(cmd, Key::A)) {
            self.anchor = (self.sheet.rows() - 1, self.sheet.cols() - 1);
            self.sel = (0, 0);
        }
        if pressed(sc(cmd, Key::Enter)) {
            self.insert_row(self.sel.0 + 1);
        }
        if pressed(sc(cmd, Key::Delete)) {
            self.delete_rows();
        }

        let (rows, cols) = (self.sheet.rows() as isize, self.sheet.cols() as isize);
        self.space_down = ctx.input(|i| i.key_down(Key::Space));
        let events = ctx.input_mut(|i| std::mem::take(&mut i.events));
        let mut leftover = Vec::new();
        for ev in events {
            // Once a keystroke has opened the editor, the rest of this frame's
            // typing belongs to it.
            if let Some(ed) = &mut self.editing {
                match &ev {
                    egui::Event::Text(t) => ed.buf.push_str(t),
                    _ => leftover.push(ev),
                }
                continue;
            }
            if let Some(s) = &mut self.search {
                match &ev {
                    egui::Event::Text(t) => s.buf.push_str(t),
                    _ => leftover.push(ev),
                }
                continue;
            }
            match &ev {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let jump = modifiers.command;
                    let ext = modifiers.shift || self.visual != Visual::Off;
                    let (r, c) = (self.sel.0 as isize, self.sel.1 as isize);
                    match key {
                        Key::ArrowUp => self.move_sel(if jump { -r } else { -1 }, 0, ext),
                        Key::ArrowDown => self.move_sel(if jump { rows } else { 1 }, 0, ext),
                        Key::ArrowLeft => self.move_sel(0, if jump { -c } else { -1 }, ext),
                        Key::ArrowRight => self.move_sel(0, if jump { cols } else { 1 }, ext),
                        // Ctrl+Tab / Ctrl+PageDown: next sheet (and Shift / PageUp: previous).
                        Key::Tab if modifiers.ctrl => self.cycle_tab(!modifiers.shift),
                        Key::PageDown if modifiers.ctrl => self.cycle_tab(true),
                        Key::PageUp if modifiers.ctrl => self.cycle_tab(false),
                        Key::Tab if modifiers.shift => self.move_sel(0, -1, false),
                        Key::Tab => self.move_sel(0, 1, false),
                        Key::PageUp => self.move_sel(-page_rows, 0, ext),
                        Key::PageDown => self.move_sel(page_rows, 0, ext),
                        Key::Home if jump => self.move_sel(-r, -c, ext),
                        Key::End if jump => self.move_sel(rows, cols, ext),
                        Key::Home => self.move_sel(0, -c, ext),
                        Key::End => self.move_sel(0, cols, ext),
                        Key::Escape => {
                            self.anchor = self.sel;
                            self.vim_pending = None;
                            self.vim_count = 0;
                            self.hl_search = false; // like :noh
                            self.visual = Visual::Off;
                        }
                        // Vim-style half-page scrolling and redo.
                        Key::D if modifiers.ctrl => self.move_sel(page_rows / 2, 0, ext),
                        Key::U if modifiers.ctrl => self.move_sel(-page_rows / 2, 0, ext),
                        Key::R if modifiers.ctrl => self.redo(),
                        Key::Enter | Key::F2 => self.start_edit(None),
                        Key::Delete | Key::Backspace => self.clear_range(),
                        _ => leftover.push(ev),
                    }
                }
                // Normal mode: letters are Vim commands, not cell input.
                egui::Event::Text(t) => {
                    for ch in t.chars() {
                        if let Some(ed) = &mut self.editing {
                            // `i` opened the editor: the rest is typed text.
                            ed.buf.push(ch);
                        } else if let Some(s) = &mut self.search {
                            // `/` opened the command line: the rest is the query.
                            s.buf.push(ch);
                        } else {
                            self.vim_command(ch);
                        }
                    }
                }
                egui::Event::Copy => ctx.copy_text(self.range_as_tsv()),
                egui::Event::Cut => {
                    ctx.copy_text(self.range_as_tsv());
                    self.clear_range();
                }
                egui::Event::Paste(text) => self.paste(text),
                egui::Event::Key {
                    key: Key::Space,
                    pressed: false,
                    ..
                } => {
                    self.leader_released();
                    leftover.push(ev);
                }
                _ => leftover.push(ev),
            }
        }
        ctx.input_mut(|i| i.events = leftover);
        if let Some(text) = self.clipboard_out.take() {
            ctx.copy_text(text);
        }
    }

    // ---------------------------------------------------------------- ui

    fn autofit(&mut self, ctx: &egui::Context) {
        let font = FontId::proportional(FONT_SIZE);
        let sample = self.sheet.rows().min(2000);
        self.widths = (0..self.sheet.cols())
            .map(|c| self.measure_col(ctx, &font, c, sample))
            .collect();
        self.needs_autofit = false;
    }

    fn measure_col(&self, ctx: &egui::Context, font: &FontId, c: usize, sample: usize) -> f32 {
        let widest = ctx.fonts_mut(|f| {
            (0..sample)
                .map(|r| {
                    let text = self.sheet.get(r, c);
                    if text.is_empty() {
                        0.0
                    } else {
                        f.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                            .size()
                            .x
                    }
                })
                .fold(0.0, f32::max)
        });
        (widest + 2.0 * PAD_X + 14.0).clamp(MIN_COL_W + 32.0, 380.0)
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // Measure before `horizontal`, which would shrink the row to text height.
        let h = ui.available_height();
        ui.horizontal(|ui| {
            ui.set_min_height(h);
            // Flat, square, full-height buttons; a divider between groups.
            let clicked = |ui: &mut egui::Ui, text: &str, hint: &str, enabled: bool| {
                let font = FontId::proportional(FONT_SIZE);
                let color = if enabled { t::TEXT } else { t::DIM };
                let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
                let size = vec2(galley.size().x + 28.0, h);
                let sense = if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let (rect, resp) = ui.allocate_exact_size(size, sense);
                if enabled && resp.is_pointer_button_down_on() {
                    ui.painter().rect_filled(rect, 0.0, t::BLACK6);
                } else if enabled && resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, t::BLACK5);
                }
                let pos = rect.center() - galley.size() / 2.0;
                ui.painter().galley(pos, galley, color);
                resp.on_hover_text(hint).clicked()
            };
            let gap = |ui: &mut egui::Ui| {
                // groups are split by a single cell-style line
                divider(ui, h);
            };
            let (_, c0, r1, c1) = self.range();
            if clicked(ui, "New", "New untitled sheet (Ctrl+N)", true) {
                self.new_untitled_tab();
            }
            if clicked(ui, "Open…", "Ctrl+O (adds a tab)", true) {
                self.open_dialog();
            }
            if clicked(ui, "Save", "Ctrl+S  (Ctrl+Shift+S: save as)", true) {
                self.commit_edit();
                self.save(false);
            }
            gap(ui);
            if clicked(ui, "Undo", "Ctrl+Z", !self.undo.is_empty()) {
                self.commit_edit();
                self.undo();
            }
            if clicked(ui, "Redo", "Ctrl+Shift+Z", !self.redo.is_empty()) {
                self.commit_edit();
                self.redo();
            }
            gap(ui);
            if clicked(ui, "+ Row", "Insert row below (Ctrl+Enter)", true) {
                self.commit_edit();
                self.insert_row(r1 + 1);
            }
            if clicked(ui, "− Row", "Delete selected rows (Ctrl+Delete)", r1 > 0) {
                self.commit_edit();
                self.delete_rows();
            }
            if clicked(ui, "+ Column", "Insert column to the right", true) {
                self.commit_edit();
                self.insert_col(c1 + 1);
            }
            let can_del_col = c1 - c0 + 1 < self.sheet.cols();
            if clicked(ui, "− Column", "Delete selected columns", can_del_col) {
                self.commit_edit();
                self.delete_cols();
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::new(1.0, t::BAR_LINE);
        let h = ui.available_height();
        ui.horizontal_centered(|ui| {
            // Lualine-style mode block.
            let (mode, bg) = if self.search.is_some() {
                ("SEARCH", t::YELLOW)
            } else if self.editing.is_some() {
                ("INSERT", t::GREEN)
            } else {
                match self.visual {
                    Visual::Cells => ("VISUAL", t::VIOLET),
                    Visual::Rows => ("V-LINE", t::VIOLET),
                    Visual::Off => ("NORMAL", t::BLUE),
                }
            };
            let font = FontId::new(FONT_SIZE - 1.0, crate::fonts::bold());
            let galley = ui.painter().layout_no_wrap(mode.into(), font, t::BLACK0);
            let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, h), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, bg);
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, t::BLACK0);
            ui.add_space(6.0);
            // Half-typed command, like Vim's showcmd: `3d`, `g`.
            let mut showcmd = String::new();
            if self.vim_count > 0 {
                showcmd += &self.vim_count.to_string();
            }
            if let Some(p) = self.vim_pending {
                if p == LEADER {
                    showcmd += "<leader>";
                } else {
                    showcmd.push(p);
                }
            }
            if !showcmd.is_empty() {
                ui.label(egui::RichText::new(showcmd).monospace().color(t::YELLOW));
                ui.separator();
            }

            // The `/` / `?` command line.
            if let Some(s) = &mut self.search {
                let prompt = if s.forward { "/" } else { "?" };
                ui.label(egui::RichText::new(prompt).monospace().color(t::YELLOW));
                let id = Id::unique("search-prompt");
                if s.fresh {
                    let mut state =
                        egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                    let end = egui::text::CCursor::new(s.buf.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), id);
                }
                let r = ui.add(
                    egui::TextEdit::singleline(&mut s.buf)
                        .id(id)
                        .font(FontId::monospace(FONT_SIZE))
                        .text_color(t::TEXT)
                        .frame(egui::Frame::NONE)
                        .return_key(None)
                        .desired_width(260.0),
                );
                let lost = !s.fresh && r.lost_focus();
                if s.fresh {
                    r.request_focus();
                    s.fresh = false;
                }
                self.update_incsearch();
                if lost {
                    // Clicked elsewhere: close the command line, stay put.
                    self.search = None;
                }
                ui.separator();
            }
            let cell_ref = |(r, c): Cell| {
                if r == 0 {
                    format!("{} header", col_name(c))
                } else {
                    format!("{}{}", col_name(c), r)
                }
            };
            let (r0, c0, r1, c1) = self.range();
            let label = if self.is_multi() {
                format!("{}:{}", cell_ref((r0, c0)), cell_ref((r1, c1)))
            } else {
                cell_ref(self.sel)
            };
            ui.label(egui::RichText::new(label).monospace().color(t::ACCENT));

            // Quick stats over the selection, e.g. your average rating.
            if self.is_multi() {
                let n = (r1 - r0 + 1) * (c1 - c0 + 1);
                let mut text = format!("{n} cells");
                if n <= 200_000 {
                    let nums: Vec<f64> = (r0..=r1)
                        .flat_map(|r| (c0..=c1).map(move |c| (r, c)))
                        .filter_map(|(r, c)| self.sheet.get(r, c).trim().parse::<f64>().ok())
                        .collect();
                    if nums.len() > 1 {
                        let sum: f64 = nums.iter().sum();
                        let avg = sum / nums.len() as f64;
                        text += &format!("  ·  sum {}  ·  avg {}", fmt_num(sum), fmt_num(avg));
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new(text).color(t::PINK));
            }

            ui.separator();
            ui.label(
                egui::RichText::new(format!(
                    "{} rows × {} columns",
                    self.sheet.rows() - 1,
                    self.sheet.cols()
                ))
                .color(t::GRAY),
            );
            ui.separator();
            let path = self
                .path
                .as_ref()
                .map_or_else(|| "not saved yet".into(), |p| p.display().to_string());
            let modified = if self.dirty { " (modified)" } else { "" };
            ui.label(egui::RichText::new(format!("{}{modified}", self.file_name())).color(t::GRAY))
                .on_hover_text(path);

            let now = ui.input(|i| i.time);
            if let Some((msg, ts, ok)) = &mut self.flash {
                if ts.is_nan() {
                    *ts = now;
                }
                if now - *ts < 4.0 {
                    ui.separator();
                    let color = if *ok { t::GREEN } else { t::ORANGE };
                    ui.label(egui::RichText::new(msg.as_str()).color(color));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(500));
                } else {
                    self.flash = None;
                }
            }

            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                const HINT: &str =
                    "i insert · v visual · hjkl move · / search · u undo · right-click for more";
                // Only show the hint if it fits next to everything else.
                let width = ui.fonts_mut(|f| {
                    f.layout_no_wrap(HINT.into(), FontId::proportional(FONT_SIZE), t::DIM)
                        .size()
                        .x
                });
                if ui.available_width() > width + 24.0 {
                    ui.label(egui::RichText::new(HINT).color(t::BAR_HINT));
                }
            });
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui) {
        // Size columns for a sheet that hasn't been shown yet (a new or just
        // switched-to tab can appear mid-frame, e.g. from a toolbar click).
        if self.needs_autofit || self.widths.len() != self.sheet.cols() {
            self.autofit(&ui.ctx().clone());
        }
        let rows = self.sheet.rows();
        let cols = self.sheet.cols();
        let font = FontId::proportional(FONT_SIZE);
        let line = Stroke::new(1.0, t::GRIDLINE);

        // Search highlight: the live query while typing, else the last search.
        // Column rules, and each "scale" column's min/max when the rule
        // doesn't give a range itself.
        let col_rules = self.column_rules();
        let data_ranges: Vec<Option<(f64, f64)>> = col_rules
            .iter()
            .enumerate()
            .map(|(c, rule)| {
                rule.as_ref().filter(|r| r.wants_data_range())?;
                (1..self.sheet.rows())
                    .filter_map(|r| self.sheet.get(r, c).trim().parse::<f64>().ok())
                    .fold(None, |acc: Option<(f64, f64)>, v| {
                        Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
                    })
            })
            .collect();

        let hl_query = match (&self.search, &self.last_search) {
            (Some(s), _) => Some(s.buf.clone()),
            (None, Some((q, _))) if self.hl_search => Some(q.clone()),
            _ => None,
        }
        .filter(|q| !q.is_empty());
        let hl_lower = hl_query
            .as_deref()
            .map(str::to_lowercase)
            .unwrap_or_default();
        let is_match = |text: &str| {
            hl_query
                .as_deref()
                .is_some_and(|q| cell_matches(text, q, &hl_lower))
        };

        // Highlight on yank: fade out over a moment.
        const YANK_SECS: f64 = 0.35;
        let now = ui.input(|i| i.time);
        let mut yank = None;
        if let Some((r0, c0, r1, c1, start)) = &mut self.yank_flash {
            if start.is_nan() {
                *start = now;
            }
            let left = 1.0 - (now - *start) / YANK_SECS;
            if left > 0.0 {
                yank = Some((*r0, *c0, *r1, *c1, left as f32));
                ui.ctx().request_repaint();
            } else {
                self.yank_flash = None;
            }
        }

        // Row-number gutter width grows with the number of digits.
        let digits = (rows.max(1) as f32).log10().floor() + 1.0;
        let gutter = (digits * 9.0 + 2.0 * PAD_X).max(44.0);

        let mut xs = Vec::with_capacity(cols + 1);
        let mut x = gutter;
        for &w in &self.widths {
            xs.push(x);
            x += w;
        }
        xs.push(x);
        let total = vec2(x + 40.0, HEADER_H + (rows - 1) as f32 * ROW_H + ROW_H * 2.0);

        let mut resize_drag: Option<(usize, f32)> = None;
        let mut autofit_col: Option<usize> = None;

        egui::ScrollArea::both()
            .auto_shrink(false)
            // Keyboard jumps (G, gg, Ctrl+d…) land instantly, like Vim.
            .animated(false)
            .show_viewport(ui, |ui, viewport| {
                self.scroll_top = viewport.min.y;
                self.view_height = viewport.height();
                let (rect, resp) = ui.allocate_exact_size(total, Sense::click_and_drag());
                let origin = rect.min;
                let vis = viewport.translate(origin.to_vec2());
                let painter = ui.painter_at(vis);

                // Which rows / columns are on screen.
                let first_row =
                    (((viewport.min.y - HEADER_H) / ROW_H).floor().max(0.0) as usize + 1).min(rows);
                let last_row =
                    (((viewport.max.y - HEADER_H) / ROW_H).ceil().max(0.0) as usize + 2).min(rows);
                let first_col = xs[..cols]
                    .partition_point(|&x0| x0 < viewport.min.x)
                    .saturating_sub(1);
                let last_col = xs[..cols]
                    .partition_point(|&x0| x0 < viewport.max.x)
                    .min(cols);

                let col_x = |c: usize| origin.x + xs[c];
                let row_y = |r: usize| origin.y + HEADER_H + (r as f32 - 1.0) * ROW_H;
                let cell_rect = |r: usize, c: usize| -> Rect {
                    let y = if r == 0 { vis.top() } else { row_y(r) };
                    let h = if r == 0 { HEADER_H } else { ROW_H };
                    Rect::from_min_size(pos2(col_x(c), y), vec2(xs[c + 1] - xs[c], h))
                };

                let (r0, c0, r1, c1) = self.range();
                let multi = self.is_multi();
                let editing = self.editing.is_some();

                painter.rect_filled(vis, 0.0, t::GRID_BG);

                // --- body
                for r in first_row..last_row {
                    let y = row_y(r);
                    let row_rect =
                        Rect::from_min_max(pos2(col_x(0), y), pos2(col_x(cols), y + ROW_H));
                    if r % 2 == 0 {
                        painter.rect_filled(row_rect, 0.0, t::STRIPE);
                    }
                    if r == self.sel.0 && !multi {
                        painter.rect_filled(row_rect, 0.0, t::CURSOR_LINE);
                    }
                }
                // Conditional colours from vibe-sheet.toml, under everything else.
                for c in first_col..last_col {
                    let Some(rule) = &col_rules[c] else { continue };
                    for r in first_row..last_row {
                        if let Some(colour) = rule.fill(self.sheet.get(r, c), data_ranges[c]) {
                            painter.rect_filled(cell_rect(r, c), 0.0, colour.gamma_multiply(0.30));
                        }
                    }
                }
                // Range fill sits under the text.
                let body_range = (multi && r1 >= 1).then(|| {
                    Rect::from_min_max(
                        pos2(col_x(c0), row_y(r0.max(1))),
                        pos2(col_x(c1 + 1), row_y(r1) + ROW_H),
                    )
                });
                if let Some(br) = body_range {
                    painter.rect_filled(br, 0.0, t::RANGE_FILL);
                }
                if hl_query.is_some() {
                    for r in first_row..last_row {
                        for c in first_col..last_col {
                            if is_match(self.sheet.get(r, c)) {
                                painter.rect_filled(cell_rect(r, c), 0.0, t::MATCH_FILL);
                            }
                        }
                    }
                }
                if let Some((yr0, yc0, yr1, yc1, left)) = yank
                    && yr1 >= 1
                {
                    let yr = Rect::from_min_max(
                        pos2(col_x(yc0), row_y(yr0.max(1))),
                        pos2(col_x(yc1 + 1), row_y(yr1) + ROW_H),
                    );
                    painter.rect_filled(yr, 0.0, t::YANK_FILL.gamma_multiply(left));
                }
                for r in first_row..last_row {
                    for c in first_col..last_col {
                        let text = self.sheet.get(r, c);
                        if !text.is_empty() {
                            let hl = hl_query.as_deref().map(|q| (q, hl_lower.as_str()));
                            paint_cell_text(&painter, cell_rect(r, c), text, &font, hl);
                        }
                    }
                }
                // Values that break the column's rules get a red underline.
                for (c, rule) in col_rules.iter().enumerate().take(last_col).skip(first_col) {
                    let Some(rule) = rule else { continue };
                    for r in first_row..last_row {
                        let v = self.sheet.get(r, c);
                        if !v.trim().is_empty() && rule.check(v).is_err() {
                            let cr = cell_rect(r, c);
                            painter.hline(
                                (cr.left() + 4.0)..=(cr.right() - 4.0),
                                cr.bottom() - 3.0,
                                Stroke::new(2.0, t::RED),
                            );
                        }
                    }
                }
                // Grid lines.
                for c in first_col..=last_col.min(cols) {
                    painter.vline(col_x(c), vis.y_range(), line);
                }
                for r in first_row..=last_row {
                    let y = origin.y + HEADER_H + (r as f32 - 1.0) * ROW_H;
                    painter.hline(col_x(0)..=col_x(cols), y, line);
                }
                if let Some(br) = body_range {
                    painter.rect_stroke(br, 0.0, Stroke::new(1.0, t::ACCENT), StrokeKind::Inside);
                }
                if self.sel.0 > 0 && !editing {
                    painter.rect_stroke(
                        cell_rect(self.sel.0, self.sel.1),
                        CornerRadius::same(2),
                        Stroke::new(2.0, t::ACCENT),
                        StrokeKind::Inside,
                    );
                }

                // --- sticky row-number gutter
                let gutter_rect = Rect::from_min_size(vis.min, vec2(gutter, vis.height()));
                painter.rect_filled(gutter_rect, 0.0, t::HEADER_BG);
                for r in first_row..last_row {
                    let rr = Rect::from_min_size(pos2(vis.left(), row_y(r)), vec2(gutter, ROW_H));
                    let selected = (r0..=r1).contains(&r);
                    if selected {
                        painter.rect_filled(rr, 0.0, t::HEADER_SEL);
                    }
                    painter.text(
                        pos2(rr.right() - PAD_X, rr.center().y),
                        Align2::RIGHT_CENTER,
                        r.to_string(),
                        FontId::monospace(FONT_SIZE - 2.0),
                        if selected { t::ACCENT } else { t::DIM },
                    );
                }
                painter.vline(gutter_rect.right(), vis.y_range(), line);

                // --- sticky header row
                let header_rect = Rect::from_min_size(vis.min, vec2(vis.width(), HEADER_H));
                painter.rect_filled(header_rect, 0.0, t::HEADER_BG);
                for c in first_col..last_col {
                    let cr = cell_rect(0, c);
                    let in_cols = (c0..=c1).contains(&c);
                    if in_cols {
                        painter.rect_filled(cr, 0.0, t::HEADER_SEL);
                    }
                    if in_cols && multi && r0 == 0 {
                        painter.rect_filled(cr, 0.0, t::RANGE_FILL);
                    }
                    let text = self.sheet.get(0, c);
                    if is_match(text) {
                        painter.rect_filled(cr, 0.0, t::MATCH_FILL);
                    }
                    if let Some((0, yc0, _, yc1, left)) = yank
                        && (yc0..=yc1).contains(&c)
                    {
                        painter.rect_filled(cr, 0.0, t::YANK_FILL.gamma_multiply(left));
                    }
                    let (shown, color) = if text.is_empty() {
                        (col_name(c), t::DIM)
                    } else {
                        (text.to_owned(), t::HEADER_TEXT)
                    };
                    let clip = painter.with_clip_rect(cr.shrink2(vec2(PAD_X, 0.0)).intersect(vis));
                    let p = pos2(cr.left() + PAD_X, cr.center().y);
                    let bold = FontId::new(FONT_SIZE, crate::fonts::bold());
                    clip.text(p, Align2::LEFT_CENTER, &shown, bold, color);
                    painter.vline(cr.right(), header_rect.y_range(), line);
                }
                painter.hline(header_rect.x_range(), header_rect.bottom(), line);
                if self.sel.0 == 0 && !editing {
                    painter.rect_stroke(
                        cell_rect(0, self.sel.1),
                        CornerRadius::same(2),
                        Stroke::new(2.0, t::ACCENT),
                        StrokeKind::Inside,
                    );
                }
                // Corner.
                let corner = Rect::from_min_size(vis.min, vec2(gutter, HEADER_H));
                painter.rect_filled(corner, 0.0, t::HEADER_BG);
                painter.vline(corner.right(), corner.y_range(), line);
                painter.hline(corner.x_range(), corner.bottom(), line);

                // Search peek: if the cursor is on a match whose text is cut off,
                // drop down the full, wrapped text with the matches highlighted.
                if let Some(q) = hl_query.as_deref()
                    && !editing
                    && !multi
                {
                    let (r, c) = self.sel;
                    let text = self.sheet.get(r, c);
                    let cr = cell_rect(r, c);
                    let inner_w = cr.width() - 2.0 * PAD_X;
                    let truncated = text.contains('\n')
                        || painter
                            .layout_no_wrap(text.to_owned(), font.clone(), t::TEXT)
                            .size()
                            .x
                            > inner_w;
                    if truncated && is_match(text) {
                        paint_peek(&painter, vis, cr, text, &font, q, &hl_lower);
                    }
                }

                // --- mouse
                // Map a point to a cell. With `clamp`, points outside the grid snap
                // to the nearest edge cell (used while drag-selecting).
                let hit = |p: Pos2, clamp: bool, allow_header: bool| -> Option<Hit> {
                    if !clamp && !vis.contains(p) {
                        return None;
                    }
                    let gutter_hit = p.x < vis.left() + gutter;
                    let cx = (p.x - origin.x).max(xs[0]);
                    let c = xs[..cols].partition_point(|&x0| x0 <= cx).saturating_sub(1);
                    if !clamp && cx >= xs[cols] && !gutter_hit {
                        return None;
                    }
                    let in_header = p.y < vis.top() + HEADER_H;
                    let r = if in_header && allow_header {
                        0
                    } else {
                        let r = ((p.y - origin.y - HEADER_H) / ROW_H).floor() + 1.0;
                        let r = if in_header {
                            (first_row as f32).max(r)
                        } else {
                            r
                        };
                        if !clamp && r >= rows as f32 {
                            return None;
                        }
                        (r.max(1.0) as usize).min(rows - 1)
                    };
                    Some(Hit {
                        r,
                        c,
                        gutter: gutter_hit,
                    })
                };

                // Column resize handles on header borders (registered after `resp`, so they win).
                for c in first_col..last_col {
                    let x = col_x(c + 1);
                    let handle = Rect::from_center_size(
                        pos2(x, vis.top() + HEADER_H / 2.0),
                        vec2(8.0, HEADER_H),
                    );
                    let h = ui.interact(
                        handle,
                        Id::unique(("col-resize", c)),
                        Sense::click_and_drag(),
                    );
                    if h.hovered() || h.dragged() {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        painter.vline(x, header_rect.y_range(), Stroke::new(2.0, t::ACCENT));
                    }
                    if h.dragged() {
                        resize_drag = Some((c, h.drag_delta().x));
                    }
                    if h.double_clicked() {
                        autofit_col = Some(c);
                    }
                }

                let (primary_pressed, primary_down, secondary, shift, pointer) = ui.input(|i| {
                    (
                        i.pointer.primary_pressed(),
                        i.pointer.primary_down(),
                        i.pointer.secondary_pressed(),
                        i.modifiers.shift,
                        i.pointer.interact_pos(),
                    )
                });

                let on_corner = pointer.is_some_and(|p| corner.contains(p));
                if on_corner {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }

                // Press on the top-left corner: select the whole sheet.
                if primary_pressed && resp.hovered() && on_corner {
                    self.commit_edit();
                    self.anchor = (self.sheet.rows() - 1, self.sheet.cols() - 1);
                    self.sel = (0, 0);
                    self.dragging = None;
                }
                // Press: select a cell (or a whole row from the gutter); Shift extends.
                else if (primary_pressed || secondary)
                    && resp.hovered()
                    && !on_corner
                    && let Some(h) = pointer.and_then(|p| hit(p, false, true))
                {
                    let cell = (h.r, h.c);
                    if self.editing.is_some() && cell != self.sel {
                        self.commit_edit();
                    }
                    let (rr0, cc0, rr1, cc1) = self.range();
                    let inside = (rr0..=rr1).contains(&h.r) && (cc0..=cc1).contains(&h.c);
                    if secondary && inside && !h.gutter {
                        // Right-click inside the selection keeps it for the menu.
                    } else if h.gutter {
                        let a = if shift { self.anchor.0 } else { h.r };
                        self.anchor = (a, cols - 1);
                        self.sel = (h.r, 0);
                        self.dragging = primary_pressed.then_some(Drag::Rows);
                        self.visual = Visual::Rows;
                    } else if shift && primary_pressed {
                        self.sel = cell;
                        self.dragging = Some(Drag::Cells);
                    } else {
                        self.sel = cell;
                        self.anchor = cell;
                        self.dragging = primary_pressed.then_some(Drag::Cells);
                        self.visual = Visual::Off;
                        // Ctrl+click on a link opens it.
                        if primary_pressed
                            && ui.input(|i| i.modifiers.command)
                            && first_link(self.sheet.get(h.r, h.c)).is_some()
                        {
                            self.dragging = None;
                            self.open_link_in_cell();
                        }
                    }
                }

                // Drag: extend the selection, scrolling when the pointer leaves the grid.
                if let Some(mode) = self.dragging {
                    if !primary_down {
                        self.dragging = None;
                    } else if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                        let allow_header = self.anchor.0 == 0;
                        if let Some(h) = hit(p, true, allow_header) {
                            self.sel = match mode {
                                Drag::Cells => (h.r, h.c),
                                Drag::Rows => (h.r, 0),
                            };
                        }
                        let inner = Rect::from_min_max(vis.min + vec2(gutter, HEADER_H), vis.max);
                        let mut d = vec2(0.0, 0.0);
                        if p.y > inner.bottom() {
                            d.y = -(p.y - inner.bottom());
                        } else if p.y < inner.top() && !allow_header {
                            d.y = inner.top() - p.y;
                        }
                        if mode == Drag::Cells {
                            if p.x > inner.right() {
                                d.x = -(p.x - inner.right());
                            } else if p.x < inner.left() {
                                d.x = inner.left() - p.x;
                            }
                        }
                        if d != vec2(0.0, 0.0) {
                            ui.scroll_with_delta(d * 0.3);
                            ui.ctx().request_repaint();
                        }
                    }
                }

                if resp.double_clicked() && self.editing.is_none() {
                    self.start_edit(None);
                }

                // Right-click menu.
                let menu_sel = self.sel;
                let (mr0, mc0, mr1, mc1) = self.range();
                // Data rows in the selection (the header never counts).
                let n_rows = (mr1 + 1).saturating_sub(mr0.max(1));
                let n_cols = mc1 - mc0 + 1;
                let plural = |n: usize, word: &str| {
                    if n == 1 {
                        word.to_owned()
                    } else {
                        format!("{n} {word}s")
                    }
                };
                resp.context_menu(|ui| {
                    ui.set_min_width(200.0);
                    if ui.button("Insert row above").clicked() {
                        self.insert_row(mr0);
                        ui.close();
                    }
                    if ui.button("Insert row below").clicked() {
                        self.insert_row(mr1 + 1);
                        ui.close();
                    }
                    let label = format!("Delete {}", plural(n_rows, "row"));
                    if ui.add_enabled(mr1 > 0, egui::Button::new(label)).clicked() {
                        self.delete_rows();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Insert column left").clicked() {
                        self.insert_col(mc0);
                        ui.close();
                    }
                    if ui.button("Insert column right").clicked() {
                        self.insert_col(mc1 + 1);
                        ui.close();
                    }
                    let label = format!("Delete {}", plural(n_cols, "column"));
                    if ui
                        .add_enabled(n_cols < cols, egui::Button::new(label))
                        .clicked()
                    {
                        self.delete_cols();
                        ui.close();
                    }
                    ui.separator();
                    let name = match self.sheet.get(0, menu_sel.1) {
                        "" => col_name(menu_sel.1),
                        h => h.to_owned(),
                    };
                    if ui.button(format!("Sort by {name} ↑")).clicked() {
                        self.sort(menu_sel.1, true);
                        ui.close();
                    }
                    if ui.button(format!("Sort by {name} ↓")).clicked() {
                        self.sort(menu_sel.1, false);
                        ui.close();
                    }
                    if ui.button("Fit column width").clicked() {
                        autofit_col = Some(menu_sel.1);
                        ui.close();
                    }
                });

                // --- in-cell editor
                if self.editing.is_some() && self.sel.0 < rows && self.sel.1 < cols {
                    let cr = cell_rect(self.sel.0, self.sel.1);
                    let edit_rect =
                        Rect::from_min_size(cr.min, vec2(cr.width().max(220.0), cr.height()));
                    painter.rect_filled(edit_rect, CornerRadius::same(2), t::BLACK2);
                    painter.rect_stroke(
                        edit_rect,
                        CornerRadius::same(2),
                        Stroke::new(2.0, t::ACCENT),
                        StrokeKind::Inside,
                    );

                    let id = Id::unique("cell-editor");
                    let ed = self.editing.as_mut().unwrap();
                    if ed.fresh {
                        let mut state =
                            egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                        let at = if ed.cursor_at_start {
                            0
                        } else {
                            ed.buf.chars().count()
                        };
                        let end = egui::text::CCursor::new(at);
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(end)));
                        state.store(ui.ctx(), id);
                    }
                    let r = ui.put(
                        edit_rect.shrink2(vec2(PAD_X - 2.0, 2.0)),
                        egui::TextEdit::singleline(&mut ed.buf)
                            .id(id)
                            .font(font.clone())
                            .text_color(t::TEXT)
                            .frame(egui::Frame::NONE)
                            .margin(vec2(2.0, 0.0))
                            .align(Align2::LEFT_CENTER)
                            .return_key(None)
                            .desired_width(f32::INFINITY),
                    );
                    if ed.fresh {
                        r.request_focus();
                        ed.fresh = false;
                    } else if r.lost_focus() {
                        // Clicked somewhere else (toolbar, outside the grid, …),
                        // unless it was on the dropdown: keep editing for that.
                        let on_dropdown = ui
                            .input(|i| i.pointer.interact_pos())
                            .is_some_and(|p| self.dropdown_rect.is_some_and(|d| d.contains(p)));
                        if on_dropdown {
                            r.request_focus();
                        } else {
                            self.commit_edit();
                        }
                    }
                }

                // --- dropdown under the cell editor
                self.dropdown_rect = None;
                let options = self.current_completions();
                if let Some(ed) = &self.editing
                    && !options.is_empty()
                {
                    let picked = ed.pick.filter(|_| ed.pick_for == ed.buf);
                    // In a list column, Enter takes the best match even
                    // without a highlight, so show that one softly.
                    let is_list = col_rules
                        .get(self.sel.1)
                        .and_then(Option::as_ref)
                        .is_some_and(|r| r.one_of().is_some());
                    let implicit =
                        (picked.is_none() && is_list && !ed.buf.trim().is_empty()).then_some(0);
                    let cr = cell_rect(self.sel.0, self.sel.1);
                    let item_h = 26.0;
                    let size = vec2(cr.width().max(220.0), options.len() as f32 * item_h + 8.0);
                    let mut top = cr.bottom() + 2.0;
                    if top + size.y > vis.bottom() {
                        top = cr.top() - 2.0 - size.y; // no room below: open upwards
                    }
                    let list = Rect::from_min_size(pos2(cr.left(), top), size);
                    painter.rect_filled(
                        list.translate(vec2(0.0, 3.0)),
                        4.0,
                        Color32::from_black_alpha(120),
                    );
                    painter.rect_filled(list, CornerRadius::same(4), t::BLACK2);
                    painter.rect_stroke(
                        list,
                        CornerRadius::same(4),
                        Stroke::new(1.0, t::BLACK5),
                        StrokeKind::Inside,
                    );
                    let mut chosen = None;
                    for (i, option) in options.iter().enumerate() {
                        let row = Rect::from_min_size(
                            pos2(list.left() + 4.0, list.top() + 4.0 + i as f32 * item_h),
                            vec2(list.width() - 8.0, item_h),
                        );
                        let hit = ui.interact(row, Id::unique(("dropdown", i)), Sense::click());
                        if picked == Some(i) {
                            painter.rect_filled(row, CornerRadius::same(3), t::BLACK5);
                            let bar = Rect::from_min_size(row.min, vec2(2.0, row.height()));
                            painter.rect_filled(bar, 0.0, t::ACCENT);
                        } else if hit.hovered() || implicit == Some(i) {
                            painter.rect_filled(row, CornerRadius::same(3), t::BLACK4);
                        }
                        painter.with_clip_rect(row).text(
                            pos2(row.left() + PAD_X, row.center().y),
                            Align2::LEFT_CENTER,
                            option,
                            font.clone(),
                            t::TEXT,
                        );
                        if hit.clicked() {
                            chosen = Some(option.clone());
                        }
                    }
                    self.dropdown_rect = Some(list);
                    if let Some(choice) = chosen {
                        if let Some(ed) = &mut self.editing {
                            ed.buf = choice;
                        }
                        self.try_commit_edit(false);
                    }
                }

                // Keep the cursor cell on screen after keyboard moves.
                if self.scroll_to_sel && self.dragging.is_none() {
                    self.scroll_to_sel = false;
                    let (r, c) = self.sel;
                    // The header row is pinned, so going to it (gg, k from row
                    // 1…) means "go to the top": aim for the first data row
                    // with the header space above it, i.e. fully scrolled up.
                    let mut target = cell_rect(r.max(1), c);
                    target.min -= vec2(gutter, HEADER_H);
                    ui.scroll_to_rect(target, None);
                }
                self.scroll_to_sel = false;

                // zz / zt / zb: put the cursor row in the middle / top / bottom
                // of the view (below the pinned header).
                if let Some(align) = self.scroll_align.take() {
                    let cr = cell_rect(self.sel.0.max(1), self.sel.1);
                    let data_top = vis.top() + HEADER_H;
                    let dy = match align {
                        Align::Center => (data_top + vis.bottom()) / 2.0 - cr.center().y,
                        Align::Min => data_top - cr.top(),
                        Align::Max => vis.bottom() - cr.bottom(),
                    };
                    ui.scroll_with_delta(vec2(0.0, dy));
                }
            });

        if let Some((c, dx)) = resize_drag {
            self.widths[c] = (self.widths[c] + dx).max(MIN_COL_W);
        }
        if let Some(c) = autofit_col {
            let font = FontId::proportional(FONT_SIZE);
            self.widths[c] = self.measure_col(ui.ctx(), &font, c, self.sheet.rows().min(2000));
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else {
            return;
        };
        let question = match pending {
            Pending::Quit => {
                let n = (0..self.tab_count()).filter(|&i| self.tab_dirty(i)).count();
                if n == 1 {
                    "Save your changes before quitting?".to_owned()
                } else {
                    format!("Save changes to {n} sheets before quitting?")
                }
            }
            Pending::CloseTab(i) => format!("Save changes to {}?", self.tab_label(*i)),
        };
        let mut choice = None;
        egui::Modal::new(Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Unsaved changes");
            ui.add_space(4.0);
            ui.label(question);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(0);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    choice = Some(2);
                }
            });
        });
        let Some(choice) = choice else { return };
        let pending = self.pending.take().unwrap();
        match (choice, pending) {
            (0, Pending::Quit) if self.save_all() => {
                self.allow_close = true;
            }
            (1, Pending::Quit) => self.allow_close = true,
            (0, Pending::CloseTab(i)) => {
                self.switch_tab(i);
                if self.save(false) {
                    self.force_close_tab(i);
                }
            }
            (1, Pending::CloseTab(i)) => self.force_close_tab(i),
            _ => {}
        }
    }
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{x:.0}")
    } else {
        let s = format!("{x:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// A drop-down showing a cell's full text, wrapped, with search matches
/// highlighted. Drawn over the rows below the cell (or above, near the bottom).
fn paint_peek(
    painter: &egui::Painter,
    vis: Rect,
    cell: Rect,
    text: &str,
    font: &FontId,
    query: &str,
    query_lower: &str,
) {
    use egui::text::{LayoutJob, TextFormat};

    let width = cell.width().max(320.0).min(vis.width() - 16.0);
    let normal = TextFormat::simple(font.clone(), t::TEXT);
    let hit = TextFormat {
        background: t::MATCH_TEXT,
        ..normal.clone()
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = width - 2.0 * PAD_X;
    let mut last = 0;
    for (a, b) in match_spans(text, query, query_lower) {
        job.append(&text[last..a], 0.0, normal.clone());
        job.append(&text[a..b], 0.0, hit.clone());
        last = b;
    }
    job.append(&text[last..], 0.0, normal);
    let galley = painter.layout_job(job);

    let size = vec2(width, galley.size().y + 2.0 * 6.0);
    // Prefer dropping down from the cell; flip up if it would run off screen.
    let mut min = cell.min;
    if min.y + size.y > vis.bottom() {
        min.y = (cell.max.y - size.y).max(vis.top());
    }
    min.x = min.x.min(vis.right() - size.x - 4.0);
    let rect = Rect::from_min_size(min, size);

    let shadow = Color32::from_black_alpha(120);
    painter.rect_filled(rect.translate(vec2(0.0, 3.0)), 3.0, shadow);
    painter.rect_filled(rect, CornerRadius::same(3), t::BLACK2);
    painter.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.5, t::ACCENT),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(PAD_X, 6.0), galley, t::TEXT);
}

/// Byte ranges of `query` in `text`, with the same smartcase rule as
/// [`cell_matches`]. `query_lower` is `query` lowercased.
fn match_spans(text: &str, query: &str, query_lower: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    if query.chars().any(char::is_uppercase) {
        return text
            .match_indices(query)
            .map(|(i, m)| (i, i + m.len()))
            .collect();
    }
    let lower = text.to_lowercase();
    // Lowercasing can change byte lengths for a few scripts; then we can't
    // map positions back, so just skip the in-text highlight (the cell is
    // still tinted).
    if lower.len() != text.len() {
        return Vec::new();
    }
    lower
        .match_indices(query_lower)
        .map(|(i, m)| (i, i + m.len()))
        .filter(|&(a, b)| text.is_char_boundary(a) && text.is_char_boundary(b))
        .collect()
}

/// Hand a URL to the desktop (xdg-open) without blocking the UI, and reap
/// the helper process when it exits.
#[cfg(not(test))]
fn open_in_browser(url: String) {
    use std::process::{Command, Stdio};
    let child = Command::new("xdg-open")
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
/// Draw a cell's text: first line only, numbers right-aligned, and any
/// search matches (`hl` = query and its lowercase) boxed behind the text.
fn paint_cell_text(
    painter: &egui::Painter,
    cell: Rect,
    text: &str,
    font: &FontId,
    hl: Option<(&str, &str)>,
) {
    let inner = cell.shrink2(vec2(PAD_X, 0.0));
    let clip = painter.with_clip_rect(inner.intersect(painter.clip_rect()));
    let first = text.lines().next().unwrap_or("");
    let shown = if first.len() < text.len() {
        format!("{first} …")
    } else {
        first.to_owned()
    };
    let color = if looks_numeric(text) {
        t::NUMBER
    } else if looks_date(text) {
        t::DATE
    } else {
        t::TEXT
    };
    // Links are blue and underlined, even inside other text.
    let links = link_spans(first);
    let galley = if links.is_empty() {
        painter.layout_no_wrap(shown, font.clone(), color)
    } else {
        use egui::text::{LayoutJob, TextFormat};
        let normal = TextFormat::simple(font.clone(), color);
        let link = TextFormat {
            color: t::BLUE,
            underline: Stroke::new(1.0, t::BLUE),
            ..normal.clone()
        };
        let mut job = LayoutJob::default();
        let mut last = 0;
        for &(a, b) in &links {
            job.append(&shown[last..a], 0.0, normal.clone());
            job.append(&shown[a..b], 0.0, link.clone());
            last = b;
        }
        job.append(&shown[last..], 0.0, normal);
        painter.layout_job(job)
    };
    let size = galley.size();
    let x0 = if looks_numeric(text) {
        inner.right() - size.x
    } else {
        inner.left()
    };
    let origin = pos2(x0, inner.center().y - size.y / 2.0);

    if let Some((query, lower)) = hl {
        let width = |s: &str| {
            painter
                .layout_no_wrap(s.to_owned(), font.clone(), color)
                .size()
                .x
        };
        for (a, b) in match_spans(first, query, lower) {
            let span = Rect::from_min_max(
                pos2(origin.x + width(&first[..a]) - 1.0, origin.y),
                pos2(origin.x + width(&first[..b]) + 1.0, origin.y + size.y),
            );
            clip.rect_filled(span, CornerRadius::same(2), t::MATCH_TEXT);
        }
    }
    clip.galley(origin, galley, color);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Drag a CSV onto the window to open it.
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| !p.as_os_str().is_empty())
        });
        if let Some(p) = dropped {
            self.commit_edit();
            self.open_path(p);
        }

        // Closing the window: autosave everything, then only ask about sheets
        // that have nowhere to save (untitled ones).
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.commit_edit();
            self.autosave(&ctx, true);
            if self.any_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending = Some(Pending::Quit);
            }
        }
        if self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Pick up edits to vibe-sheet.toml.
        if let Some(folder) = self.rules_folder()
            && let Some(err) = self.rules.refresh(&folder)
        {
            self.flash(err, false);
        }

        if self.pending.is_none() && self.naming.is_none() {
            let page_rows = (ctx.content_rect().height() / ROW_H) as isize - 3;
            self.handle_keys(&ctx, page_rows.max(1));
            self.sync_visual();
            // Nothing but the cell editor / search line should ever hold keyboard focus.
            if self.editing.is_none()
                && self.search.is_none()
                && let Some(id) = ctx.memory(|m| m.focused())
            {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
        }

        egui::Panel::top("toolbar")
            .exact_size(36.0)
            .frame(egui::Frame::new().fill(t::BAR_BG))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::top("tabs")
            .exact_size(30.0)
            .frame(egui::Frame::new().fill(t::BAR_BG))
            .show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(28.0)
            .frame(
                egui::Frame::new()
                    .fill(t::BAR_BG)
                    .inner_margin(egui::Margin {
                        right: 6,
                        ..Default::default()
                    }),
            )
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.grid(ui));
        self.sync_visual();

        self.confirm_dialog(&ctx);
        self.name_dialog(&ctx);

        // Autosave after a quiet second, or straight away when you switch
        // to another window.
        let unfocused = ctx.input(|i| i.viewport().focused == Some(false));
        self.autosave(&ctx, unfocused);

        let title = format!(
            "{}{} — vibe-sheet",
            if self.dirty { "• " } else { "" },
            self.file_name()
        );
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}

/// A 1px vertical line, like a grid line between cells.
fn divider(ui: &mut egui::Ui, h: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, h), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, t::BAR_LINE),
    );
}

#[cfg(test)]
mod vim_tests_support {
    use super::App;

    /// Type keys in normal mode (or into an open editor / search line).
    pub fn keys(app: &mut App, s: &str) {
        for ch in s.chars() {
            if let Some(ed) = &mut app.editing {
                ed.buf.push(ch);
            } else {
                app.vim_command(ch);
            }
        }
    }

    /// A fresh, empty temp folder for a test.
    pub fn tmp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vibe-sheet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

#[cfg(test)]
mod rule_tests {
    use super::vim_tests_support::{keys, tmp_dir};
    use super::*;

    /// albums.csv with Artist / Rating / Mood, plus a vibe-sheet.toml.
    fn app_with_rules(name: &str) -> (App, std::path::PathBuf) {
        let dir = tmp_dir(name);
        std::fs::write(
            dir.join("albums.csv"),
            "Artist,Rating,Mood\nPink Floyd,9,chill\nRadiohead,8,sad\nPinkPantheress,7,hype\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rules::FILE_NAME),
            "[albums.Rating]\ncolour = \"scale\"\nvalidate = { min = 0, max = 10 }\n\n\
             [albums.Mood]\nvalidate = { one_of = [\"chill\", \"hype\", \"sad\"] }\n",
        )
        .unwrap();
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        assert!(a.rules.refresh(&dir).is_none());
        (a, dir)
    }

    #[test]
    fn sort_follows_the_one_of_list() {
        let dir = tmp_dir("rule-sort");
        std::fs::write(
            dir.join("albums.csv"),
            "Album,Hype\nA,High\nB,Low\nC,Medium\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rules::FILE_NAME),
            "[albums.Hype]\nvalidate = { one_of = [\"Low\", \"Medium\", \"High\"] }\n",
        )
        .unwrap();
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        assert!(a.rules.refresh(&dir).is_none());
        let hype = |a: &App| -> Vec<String> {
            (1..a.sheet.rows()).map(|r| a.sheet.get(r, 1).to_owned()).collect()
        };
        keys(&mut a, "l s");
        assert_eq!(hype(&a), ["Low", "Medium", "High"]);
        keys(&mut a, " S");
        assert_eq!(hype(&a), ["High", "Medium", "Low"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn enter_refuses_out_of_range_and_keeps_editing() {
        let (mut a, dir) = app_with_rules("rule-range");
        keys(&mut a, "l"); // Rating column, row 1
        a.start_edit(Some("11".into()));
        assert!(!a.try_commit_edit(true));
        assert!(a.editing.is_some()); // still editing
        assert_eq!(a.sheet.get(1, 1), "9");
        a.editing.as_mut().unwrap().buf = "10".into();
        assert!(a.try_commit_edit(true));
        assert_eq!(a.sheet.get(1, 1), "10");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn implicit_commit_keeps_bad_value() {
        let (mut a, dir) = app_with_rules("rule-soft");
        keys(&mut a, "l");
        a.start_edit(Some("great".into()));
        a.commit_edit(); // e.g. clicked elsewhere
        assert_eq!(a.sheet.get(1, 1), "great"); // kept, underlined in red
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn list_column_takes_best_match_and_fixes_case() {
        let (mut a, dir) = app_with_rules("rule-list");
        keys(&mut a, "$"); // Mood
        a.start_edit(Some("hy".into()));
        assert_eq!(a.current_completions(), ["hype"]);
        assert!(a.try_commit_edit(true));
        assert_eq!(a.sheet.get(1, 2), "hype");
        a.start_edit(Some("SAD".into()));
        assert!(a.try_commit_edit(false));
        assert_eq!(a.sheet.get(1, 2), "sad");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dropdown_suggests_existing_values_in_plain_columns() {
        let (mut a, dir) = app_with_rules("rule-suggest");
        keys(&mut a, "jj"); // Artist, row 3
        a.start_edit(Some("pink".into()));
        assert_eq!(a.current_completions(), ["Pink Floyd"]); // own row excluded
        // No highlight: Enter keeps exactly what was typed.
        assert!(a.try_commit_edit(true));
        assert_eq!(a.sheet.get(3, 0), "pink");
        // With a highlight, Enter takes it.
        a.start_edit(Some("pi".into()));
        let ed = a.editing.as_mut().unwrap();
        ed.pick = Some(0);
        ed.pick_for = "pi".into();
        assert!(a.try_commit_edit(true));
        assert_eq!(a.sheet.get(3, 0), "Pink Floyd");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rules_follow_a_moved_column() {
        let (mut a, dir) = app_with_rules("rule-move");
        keys(&mut a, "ldcp"); // move Rating to the end
        assert_eq!(a.sheet.get(0, 2), "Rating");
        a.start_edit(Some("42".into()));
        assert!(!a.try_commit_edit(true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod vim_tests {
    use super::*;

    /// A sheet with a header and data rows "1".."5" in column A.
    fn app() -> App {
        let mut app = App::blank();
        let mut cells = vec![vec!["h".to_owned(), "x".to_owned()]];
        cells.extend((1..=5).map(|i| vec![i.to_string(), String::new()]));
        app.sheet.restore(cells);
        app.widths = vec![100.0; 2];
        app.select((1, 0));
        app
    }

    fn keys(app: &mut App, s: &str) {
        for ch in s.chars() {
            match &mut app.editing {
                Some(ed) => ed.buf.push(ch),
                None => app.vim_command(ch),
            }
        }
    }

    fn col_a(app: &App) -> Vec<String> {
        (1..app.sheet.rows())
            .map(|r| app.sheet.get(r, 0).to_owned())
            .collect()
    }

    #[test]
    fn counts_and_jumps() {
        let mut a = app();
        keys(&mut a, "3j");
        assert_eq!(a.sel, (4, 0));
        keys(&mut a, "gg");
        assert_eq!(a.sel, (0, 0));
        keys(&mut a, "G");
        assert_eq!(a.sel, (5, 0));
        keys(&mut a, "2G");
        assert_eq!(a.sel, (2, 0));
        keys(&mut a, "$");
        assert_eq!(a.sel, (2, 1));
        keys(&mut a, "0");
        assert_eq!(a.sel, (2, 0));
        keys(&mut a, "10k");
        assert_eq!(a.sel, (0, 0));
    }

    #[test]
    fn dd_then_p_moves_rows() {
        let mut a = app();
        keys(&mut a, "j2dd"); // delete rows "2" and "3"
        assert_eq!(col_a(&a), ["1", "4", "5"]);
        keys(&mut a, "jp"); // paste below "5"
        assert_eq!(col_a(&a), ["1", "4", "5", "2", "3"]);
        keys(&mut a, "u");
        assert_eq!(col_a(&a), ["1", "4", "5"]);
        keys(&mut a, "u");
        assert_eq!(col_a(&a), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn dd_refuses_header() {
        let mut a = app();
        keys(&mut a, "ggdd");
        assert_eq!(a.sheet.rows(), 6);
    }

    #[test]
    fn yy_and_capital_p_duplicate_above() {
        let mut a = app();
        keys(&mut a, "yyP");
        assert_eq!(col_a(&a), ["1", "1", "2", "3", "4", "5"]);
        assert!(a.clipboard_out.is_some());
    }

    #[test]
    fn x_then_p_moves_a_cell() {
        let mut a = app();
        keys(&mut a, "xjp");
        assert_eq!(col_a(&a), ["", "1", "3", "4", "5"]);
    }

    #[test]
    fn o_opens_row_and_types() {
        let mut a = app();
        keys(&mut a, "ohey");
        a.commit_edit();
        assert_eq!(col_a(&a), ["1", "hey", "2", "3", "4", "5"]);
        keys(&mut a, "Ofirst");
        a.commit_edit();
        assert_eq!(col_a(&a), ["1", "first", "hey", "2", "3", "4", "5"]);
    }

    #[test]
    fn insert_variants_place_cursor() {
        let mut a = app();
        keys(&mut a, "I");
        assert!(a.editing.as_ref().unwrap().cursor_at_start);
        a.editing = None;
        keys(&mut a, "A");
        assert!(!a.editing.as_ref().unwrap().cursor_at_start);
    }

    /// Header "h","x"; column A "1".."5"; plus some text in column B.
    fn search_app() -> App {
        let mut a = app();
        a.sheet.set(2, 1, "Dogs".into());
        a.sheet.set(4, 1, "hot dogs".into());
        a
    }

    fn search(a: &mut App, prompt: char, query: &str) {
        keys(a, &prompt.to_string());
        a.search.as_mut().unwrap().buf = query.into();
        a.update_incsearch();
        a.confirm_search();
    }

    #[test]
    fn slash_finds_forward_and_n_repeats() {
        let mut a = search_app();
        search(&mut a, '/', "dogs");
        assert_eq!(a.sel, (2, 1)); // smartcase: lowercase matches "Dogs"
        keys(&mut a, "n");
        assert_eq!(a.sel, (4, 1));
        keys(&mut a, "n"); // wraps to the top
        assert_eq!(a.sel, (2, 1));
        keys(&mut a, "N");
        assert_eq!(a.sel, (4, 1));
    }

    #[test]
    fn question_mark_searches_backwards() {
        let mut a = search_app();
        keys(&mut a, "G");
        search(&mut a, '?', "dogs");
        assert_eq!(a.sel, (4, 1));
        keys(&mut a, "n"); // n keeps going backwards after ?
        assert_eq!(a.sel, (2, 1));
    }

    #[test]
    fn uppercase_query_is_case_sensitive() {
        let mut a = search_app();
        search(&mut a, '/', "Dogs");
        assert_eq!(a.sel, (2, 1));
        keys(&mut a, "n"); // "hot dogs" doesn't match "Dogs"
        assert_eq!(a.sel, (2, 1));
    }

    #[test]
    fn incsearch_moves_and_escape_returns() {
        let mut a = search_app();
        keys(&mut a, "/");
        a.search.as_mut().unwrap().buf = "hot".into();
        a.update_incsearch();
        assert_eq!(a.sel, (4, 1));
        a.cancel_search();
        assert_eq!(a.sel, (1, 0));
        assert!(a.last_search.is_none());
    }

    #[test]
    fn not_found_stays_put() {
        let mut a = search_app();
        search(&mut a, '/', "zzz");
        assert_eq!(a.sel, (1, 0));
    }

    #[test]
    fn match_spans_follow_smartcase() {
        assert_eq!(
            match_spans("Hot Dogs, dogs", "dogs", "dogs"),
            [(4, 8), (10, 14)]
        );
        assert_eq!(match_spans("Hot Dogs, dogs", "Dogs", "dogs"), [(4, 8)]);
        assert_eq!(match_spans("café", "é", "é"), [(3, 5)]);
        assert!(match_spans("abc", "", "").is_empty());
    }
    #[test]
    fn visual_yank_block_and_put() {
        let mut a = app();
        a.sheet.set(1, 1, "b1".into());
        a.sheet.set(2, 1, "b2".into());
        keys(&mut a, "vljy");
        assert_eq!(a.visual, Visual::Off);
        assert_eq!(a.sel, (1, 0)); // back at the top-left
        assert!(a.yank_flash.is_some());
        keys(&mut a, "3jp"); // paste the 2x2 block at row 4
        assert_eq!(col_a(&a), ["1", "2", "3", "1", "2"]);
        assert_eq!(a.sheet.get(4, 1), "b1");
        assert_eq!(a.sheet.get(5, 1), "b2");
    }

    #[test]
    fn visual_line_delete_and_put() {
        let mut a = app();
        keys(&mut a, "jVjd"); // rows "2" and "3"
        assert_eq!(col_a(&a), ["1", "4", "5"]);
        assert_eq!(a.visual, Visual::Off);
        keys(&mut a, "P");
        assert_eq!(col_a(&a), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn visual_cells_delete_clears() {
        let mut a = app();
        keys(&mut a, "vjjx");
        assert_eq!(col_a(&a), ["", "", "", "4", "5"]);
        keys(&mut a, "u");
        assert_eq!(col_a(&a), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn visual_o_swaps_and_v_toggles() {
        let mut a = app();
        keys(&mut a, "vjl");
        assert_eq!((a.anchor, a.sel), ((1, 0), (2, 1)));
        keys(&mut a, "o");
        assert_eq!((a.anchor, a.sel), ((2, 1), (1, 0)));
        keys(&mut a, "V");
        assert_eq!(a.visual, Visual::Rows);
        assert_eq!(a.range(), (1, 0, 2, 1));
        keys(&mut a, "V");
        assert_eq!(a.visual, Visual::Off);
        assert!(!a.is_multi());
    }

    #[test]
    fn visual_ignores_editing_keys() {
        let mut a = app();
        keys(&mut a, "vjio");
        assert!(a.editing.is_none());
        assert_eq!(a.sheet.rows(), 6);
    }

    #[test]
    fn mouse_selection_becomes_visual() {
        let mut a = app();
        a.sel = (3, 1);
        a.sync_visual();
        assert_eq!(a.visual, Visual::Cells);
        keys(&mut a, "y");
        assert!(matches!(a.register, Some(Register::Block(ref b)) if b.len() == 3));
    }
    /// Like `app()` but with 6 columns.
    fn wide_app() -> App {
        let mut a = app();
        a.sheet.ensure(5, 5);
        a.widths = vec![100.0; 6];
        a
    }

    #[test]
    fn leader_number_jumps_to_column() {
        let mut a = wide_app();
        keys(&mut a, "jj 3");
        assert_eq!(a.sel, (3, 2)); // row kept, third column
        keys(&mut a, " 9");
        assert_eq!(a.sel, (3, 5)); // past the end: last column
        keys(&mut a, " 1");
        assert_eq!(a.sel, (3, 0));
        assert!(a.vim_pending.is_none());
    }

    #[test]
    fn holding_space_jumps_repeatedly() {
        let mut a = wide_app();
        keys(&mut a, "   "); // Space plus key repeats
        assert_eq!(a.vim_pending, Some(LEADER));
        a.space_down = true;
        keys(&mut a, "3  5 ");
        assert_eq!(a.sel, (1, 4));
        keys(&mut a, "2");
        assert_eq!(a.sel, (1, 1));
        a.space_down = false;
        a.leader_released();
        assert!(a.vim_pending.is_none());
        keys(&mut a, "j");
        assert_eq!(a.sel, (2, 1)); // next key works normally
    }

    #[test]
    fn tapping_space_still_waits_after_release() {
        let mut a = wide_app();
        keys(&mut a, " ");
        a.leader_released(); // tap: released before any digit
        keys(&mut a, "4");
        assert_eq!(a.sel, (1, 3));
        assert!(a.vim_pending.is_none());
    }

    #[test]
    fn leader_s_sorts_by_current_column() {
        let mut a = app(); // column A: 1..5
        keys(&mut a, " S");
        assert_eq!(col_a(&a), ["5", "4", "3", "2", "1"]);
        keys(&mut a, " s");
        assert_eq!(col_a(&a), ["1", "2", "3", "4", "5"]);
        assert_eq!(a.sheet.get(0, 0), "h"); // header stays
        keys(&mut a, "u");
        assert_eq!(col_a(&a), ["5", "4", "3", "2", "1"]);
    }

    #[test]
    fn gx_opens_the_link_in_the_cell() {
        let mut a = app();
        a.sheet.set(
            1,
            1,
            "RYM: https://rateyourmusic.com/release/album/x.".into(),
        );
        keys(&mut a, "gx");
        assert!(a.last_opened.is_none()); // column A has no link
        keys(&mut a, "lgx");
        assert_eq!(
            a.last_opened.as_deref(),
            Some("https://rateyourmusic.com/release/album/x")
        );
    }

    #[test]
    fn yl_yanks_one_cell_and_p_pastes_it() {
        let mut a = app();
        keys(&mut a, "ylGp");
        assert_eq!(col_a(&a), ["1", "2", "3", "4", "1"]);
        assert_eq!(a.clipboard_out.as_deref(), Some("1"));
        assert!(a.yank_flash.is_some());
    }
    #[test]
    fn leader_then_other_key_does_nothing() {
        let mut a = wide_app();
        keys(&mut a, " j");
        assert_eq!(a.sel, (1, 0)); // j was swallowed by the leader
        keys(&mut a, " 0");
        assert_eq!(a.sel, (1, 0));
        keys(&mut a, "j");
        assert_eq!(a.sel, (2, 0)); // and normal keys work again after
    }

    #[test]
    fn leader_extends_in_visual_and_counts_still_work() {
        let mut a = wide_app();
        keys(&mut a, "v 4");
        assert_eq!(a.range(), (1, 0, 1, 3));
        keys(&mut a, "v3j");
        assert_eq!(a.sel, (4, 3));
    }

    #[test]
    fn a_opens_column_right_and_names_it() {
        let mut a = app();
        keys(&mut a, "jaGenre");
        a.commit_edit();
        assert_eq!(a.sheet.cols(), 3);
        assert_eq!(a.sheet.get(0, 1), "Genre");
        assert_eq!(a.sheet.get(0, 2), "x"); // old column B shifted right
        assert_eq!(a.sel, (0, 1));
        assert_eq!(a.widths.len(), 3);
        keys(&mut a, "uu");
        assert_eq!(a.sheet.cols(), 2);
    }
    /// Header row as a vector, e.g. ["A", "B", "C"].
    fn headers(a: &App) -> Vec<String> {
        (0..a.sheet.cols())
            .map(|c| a.sheet.get(0, c).to_owned())
            .collect()
    }

    /// 3 columns with headers A, B, C and one data row a, b, c.
    fn abc_app() -> App {
        let mut a = App::blank();
        a.sheet.restore(vec![
            vec!["A".into(), "B".into(), "C".into()],
            vec!["a".into(), "b".into(), "c".into()],
        ]);
        a.widths = vec![100.0, 200.0, 300.0];
        a.select((1, 0));
        a
    }

    #[test]
    fn dc_then_p_moves_a_column() {
        let mut a = abc_app();
        keys(&mut a, "dc"); // delete A
        assert_eq!(headers(&a), ["B", "C"]);
        assert_eq!(a.widths, [200.0, 300.0]);
        keys(&mut a, "p"); // paste to the right of B
        assert_eq!(headers(&a), ["B", "A", "C"]);
        assert_eq!(a.sheet.get(1, 1), "a");
        assert_eq!(a.widths, [200.0, 100.0, 300.0]); // width travels with it
        assert_eq!(a.sel, (1, 1));
    }

    #[test]
    fn capital_p_pastes_column_left() {
        let mut a = abc_app();
        keys(&mut a, "$dcP"); // delete C, paste left of B
        assert_eq!(headers(&a), ["A", "C", "B"]);
    }

    #[test]
    fn count_dc_and_refuses_all() {
        let mut a = abc_app();
        keys(&mut a, "3dc");
        assert_eq!(a.sheet.cols(), 3); // would delete every column
        keys(&mut a, "2dc");
        assert_eq!(headers(&a), ["C"]);
        keys(&mut a, "u");
        assert_eq!(headers(&a), ["A", "B", "C"]);
    }

    #[test]
    fn yc_then_p_duplicates_a_column() {
        let mut a = abc_app();
        keys(&mut a, "lycp");
        assert_eq!(headers(&a), ["A", "B", "B", "C"]);
        assert!(a.clipboard_out.as_deref() == Some("B\nb"));
        assert!(a.yank_flash.is_some());
    }

    #[test]
    fn yank_sets_flash_over_rows() {
        let mut a = app();
        keys(&mut a, "2yy");
        let (r0, c0, r1, c1, _) = a.yank_flash.unwrap();
        assert_eq!((r0, c0, r1, c1), (1, 0, 2, 1));
    }

    #[test]
    fn unknown_keys_do_nothing() {
        let mut a = app();
        let before = a.sheet.snapshot();
        keys(&mut a, "qwezv");
        assert_eq!(a.sheet.snapshot(), before);
        assert!(a.editing.is_none());
    }
}
