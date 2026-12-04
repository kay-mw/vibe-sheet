//! Multiple sheets as tabs. A workbook is just a folder of CSV files, one
//! sheet per file, so every sheet stays a plain CSV any tool can read.
//!
//! The rest of the app works on the *active* sheet's state, which lives in
//! `App`'s own fields (`sheet`, `sel`, `undo`, …). Switching tabs swaps that
//! state into `tabs[active]` and the new tab's state out of its slot. That
//! keeps all the editing and drawing code unaware of tabs.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, FontId, Id, Key, Rect, Sense, Stroke, pos2, vec2};

use super::{App, Cell, FONT_SIZE, Op, Pending, Visual, divider};
use crate::sheet::Sheet;
use crate::theme as t;

/// One sheet's state while it isn't the active tab.
pub(super) struct Doc {
    sheet: Sheet,
    path: Option<PathBuf>,
    dirty: bool,
    widths: Vec<f32>,
    needs_autofit: bool,
    sel: Cell,
    anchor: Cell,
    visual: Visual,
    undo: Vec<Op>,
    redo: Vec<Op>,
}

impl Doc {
    pub(super) fn new(sheet: Sheet, path: Option<PathBuf>) -> Self {
        let start = (1.min(sheet.rows() - 1), 0);
        Self {
            sheet,
            path,
            dirty: false,
            widths: Vec::new(),
            needs_autofit: true,
            sel: start,
            anchor: start,
            visual: Visual::Off,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    fn blank() -> Self {
        Self::new(Sheet::new_blank(), None)
    }

    fn name(&self) -> String {
        tab_name(self.path.as_deref())
    }
}

/// The `Space t` "name your new sheet" prompt.
pub(super) struct NamePrompt {
    buf: String,
    fresh: bool,
}

fn tab_name(path: Option<&Path>) -> String {
    path.and_then(|p| p.file_stem())
        .map_or_else(|| "untitled".into(), |s| s.to_string_lossy().into_owned())
}

fn is_table_file(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

impl App {
    // ------------------------------------------------------------ swapping

    /// Move the active sheet's state out of `App` into a `Doc`.
    fn take_active(&mut self) -> Doc {
        Doc {
            sheet: std::mem::replace(&mut self.sheet, Sheet::new_blank()),
            path: self.path.take(),
            dirty: std::mem::take(&mut self.dirty),
            widths: std::mem::take(&mut self.widths),
            needs_autofit: std::mem::take(&mut self.needs_autofit),
            sel: self.sel,
            anchor: self.anchor,
            visual: std::mem::replace(&mut self.visual, Visual::Off),
            undo: std::mem::take(&mut self.undo),
            redo: std::mem::take(&mut self.redo),
        }
    }

    /// Make `doc` the active sheet.
    fn put_active(&mut self, doc: Doc) {
        self.sheet = doc.sheet;
        self.path = doc.path;
        self.dirty = doc.dirty;
        self.widths = doc.widths;
        self.needs_autofit = doc.needs_autofit;
        self.sel = doc.sel;
        self.anchor = doc.anchor;
        self.visual = doc.visual;
        self.undo = doc.undo;
        self.redo = doc.redo;
        self.scroll_to_sel = true;
    }

    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(super) fn switch_tab(&mut self, i: usize) {
        if i == self.active || i >= self.tabs.len() {
            return;
        }
        self.commit_edit();
        self.cancel_search();
        self.dragging = None;
        self.yank_flash = None;
        let current = self.take_active();
        self.tabs[self.active] = current;
        let next = std::mem::replace(&mut self.tabs[i], Doc::blank());
        self.put_active(next);
        self.active = i;
    }

    /// `gt` / `gT` (wrapping), or `Ngt` to go to tab N.
    pub(super) fn cycle_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        let i = if forward {
            (self.active + 1) % n
        } else {
            (self.active + n - 1) % n
        };
        self.switch_tab(i);
    }

    /// Add a sheet as a new tab and switch to it. A lone untouched
    /// "untitled" tab (what you get at startup) is replaced instead.
    fn add_tab(&mut self, doc: Doc) {
        let pristine = self.tabs.len() == 1 && self.path.is_none() && !self.dirty;
        if pristine {
            self.put_active(doc);
            return;
        }
        self.tabs.push(Doc::blank());
        let i = self.tabs.len() - 1;
        self.tabs[i] = doc;
        self.switch_tab(i);
    }

    fn find_tab(&self, path: &Path) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| {
            let p = if i == self.active {
                self.path.as_deref()
            } else {
                self.tabs[i].path.as_deref()
            };
            p.is_some_and(|p| same_file(p, path))
        })
    }

