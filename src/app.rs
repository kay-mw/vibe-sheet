//! The app's state and behaviour: the active sheet, selection, Vim commands,
//! undo, search, tabs and rules. Nothing here knows about the UI toolkit;
//! `ui.rs` draws this state and feeds key presses and clicks back in.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::keys::{Field, Key, KeyPress};
use crate::rules;
use crate::sheet::{Sheet, col_name, first_link};

mod scroll;
mod workbook;
use workbook::Doc;
pub use workbook::NamePrompt;

pub const ROW_H: f32 = 28.0;
pub const HEADER_H: f32 = 32.0;
pub const PAD_X: f32 = 8.0;
pub const MIN_COL_W: f32 = 48.0;
pub const FONT_SIZE: f32 = 14.0;

/// How long the "Saved…" style messages stay in the status bar.
pub const FLASH_TIME: Duration = Duration::from_secs(4);
/// How long highlight-on-yank takes to fade.
pub const YANK_TIME: Duration = Duration::from_millis(350);

pub type Cell = (usize, usize);

/// `zz` / `zt` / `zb`: where to put the cursor row in the view.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Center,
    Top,
    Bottom,
}

/// A file dialog the app wants the UI to show.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dialog {
    Open,
    OpenFolder,
    SaveAs,
}

/// An answer to the unsaved-changes question.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Choice {
    Save,
    Discard,
    Cancel,
}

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

pub struct Editor {
    pub field: Field,
    /// Highlighted dropdown entry, and the text it was picked for (typing
    /// more clears the highlight).
    pub pick: Option<usize>,
    pub pick_for: String,
}

pub struct SearchPrompt {
    pub field: Field,
    pub forward: bool,
    /// Where the cursor was when `/` was pressed; Esc goes back here.
    origin: (Cell, Cell),
    /// The query incremental search last jumped for.
    applied: String,
}

/// Does `cell` contain `query`? Case-insensitive unless the query has a
/// capital letter (Vim's smartcase). `query_lower` is `query` lowercased.
pub fn cell_matches(cell: &str, query: &str, query_lower: &str) -> bool {
    if query.is_empty() {
        false
    } else if query.chars().any(char::is_uppercase) {
        cell.contains(query)
    } else {
        cell.to_lowercase().contains(query_lower)
    }
}

/// Vim leader key, as in most Neovim setups: Space.
pub const LEADER: char = ' ';

/// Vim visual mode.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Visual {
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
pub enum Pending {
    Quit,
    CloseTab(usize),
}

pub struct App {
    pub sheet: Sheet,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub widths: Vec<f32>,
    pub needs_autofit: bool,
    /// The cursor cell (row, col); row 0 is the header.
    pub sel: Cell,
    /// The other corner of the selected range. Equal to `sel` for a single cell.
    pub anchor: Cell,
    pub editing: Option<Editor>,
    undo: Vec<Op>,
    redo: Vec<Op>,
    /// The cursor moved: scroll it into view (done once the view size is known).
    pub scroll_to_sel: bool,
    /// A status-bar message: text, when it was shown, and whether it's good news.
    pub flash: Option<(String, Instant, bool)>,
    /// Vim: first key of a two-key command (`g`, `d`, `y`) waiting for its second.
    pub vim_pending: Option<char>,
    pub visual: Visual,
    /// Space is physically held down (hold-Space leader use).
    pub space_down: bool,
    /// A leader command ran while Space was held; releasing Space ends it.
    leader_used: bool,
    /// Vim: count typed before a command, e.g. the 5 in `5j`. 0 = none.
    pub vim_count: usize,
    register: Option<Register>,
    /// Text the app wants on the system clipboard; the UI puts it there.
    pub clipboard_out: Option<String>,
    /// Cells just yanked, flashed briefly: (top, left, bottom, right, start time).
    pub yank_flash: Option<(usize, usize, usize, usize, Instant)>,
    /// The `/` or `?` command line, while it's open.
    pub search: Option<SearchPrompt>,
    /// Last confirmed search, for `n` / `N`.
    pub last_search: Option<(String, bool)>,
    /// Highlight matches of the last search (cleared with Esc, like `:noh`).
    pub hl_search: bool,
    pub pending: Option<Pending>,
    /// Quitting is fine now (everything saved, or the user said discard).
    pub allow_close: bool,
    /// A file dialog the UI should open.
    pub dialog: Option<Dialog>,
    /// Every open sheet. `tabs[active]` is a placeholder: the active sheet's
    /// state lives in the fields above (see `workbook.rs`).
    tabs: Vec<Doc>,
    pub active: usize,
    /// Folder opened as a workbook, where new sheets go.
    pub folder: Option<PathBuf>,
    /// The "new sheet" name prompt, while it's open.
    pub naming: Option<NamePrompt>,
    /// When the last edit happened, for autosave.
    last_edit: Option<Instant>,
    /// Column rules from `vibe-sheet.toml`.
    pub rules: rules::Store,
    /// The last link opened (handy for tests; the browser does the rest).
    pub last_opened: Option<String>,
    /// How far the grid is scrolled (x, y), in pixels.
    pub scroll: (f32, f32),
    /// Size of the grid's area on screen (header and row numbers included).
    pub view: (f32, f32),
    /// `zz` / `zt` / `zb`: where to put the cursor row once the view is known.
    pub scroll_align: Option<Align>,
}

impl App {
    /// Files and/or folders; a folder opens every CSV in it as a tab. A path
    /// that doesn't exist yet starts a blank sheet that saves there.
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let mut app = Self::blank();
        app.open_args(paths);
        app
    }

    pub fn blank() -> Self {
        Self {
            sheet: Sheet::new_blank(),
            path: None,
            dirty: false,
            widths: Vec::new(),
            needs_autofit: true,
            sel: (1, 0),
            anchor: (1, 0),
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
            dialog: None,
            tabs: vec![Doc::new(Sheet::new_blank(), None)],
            active: 0,
            folder: None,
            naming: None,
            last_edit: None,
            rules: rules::Store::default(),
            last_opened: None,
            scroll: (0.0, 0.0),
            view: (0.0, 0.0),
            scroll_align: None,
        }
    }

    // ---------------------------------------------------------------- files

    /// Save the active sheet. Without a file yet (or with `save_as`) this
    /// asks the UI for a save dialog, which calls `save_to` when it's done.
    pub fn save(&mut self, save_as: bool) -> bool {
        match (&self.path, save_as) {
            (Some(p), false) => self.save_to(p.clone()),
            _ => {
                self.dialog = Some(Dialog::SaveAs);
                false
            }
        }
    }

    pub fn save_to(&mut self, path: PathBuf) -> bool {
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

    /// Ctrl+O: pick a file (the UI shows the dialog) and open it as a tab.
    pub fn open_dialog(&mut self) {
        self.commit_edit();
        self.dialog = Some(Dialog::Open);
    }

    /// Ctrl+Shift+O: open a folder, one tab per CSV in it.
    pub fn open_folder_dialog(&mut self) {
        self.commit_edit();
        self.dialog = Some(Dialog::OpenFolder);
    }

    pub fn file_name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map_or_else(
            || "untitled.csv".into(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    pub fn flash(&mut self, msg: String, ok: bool) {
        self.flash = Some((msg, Instant::now(), ok));
    }

    /// The window title.
    pub fn title(&self) -> String {
        format!(
            "{}{} — vibe-sheet",
            if self.dirty { "• " } else { "" },
            self.file_name()
        )
    }

    // ---------------------------------------------------------------- selection

    /// Selected range as (top, left, bottom, right), inclusive.
    pub fn range(&self) -> (usize, usize, usize, usize) {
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

    pub fn is_multi(&self) -> bool {
        let (r0, c0, r1, c1) = self.range();
        r0 != r1 || c0 != c1
    }

    /// Select a single cell (leaving visual mode).
    pub fn select(&mut self, cell: Cell) {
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
    pub fn leader_released(&mut self) {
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
    pub fn sync_visual(&mut self) {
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
    pub fn sync_widths(&mut self) {
        if self.widths.len() != self.sheet.cols() {
            self.widths.resize(self.sheet.cols(), 140.0);
        }
    }

    /// `gx` / Ctrl+click: open the first link in the cursor's cell in the
    /// default browser.
    pub fn open_link_in_cell(&mut self) {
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
    pub fn vim_command(&mut self, ch: char) {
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
            (Some('z'), 't') => self.scroll_align = Some(Align::Top),
            (Some('z'), 'b') => self.scroll_align = Some(Align::Bottom),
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
                self.yank_flash = Some((r, c, r, c, Instant::now()));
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
                    ed.field.cursor = 0;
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
                    self.yank_flash = Some((r, c, r, c, Instant::now()));
                    self.set_cell(r, c, String::new());
                }
            }
            (None, '/' | '?') => {
                self.search = Some(SearchPrompt {
                    field: Field::default(),
                    forward: ch == '/',
                    origin: (self.sel, self.anchor),
                    applied: String::new(),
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

    /// Keys while the `/` command line is open.
    fn search_key(&mut self, k: &KeyPress) {
        if k.is(Key::Escape) {
            self.cancel_search();
        } else if k.is(Key::Enter) {
            self.confirm_search();
        } else if let Some(s) = &mut self.search {
            if k.is(Key::Backspace) && s.field.text.is_empty() {
                // Like Vim: backspace on an empty command line closes it.
                self.cancel_search();
                return;
            }
            s.field.key(k);
            self.update_incsearch();
        }
    }

    /// Esc on the command line: back to where the search started.
    pub fn cancel_search(&mut self) {
        if let Some(s) = self.search.take() {
            (self.sel, self.anchor) = s.origin;
            self.scroll_to_sel = true;
        }
    }

    /// Enter on the command line: jump to the match and remember the search.
    fn confirm_search(&mut self) {
        let Some(s) = self.search.take() else { return };
        // Like Vim: an empty search repeats the last one.
        let query = if s.field.text.is_empty() {
            match &self.last_search {
                Some((q, _)) => q.clone(),
                None => return,
            }
        } else {
            s.field.text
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
        if s.field.text == s.applied {
            return;
        }
        s.applied = s.field.text.clone();
        let (query, forward, origin) = (s.field.text.clone(), s.forward, s.origin);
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
            self.yank_flash = Some((r0, 0, r1 - 1, last_col, Instant::now()));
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
        self.yank_flash = Some((0, c0, last_row, c1 - 1, Instant::now()));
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
        self.yank_flash = Some((r0, c0, r1, c1, Instant::now()));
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

    pub fn range_as_tsv(&self) -> String {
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

    pub fn undo(&mut self) {
        if let Some(op) = self.undo.pop() {
            let inv = self.apply(op);
            self.redo.push(inv);
            self.after_history_move();
        }
    }

    pub fn redo(&mut self) {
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

    pub fn clear_range(&mut self) {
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

    pub fn insert_row(&mut self, at: usize) {
        self.checkpoint();
        let at = at.max(1);
        self.sheet.insert_row(at);
        self.select((at, self.sel.1));
    }

    /// Delete every row in the selection (never the header).
    pub fn delete_rows(&mut self) {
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

    pub fn insert_col(&mut self, at: usize) {
        self.checkpoint();
        self.sheet.insert_col(at);
        let at = at.min(self.widths.len());
        self.widths.insert(at, 140.0);
        self.select((self.sel.0, at));
    }

    /// Delete every column in the selection (at least one must remain).
    pub fn delete_cols(&mut self) {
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

    pub fn sort(&mut self, c: usize, ascending: bool) {
        let order = self
            .column_rule(c)
            .and_then(|r| r.one_of().map(<[String]>::to_vec));
        self.checkpoint();
        self.sheet.sort_by_col(c, ascending, order.as_deref());
    }

    /// Paste clipboard text. Tab/newline separated text (e.g. copied from
    /// another spreadsheet) fills a block starting at the top-left of the
    /// selection; a single value pasted over a range fills the whole range.
    fn paste_cells(&mut self, text: &str) {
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

    pub fn start_edit(&mut self, initial: Option<String>) {
        self.visual = Visual::Off;
        self.anchor = self.sel;
        let buf = initial.unwrap_or_else(|| self.sheet.get(self.sel.0, self.sel.1).to_owned());
        self.editing = Some(Editor {
            field: Field::new(buf),
            pick: None,
            pick_for: String::new(),
        });
    }

    /// Close the editor and keep what was typed. Used when the edit ends
    /// implicitly (clicking elsewhere, switching tabs…): a value that breaks
    /// the column's rules is still kept, never thrown away, and the cell gets
    /// a red underline until it's fixed.
    pub fn commit_edit(&mut self) {
        let Some(ed) = self.editing.take() else {
            return;
        };
        let (r, c) = self.sel;
        let value = match self.column_rule(c).filter(|_| r > 0) {
            Some(rule) => match rule.check(&ed.field.text) {
                Ok(v) => v,
                Err(why) => {
                    self.flash(format!("Kept, but {} {why}", self.column_title(c)), false);
                    ed.field.text
                }
            },
            None => ed.field.text,
        };
        self.set_cell(r, c, value);
    }

    /// Enter / Tab / Esc: take the highlighted dropdown entry (with
    /// `take_pick`), then check the value against the column's rules. If it's
    /// not allowed, say why and keep the editor open. Returns whether the edit
    /// was committed.
    pub fn try_commit_edit(&mut self, take_pick: bool) -> bool {
        if take_pick
            && let Some(choice) = self.picked_completion()
            && let Some(ed) = &mut self.editing
        {
            ed.field.text = choice;
        }
        let Some(ed) = &self.editing else {
            return true;
        };
        let (r, c) = self.sel;
        if r > 0
            && let Some(rule) = self.column_rule(c)
            && let Err(why) = rule.check(&ed.field.text)
        {
            self.flash(format!("{} {why}", self.column_title(c)), false);
            return false;
        }
        self.commit_edit();
        true
    }

    /// A column's header, or its letter if the header is empty.
    pub fn column_title(&self, c: usize) -> String {
        match self.sheet.get(0, c).trim() {
            "" => format!("Column {}", col_name(c)),
            h => h.to_owned(),
        }
    }

    /// Where this sheet's `vibe-sheet.toml` would be.
    pub fn rules_folder(&self) -> Option<PathBuf> {
        self.path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .or_else(|| self.folder.clone())
    }

    /// The rule for every column of the active sheet (by header).
    pub fn column_rules(&self) -> Vec<Option<rules::ColumnRule>> {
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
    pub fn current_completions(&self) -> Vec<String> {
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
        rules::completions(rule.as_ref(), column, &ed.field.text)
    }

    /// The dropdown entry Enter/Tab would take: the highlighted one, or for a
    /// list column the best match for what's typed.
    fn picked_completion(&self) -> Option<String> {
        let ed = self.editing.as_ref()?;
        let options = self.current_completions();
        match ed.pick {
            Some(i) if ed.pick_for == ed.field.text => options.get(i).cloned(),
            _ => {
                let list = self
                    .column_rule(self.sel.1)
                    .is_some_and(|r| r.one_of().is_some());
                (list && !ed.field.text.trim().is_empty())
                    .then(|| options.into_iter().next())
                    .flatten()
            }
        }
    }

    /// Ctrl+n / Ctrl+p / arrows move the highlight in the dropdown. Returns
    /// whether the key was used.
    fn dropdown_key(&mut self, k: &KeyPress) -> bool {
        let down = k.is_ctrl('n', false) || k.is(Key::Down);
        let up = k.is_ctrl('p', false) || k.is(Key::Up);
        if !(down || up) {
            return false;
        }
        let options = self.current_completions();
        if options.is_empty() {
            return false;
        }
        let Some(ed) = &mut self.editing else {
            return false;
        };
        let n = options.len();
        let current = ed.pick.filter(|_| ed.pick_for == ed.field.text);
        ed.pick = Some(match (current, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
        ed.pick_for = ed.field.text.clone();
        true
    }

    pub fn undo_available(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn redo_available(&self) -> bool {
        !self.redo.is_empty()
    }

    /// A dropdown entry was clicked.
    pub fn choose_completion(&mut self, choice: String) {
        if let Some(ed) = &mut self.editing {
            ed.field = Field::new(choice);
        }
        self.try_commit_edit(false);
    }

    // ---------------------------------------------------------------- input

    /// Rows that fit in the view, for Page Up / Page Down and Ctrl+d / Ctrl+u.
    fn page_rows(&self) -> isize {
        (((self.view.1 - HEADER_H) / ROW_H) as isize - 1).max(1)
    }

    /// Clipboard text arrived (Ctrl+V): into whatever has the keyboard.
    pub fn paste_text(&mut self, text: &str) {
        if let Some(p) = &mut self.naming {
            p.field.insert(text);
        } else if let Some(s) = &mut self.search {
            s.field.insert(text);
            self.update_incsearch();
        } else if let Some(ed) = &mut self.editing {
            ed.field.insert(text);
        } else if self.pending.is_none() {
            self.paste_cells(text);
        }
    }

    /// Ctrl+C: copy the selection (as tab-separated text).
    pub fn copy(&mut self) {
        if self.editing.is_none() && self.search.is_none() && self.naming.is_none() {
            self.clipboard_out = Some(self.range_as_tsv());
        }
    }

    /// Ctrl+X: copy the selection, then clear it.
    pub fn cut(&mut self) {
        if self.editing.is_none() && self.search.is_none() && self.naming.is_none() {
            self.clipboard_out = Some(self.range_as_tsv());
            self.clear_range();
        }
    }

    /// Space was let go (for hold-Space leader commands).
    pub fn key_up(&mut self, key: Key) {
        if key == Key::Space {
            self.space_down = false;
            self.leader_released();
        }
    }

    /// One key press, from the keyboard.
    pub fn key_down(&mut self, k: &KeyPress) {
        self.sync_widths();
        self.handle_key(k);
        self.sync_visual();
    }

    fn handle_key(&mut self, k: &KeyPress) {
        // The unsaved-changes question: s / Enter saves, d discards, Esc cancels.
        if self.pending.is_some() {
            let choice = match k.key {
                Key::Escape => Choice::Cancel,
                Key::Enter | Key::Char('s') => Choice::Save,
                Key::Char('d') => Choice::Discard,
                _ => return,
            };
            self.resolve_pending(choice);
            return;
        }
        if let Some(prompt) = &mut self.naming {
            if k.is(Key::Escape) {
                self.naming = None;
            } else if k.is(Key::Enter) {
                let name = prompt.field.text.clone();
                self.naming = None;
                self.new_named_sheet(&name);
            } else {
                prompt.field.key(k);
            }
            return;
        }

        // File shortcuts work in every mode.
        if k.is_ctrl('s', true) {
            self.commit_edit();
            self.save(true);
            return;
        }
        if k.is_ctrl('s', false) {
            self.commit_edit();
            self.save(false);
            return;
        }
        if k.is_ctrl('o', true) {
            self.open_folder_dialog();
            return;
        }
        if k.is_ctrl('o', false) {
            self.open_dialog();
            return;
        }
        if k.is_ctrl('n', false) && self.editing.is_none() {
            self.new_untitled_tab();
            return;
        }

        if self.search.is_some() {
            self.search_key(k);
            return;
        }

        if self.editing.is_some() {
            self.editor_key(k);
            return;
        }

        self.normal_key(k);
    }

    /// Keys while a cell is being edited.
    fn editor_key(&mut self, k: &KeyPress) {
        if self.dropdown_key(k) {
            return;
        }
        // Enter/Tab/Esc first take a highlighted dropdown entry, then check
        // the value against the column's rules. If it's not allowed, the
        // editor stays open with a message.
        match k.key {
            // Like Vim: Esc keeps what you typed and returns to normal mode.
            Key::Escape => {
                self.try_commit_edit(false);
            }
            Key::Enter if k.shift => {
                if self.try_commit_edit(true) {
                    self.move_sel(-1, 0, false);
                }
            }
            Key::Enter if !k.ctrl => {
                if self.try_commit_edit(true) {
                    if self.sel.0 + 1 == self.sheet.rows() {
                        // Enter on the last row grows the sheet: quick data entry.
                        self.insert_row(self.sel.0 + 1);
                    } else {
                        self.move_sel(1, 0, false);
                    }
                }
            }
            Key::Tab if k.shift => {
                if self.try_commit_edit(true) {
                    self.move_sel(0, -1, false);
                }
            }
            Key::Tab => {
                if self.try_commit_edit(true) {
                    self.move_sel(0, 1, false);
                }
            }
            // Copy / cut the selected text (Ctrl+A first).
            Key::Char(ch @ ('c' | 'x')) if k.ctrl && !k.alt => {
                if let Some(ed) = &mut self.editing
                    && let Some(text) = ed.field.selection()
                {
                    self.clipboard_out = Some(text.to_owned());
                    if ch == 'x' {
                        ed.field.clear();
                    }
                }
            }
            _ => {
                if let Some(ed) = &mut self.editing {
                    ed.field.key(k);
                }
            }
        }
    }

    /// Keys in normal and visual mode.
    fn normal_key(&mut self, k: &KeyPress) {
        let (rows, cols) = (self.sheet.rows() as isize, self.sheet.cols() as isize);
        let (r, c) = (self.sel.0 as isize, self.sel.1 as isize);
        let page = self.page_rows();
        let jump = k.ctrl;
        let ext = k.shift || self.visual != Visual::Off;

        if k.ctrl && !k.alt {
            match k.key {
                Key::Char('z') if k.shift => return self.redo(),
                Key::Char('y') | Key::Char('r') => return self.redo(),
                Key::Char('z') => return self.undo(),
                Key::Char('a') => {
                    self.anchor = (self.sheet.rows() - 1, self.sheet.cols() - 1);
                    self.sel = (0, 0);
                    return;
                }
                Key::Char('c') => return self.copy(),
                Key::Char('x') => return self.cut(),
                // Vim-style half-page scrolling.
                Key::Char('d') => return self.move_sel(page / 2, 0, ext),
                Key::Char('u') => return self.move_sel(-page / 2, 0, ext),
                Key::Enter => return self.insert_row(self.sel.0 + 1),
                Key::Delete => return self.delete_rows(),
                // Ctrl+Tab / Ctrl+PageDown: next sheet (and Shift / PageUp: previous).
                Key::Tab => return self.cycle_tab(!k.shift),
                Key::PageDown => return self.cycle_tab(true),
                Key::PageUp => return self.cycle_tab(false),
                _ => {}
            }
        }

        match k.key {
            Key::Up => self.move_sel(if jump { -r } else { -1 }, 0, ext),
            Key::Down => self.move_sel(if jump { rows } else { 1 }, 0, ext),
            Key::Left => self.move_sel(0, if jump { -c } else { -1 }, ext),
            Key::Right => self.move_sel(0, if jump { cols } else { 1 }, ext),
            Key::Tab if k.shift => self.move_sel(0, -1, false),
            Key::Tab => self.move_sel(0, 1, false),
            Key::PageUp => self.move_sel(-page, 0, ext),
            Key::PageDown => self.move_sel(page, 0, ext),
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
            Key::Enter | Key::F2 => self.start_edit(None),
            Key::Delete | Key::Backspace => self.clear_range(),
            Key::Space if !k.ctrl && !k.alt => {
                self.space_down = true;
                self.vim_command(LEADER);
            }
            // Normal mode: letters are Vim commands, never cell input.
            _ => {
                if let Some(text) = k.typed_text() {
                    for ch in text.to_owned().chars() {
                        self.vim_command(ch);
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------------- ui

    /// Fit every column to its contents. `measure` gives a text's width in
    /// pixels (the UI supplies it, since only it knows the font).
    pub fn autofit(&mut self, measure: &dyn Fn(&str) -> f32) {
        let sample = self.sheet.rows().min(2000);
        self.widths = (0..self.sheet.cols())
            .map(|c| self.measure_col(measure, c, sample))
            .collect();
        self.needs_autofit = false;
    }

    pub fn measure_col(&self, measure: &dyn Fn(&str) -> f32, c: usize, sample: usize) -> f32 {
        let widest = (0..sample)
            .map(|r| {
                let text = self.sheet.get(r, c);
                if text.is_empty() {
                    0.0
                } else {
                    measure(text.lines().next().unwrap_or(""))
                }
            })
            .fold(0.0, f32::max);
        (widest + 2.0 * PAD_X + 14.0).clamp(MIN_COL_W + 32.0, 380.0)
    }

    /// The question the unsaved-changes dialog asks.
    pub fn pending_question(&self) -> Option<String> {
        Some(match self.pending.as_ref()? {
            Pending::Quit => {
                let n = (0..self.tab_count()).filter(|&i| self.tab_dirty(i)).count();
                if n == 1 {
                    "Save your changes before quitting?".to_owned()
                } else {
                    format!("Save changes to {n} sheets before quitting?")
                }
            }
            Pending::CloseTab(i) => format!("Save changes to {}?", self.tab_label(*i)),
        })
    }

    /// The unsaved-changes dialog was answered.
    pub fn resolve_pending(&mut self, choice: Choice) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        match (choice, pending) {
            (Choice::Save, Pending::Quit) if self.save_all() => {
                self.allow_close = true;
            }
            (Choice::Discard, Pending::Quit) => self.allow_close = true,
            (Choice::Save, Pending::CloseTab(i)) => {
                self.switch_tab(i);
                if self.save(false) {
                    self.force_close_tab(i);
                }
            }
            (Choice::Discard, Pending::CloseTab(i)) => self.force_close_tab(i),
            _ => {}
        }
    }
}

pub fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{x:.0}")
    } else {
        let s = format!("{x:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Byte ranges of `query` in `text`, with the same smartcase rule as
/// [`cell_matches`]. `query_lower` is `query` lowercased.
pub fn match_spans(text: &str, query: &str, query_lower: &str) -> Vec<(usize, usize)> {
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

#[cfg(test)]
mod vim_tests_support {
    use super::App;

    /// Type keys in normal mode (or into an open editor / search line).
    pub fn keys(app: &mut App, s: &str) {
        for ch in s.chars() {
            if let Some(ed) = &mut app.editing {
                ed.field.insert(&ch.to_string());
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
            (1..a.sheet.rows())
                .map(|r| a.sheet.get(r, 1).to_owned())
                .collect()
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
        a.editing.as_mut().unwrap().field = Field::new("10".into());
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
                Some(ed) => ed.field.insert(&ch.to_string()),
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
        assert_eq!(a.editing.as_ref().unwrap().field.cursor, 0);
        a.editing = None;
        keys(&mut a, "A");
        let ed = a.editing.as_ref().unwrap();
        assert_eq!(ed.field.cursor, ed.field.text.len());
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
        a.search.as_mut().unwrap().field = Field::new(query.into());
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
        a.search.as_mut().unwrap().field = Field::new("hot".into());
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

#[cfg(test)]
mod key_tests {
    use super::*;

    fn press(a: &mut App, k: KeyPress) {
        a.key_down(&k);
    }

    fn typed(a: &mut App, s: &str) {
        for ch in s.chars() {
            press(a, KeyPress::typed(ch));
        }
    }

    fn app() -> App {
        let mut a = App::blank();
        a.sheet.restore(vec![
            vec!["Album".into(), "Rating".into()],
            vec!["Kid A".into(), "10".into()],
            vec!["OK Computer".into(), "9".into()],
        ]);
        a.select((1, 0));
        a.view = (800.0, 600.0);
        a
    }

    #[test]
    fn insert_type_enter_commits_and_moves_down() {
        let mut a = app();
        typed(&mut a, "A"); // append
        typed(&mut a, "!");
        press(&mut a, KeyPress::new(Key::Enter));
        assert!(a.editing.is_none());
        assert_eq!(a.sheet.get(1, 0), "Kid A!");
        assert_eq!(a.sel, (2, 0));
        // Esc in normal mode is harmless; u undoes the edit.
        press(&mut a, KeyPress::new(Key::Escape));
        typed(&mut a, "u");
        assert_eq!(a.sheet.get(1, 0), "Kid A");
    }

    #[test]
    fn editor_keys_move_the_text_cursor() {
        let mut a = app();
        typed(&mut a, "I");
        typed(&mut a, "The ");
        press(&mut a, KeyPress::new(Key::End));
        press(&mut a, KeyPress::new(Key::Backspace));
        press(&mut a, KeyPress::new(Key::Escape));
        assert_eq!(a.sheet.get(1, 0), "The Kid ");
    }

    #[test]
    fn search_through_the_keyboard() {
        let mut a = app();
        typed(&mut a, "/ok");
        assert_eq!(a.sel, (2, 0)); // incremental
        press(&mut a, KeyPress::new(Key::Enter));
        assert!(a.search.is_none());
        assert_eq!(a.last_search, Some(("ok".into(), true)));
        typed(&mut a, "gg/zzz");
        press(&mut a, KeyPress::new(Key::Escape));
        assert_eq!(a.sel, (0, 0)); // Esc goes back
    }

    #[test]
    fn ctrl_o_opens_files_and_with_shift_a_folder() {
        let mut a = app();
        press(&mut a, KeyPress::ctrl(Key::Char('o')));
        assert_eq!(a.dialog.take(), Some(Dialog::Open));
        let folder = KeyPress {
            shift: true,
            ..KeyPress::ctrl(Key::Char('o'))
        };
        press(&mut a, folder);
        assert_eq!(a.dialog.take(), Some(Dialog::OpenFolder));
    }

    #[test]
    fn ctrl_a_in_the_editor_selects_for_copy_replace_and_cut() {
        let mut a = app();
        typed(&mut a, "i");
        press(&mut a, KeyPress::ctrl(Key::Char('a')));
        press(&mut a, KeyPress::ctrl(Key::Char('c')));
        assert_eq!(a.clipboard_out.take().as_deref(), Some("Kid A"));
        typed(&mut a, "Amnesiac");
        assert_eq!(a.editing.as_ref().unwrap().field.text, "Amnesiac");
        // Nothing selected: Ctrl+C copies nothing.
        press(&mut a, KeyPress::ctrl(Key::Char('c')));
        assert!(a.clipboard_out.is_none());
        press(&mut a, KeyPress::ctrl(Key::Char('a')));
        press(&mut a, KeyPress::ctrl(Key::Char('x')));
        assert_eq!(a.clipboard_out.take().as_deref(), Some("Amnesiac"));
        assert_eq!(a.editing.as_ref().unwrap().field.text, "");
        assert!(a.editing.is_some()); // still editing
    }

    #[test]
    fn ctrl_shortcuts_are_not_vim_keys() {
        let mut a = app();
        press(&mut a, KeyPress::ctrl(Key::Char('c')));
        assert_eq!(a.clipboard_out.as_deref(), Some("Kid A"));
        let before = a.sel;
        press(&mut a, KeyPress::ctrl(Key::Char('j')));
        assert_eq!(a.sel, before); // not `j`
        press(&mut a, KeyPress::ctrl(Key::Char('d')));
        assert_eq!(a.sel, (2, 0)); // half page down, clamped
    }

    #[test]
    fn holding_space_then_digits_jumps_columns() {
        let mut a = app();
        press(&mut a, KeyPress::typed(' '));
        typed(&mut a, "2");
        assert_eq!(a.sel.1, 1);
        typed(&mut a, "1");
        assert_eq!(a.sel.1, 0); // still leader while held
        a.key_up(Key::Space);
        typed(&mut a, "j");
        assert_eq!(a.sel, (2, 0));
    }

    #[test]
    fn paste_goes_to_whatever_has_the_keyboard() {
        let mut a = app();
        typed(&mut a, "i");
        a.paste_text("x\ny");
        press(&mut a, KeyPress::new(Key::Escape));
        assert_eq!(a.sheet.get(1, 0), "Kid Ax y");
        a.paste_text("1\t2\n3\t4");
        assert_eq!(a.sheet.get(2, 1), "4");
    }

    #[test]
    fn unsaved_question_takes_keys() {
        let mut a = app();
        a.pending = Some(Pending::Quit);
        typed(&mut a, "j"); // ignored while asking
        assert_eq!(a.sel, (1, 0));
        typed(&mut a, "d");
        assert!(a.pending.is_none() && a.allow_close);
    }
}