    // ------------------------------------------------------------ opening

    /// Open a file as a tab (or switch to it if it's already open).
    pub(super) fn open_path(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.open_dir(&path);
            return;
        }
        if let Some(i) = self.find_tab(&path) {
            self.switch_tab(i);
            return;
        }
        match Sheet::load(&path) {
            Ok(sheet) => self.add_tab(Doc::new(sheet, Some(path))),
            Err(e) => self.flash(format!("Couldn't open {}: {e}", path.display()), false),
        }
    }

    /// Every CSV/TSV in a folder, as tabs in name order.
    fn open_dir(&mut self, dir: &Path) {
        let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| is_table_file(p))
                .collect(),
            Err(e) => {
                self.flash(format!("Couldn't open {}: {e}", dir.display()), false);
                return;
            }
        };
        files.sort();
        if files.is_empty() {
            self.folder = Some(dir.to_path_buf());
            self.flash(
                format!("No CSV files in {} yet. Space t makes one", dir.display()),
                false,
            );
            return;
        }
        let first = self.tabs.len();
        let had_pristine = self.tabs.len() == 1 && self.path.is_none() && !self.dirty;
        for f in files {
            self.open_path(f);
        }
        self.folder = Some(dir.to_path_buf());
        self.switch_tab(if had_pristine { 0 } else { first });
    }

    /// Startup: files and folders from the command line. A path that doesn't
    /// exist yet becomes a blank sheet that will save there.
    pub(super) fn open_args(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if p.exists() {
                self.open_path(p);
            } else {
                self.add_tab(Doc::new(Sheet::new_blank(), Some(p)));
            }
        }
        self.switch_tab(0);
    }

    /// Ctrl+N: a new untitled tab (Save asks where it goes).
    pub(super) fn new_untitled_tab(&mut self) {
        self.commit_edit();
        self.tabs.push(Doc::blank());
        self.switch_tab(self.tabs.len() - 1);
    }

    /// The folder new sheets go in: the folder that was opened, else the
    /// current sheet's folder, else the working directory.
    fn workbook_dir(&self) -> PathBuf {
        if let Some(f) = &self.folder {
            return f.clone();
        }
        let any_path = self
            .path
            .as_deref()
            .or_else(|| self.tabs.iter().find_map(|d| d.path.as_deref()));
        any_path
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    /// `Space t`: make `name.csv` next to the other sheets and open it.
    pub(super) fn new_named_sheet(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if name.contains(['/', '\\']) {
            self.flash("Sheet names can't contain slashes".into(), false);
            return;
        }
        let mut path = self.workbook_dir().join(name);
        if path.extension().is_none() {
            path.set_extension("csv");
        }
        if path.exists() {
            self.open_path(path);
            return;
        }
        let mut doc = Doc::new(Sheet::new_blank(), Some(path.clone()));
        // Create the file right away so it shows up next to the others.
        if let Err(e) = doc.sheet.save(&path) {
            self.flash(format!("Couldn't create {}: {e}", path.display()), false);
            return;
        }
        doc.sel = (0, 0); // start on the header: name your columns
        doc.anchor = (0, 0);
        self.add_tab(doc);
        self.flash(format!("Created {}", path.display()), true);
    }

    // ------------------------------------------------------------ closing

    pub(super) fn any_dirty(&self) -> bool {
        self.dirty
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, d)| i != self.active && d.dirty)
    }

    pub(super) fn tab_dirty(&self, i: usize) -> bool {
        if i == self.active {
            self.dirty
        } else {
            self.tabs[i].dirty
        }
    }

    pub(super) fn tab_label(&self, i: usize) -> String {
        if i == self.active {
            tab_name(self.path.as_deref())
        } else {
            self.tabs[i].name()
        }
    }

    /// Close a tab, asking first if it has unsaved changes.
    pub(super) fn close_tab(&mut self, i: usize) {
        if self.tab_dirty(i) {
            self.pending = Some(Pending::CloseTab(i));
        } else {
            self.force_close_tab(i);
        }
    }

    pub(super) fn force_close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            // Closing the last tab leaves an empty untitled sheet.
            self.editing = None;
            self.put_active(Doc::blank());
            return;
        }
        if i == self.active {
            self.editing = None;
            let neighbour = if i + 1 < self.tabs.len() {
                i + 1
            } else {
                i - 1
            };
            self.switch_tab(neighbour);
        }
        self.tabs.remove(i);
        if self.active > i {
            self.active -= 1;
        }
    }

    /// Save every sheet with unsaved changes. Returns false if any save
    /// failed or was cancelled.
    pub(super) fn save_all(&mut self) -> bool {
        let original = self.active;
        for i in 0..self.tabs.len() {
            if self.tab_dirty(i) {
                self.switch_tab(i);
                if !self.save(false) {
                    return false; // stay on the tab that needs attention
                }
            }
        }
        self.switch_tab(original);
        true
    }

    // ------------------------------------------------------------ ui

    /// Flat tabs under the toolbar, one per sheet, plus a `+`.
    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let h = ui.available_height();
        let font = FontId::proportional(FONT_SIZE);
        let mut switch_to = None;
        let mut close = None;
        ui.horizontal(|ui| {
            ui.set_min_height(h);
            for i in 0..self.tabs.len() {
                let active = i == self.active;
                let dirty = self.tab_dirty(i);
                let label = self.tab_label(i);
                let color = if active { t::TEXT } else { t::BAR_HINT };
                let galley = ui.painter().layout_no_wrap(label, font.clone(), color);
                let close_w = 22.0;
                let size = vec2(galley.size().x + 24.0 + close_w, h);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

                let bg = if active {
                    t::HEADER_BG
                } else if resp.hovered() {
                    t::BLACK5
                } else {
                    t::BAR_BG
                };
                ui.painter().rect_filled(rect, 0.0, bg);
                if active {
                    // Accent line along the top, like the cursor cell's border.
                    let top = Rect::from_min_size(rect.min, vec2(rect.width(), 2.0));
                    ui.painter().rect_filled(top, 0.0, t::ACCENT);
                }
                let text_pos = pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(text_pos, galley, color);

                // Close button, or a dot for unsaved changes (× on hover).
                let x_rect = Rect::from_center_size(
                    pos2(rect.right() - close_w / 2.0 - 4.0, rect.center().y),
                    vec2(18.0, 18.0),
                );
                let x = ui.interact(x_rect, Id::unique(("tab-close", i)), Sense::click());
                let show_x = x.hovered() || (resp.hovered() && !dirty) || (active && !dirty);
                if x.hovered() {
                    ui.painter().rect_filled(x_rect, 3.0, t::BLACK6);
                }
                if show_x {
                    ui.painter().text(
                        x_rect.center(),
                        Align2::CENTER_CENTER,
                        "×",
                        FontId::proportional(FONT_SIZE - 1.0),
                        t::BAR_HINT,
                    );
                } else if dirty {
                    // Drawn, not a "●" character: the UI font doesn't have one.
                    ui.painter().circle_filled(x_rect.center(), 3.5, t::ACCENT);
                }
                if x.clicked() {
                    close = Some(i);
                } else if resp.clicked() || resp.middle_clicked() {
                    if resp.middle_clicked() {
                        close = Some(i);
                    } else {
                        switch_to = Some(i);
                    }
                }
                resp.on_hover_text(match self.tab_path(i) {
                    Some(p) => p.display().to_string(),
                    None => "not saved yet".into(),
                });
                divider(ui, h);
            }

            // `+`: new named sheet.
            let galley = ui
                .painter()
                .layout_no_wrap("+".into(), font.clone(), t::BAR_HINT);
            let (rect, resp) = ui.allocate_exact_size(vec2(34.0, h), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, t::BLACK5);
            }
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, t::BAR_HINT);
            if resp.on_hover_text("New sheet (Space t)").clicked() {
                self.open_name_prompt();
            }
            divider(ui, h);
        });
        // Bottom edge, so the tab strip reads as one bar.
        let r = ui.max_rect();
        ui.painter()
            .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t::BAR_LINE));

        if let Some(i) = close {
            self.close_tab(i);
        } else if let Some(i) = switch_to {
            self.switch_tab(i);
        }
    }

    fn tab_path(&self, i: usize) -> Option<&Path> {
        if i == self.active {
            self.path.as_deref()
        } else {
            self.tabs[i].path.as_deref()
        }
    }

    pub(super) fn open_name_prompt(&mut self) {
        self.commit_edit();
        self.naming = Some(NamePrompt {
            buf: String::new(),
            fresh: true,
        });
    }

    /// The "new sheet" name box.
    pub(super) fn name_dialog(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &mut self.naming else {
            return;
        };
        let dir = self.folder.clone().unwrap_or_default();
        let mut create = false;
        let resp = egui::Modal::new(Id::unique("new-sheet")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("New sheet");
            ui.add_space(4.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut prompt.buf)
                    .hint_text("e.g. songs")
                    .desired_width(f32::INFINITY),
            );
            if prompt.fresh {
                r.request_focus();
                prompt.fresh = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                create = true;
            }
            ui.add_space(4.0);
            let shown = if dir.as_os_str().is_empty() {
                "Saved as name.csv next to your other sheets".to_owned()
            } else {
                format!("Saved as name.csv in {}", dir.display())
            };
            ui.label(egui::RichText::new(shown).color(t::BAR_HINT).small());
        });
        if create {
            let name = prompt.buf.clone();
            self.naming = None;
            self.new_named_sheet(&name);
        } else if resp.should_close() {
            self.naming = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::vim_tests_support::{keys, tmp_dir};
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn folder_opens_each_csv_as_a_tab() {
        let dir = tmp_dir("folder");
        write(&dir, "songs.csv", "Song\nDogs\n");
        write(&dir, "albums.csv", "Album\nAnimals\n");
        write(&dir, "notes.txt", "not a sheet");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.tab_label(0), "albums"); // name order
        assert_eq!(a.tab_label(1), "songs");
        assert_eq!(a.active, 0);
        assert_eq!(a.sheet.get(1, 0), "Animals");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tabs_keep_their_own_state() {
        let dir = tmp_dir("state");
        write(&dir, "a.csv", "A\n1\n2\n3\n");
        write(&dir, "b.csv", "B\nx\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "jj");
        keys(&mut a, "x"); // edit in tab a
        assert!(a.dirty);
        keys(&mut a, "gt");
        assert_eq!(a.active, 1);
        assert_eq!(a.sheet.get(0, 0), "B");
        assert_eq!(a.sel, (1, 0));
        assert!(!a.dirty);
        assert!(a.any_dirty()); // tab a still is
        keys(&mut a, "gT");
        assert_eq!(a.sel, (3, 0));
        assert_eq!(a.sheet.get(3, 0), "");
        keys(&mut a, "u"); // undo history came back with the tab
        assert_eq!(a.sheet.get(3, 0), "3");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn register_works_across_tabs() {
        let dir = tmp_dir("register");
        write(&dir, "a.csv", "A\nmove me\n");
        write(&dir, "b.csv", "B\nstay\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "ddgtp");
        assert_eq!(a.sheet.get(2, 0), "move me");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn count_gt_goes_to_tab_n() {
        let dir = tmp_dir("count");
        for n in ["a", "b", "c"] {
            write(&dir, &format!("{n}.csv"), "h\n");
        }
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "3gt");
        assert_eq!(a.active, 2);
        keys(&mut a, "gt"); // wraps
        assert_eq!(a.active, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_named_sheet_creates_file_in_folder() {
        let dir = tmp_dir("named");
        write(&dir, "albums.csv", "Album\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        a.new_named_sheet("songs");
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.tab_label(a.active), "songs");
        assert!(dir.join("songs.csv").exists());
        assert_eq!(a.sel, (0, 0));
        // Making it again just switches to it.
        keys(&mut a, "gT");
        a.new_named_sheet("songs");
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.tab_label(a.active), "songs");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn closing_tabs() {
        let dir = tmp_dir("close");
        for n in ["a", "b", "c"] {
            write(&dir, &format!("{n}.csv"), "h\n");
        }
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "gt"); // on b
        a.close_tab(1);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.tab_label(a.active), "c");
        keys(&mut a, "x"); // make c dirty
        a.sheet.set(0, 0, "changed".into());
        a.dirty = true;
        a.close_tab(a.active);
        assert!(matches!(a.pending, Some(Pending::CloseTab(_)))); // asks first
        a.pending = None;
        a.force_close_tab(1);
        a.force_close_tab(0);
        assert_eq!(a.tab_count(), 1);
        assert_eq!(a.tab_label(0), "untitled");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opening_an_open_file_switches_to_it() {
        let dir = tmp_dir("dupe");
        let p = write(&dir, "a.csv", "h\n");
        write(&dir, "b.csv", "h\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "gt");
        a.open_path(p);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.active, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod render_tests {
    use super::super::vim_tests_support::tmp_dir;
    use super::*;

    /// Draw one frame of the real UI, headless.
    fn frame(app: &mut App, ctx: &egui::Context, extra: impl FnOnce(&mut App)) {
        let mut extra = Some(extra);
        let mut f = eframe::Frame::_new_kittest();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            // Things that happen mid-frame (e.g. from a toolbar click),
            // before the grid is drawn.
            if let Some(e) = extra.take() {
                e(app);
            }
            app.grid(ui);
        });
        out.textures_delta.clear(); // no GPU here to upload them to
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            eframe::App::ui(app, ui, &mut f);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn new_and_switched_tabs_draw_without_crashing() {
        let dir = tmp_dir("render");
        std::fs::write(dir.join("a.csv"), "A,B,C\n1,2,3\n").unwrap();
        std::fs::write(dir.join("b.csv"), "X,Y,Z,W\n1,2,3,4\n").unwrap();
        let ctx = egui::Context::default();
        let mut app = App::blank();
        app.open_args(vec![dir.clone()]);
        frame(&mut app, &ctx, |_| {});
        // Ctrl+N / New button: a fresh tab drawn in the same frame.
        frame(&mut app, &ctx, |a| a.new_untitled_tab());
        // Clicking a tab that has never been shown yet.
        frame(&mut app, &ctx, |a| a.switch_tab(1));
        assert_eq!(app.widths.len(), app.sheet.cols());
        // Closing tabs down to the last one.
        frame(&mut app, &ctx, |a| a.force_close_tab(0));
        frame(&mut app, &ctx, |a| a.force_close_tab(0));
        frame(&mut app, &ctx, |a| a.force_close_tab(0));
        assert_eq!(app.tab_count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
