//! Multiple sheets as tabs. A workbook is just a folder of CSV files, one
//! sheet per file, so every sheet stays a plain CSV any tool can read.
//!
//! The rest of the app works on the *active* sheet's state, which lives in
//! `App`'s own fields (`sheet`, `sel`, `undo`, …). Switching tabs swaps that
//! state into `tabs[active]` and the new tab's state out of its slot. That
//! keeps all the editing and drawing code unaware of tabs.

use std::path::{Path, PathBuf};

use super::{App, Cell, Op, Pending, Visual};
use crate::keys::Field;
use crate::session::Session;
use crate::sheet::Sheet;

/// How long editing must be quiet before autosave writes the files.
const AUTOSAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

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
    pub fn new(sheet: Sheet, path: Option<PathBuf>) -> Self {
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
pub struct NamePrompt {
    pub field: Field,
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

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn switch_tab(&mut self, i: usize) {
        if i == self.active || i >= self.tabs.len() {
            return;
        }
        self.commit_edit();
        self.cancel_search();
        self.yank_flash = None;
        let current = self.take_active();
        self.tabs[self.active] = current;
        let next = std::mem::replace(&mut self.tabs[i], Doc::blank());
        self.put_active(next);
        self.active = i;
    }

    /// `gt` / `gT` (wrapping), or `Ngt` to go to tab N.
    pub fn cycle_tab(&mut self, forward: bool) {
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
    pub fn open_path(&mut self, path: PathBuf) {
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
    pub fn open_args(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if p.exists() {
                self.open_path(p);
            } else {
                self.add_tab(Doc::new(Sheet::new_blank(), Some(p)));
            }
        }
        self.switch_tab(0);
    }

    /// What's open, to remember for next time.
    pub fn session(&self) -> Session {
        Session {
            folder: self.folder.clone(),
            active: self.path.clone(),
            tabs: (0..self.tabs.len())
                .filter_map(|i| self.tab_path(i).map(Path::to_path_buf))
                .collect(),
        }
    }

    /// Reopen a remembered session. Files that have gone are skipped.
    pub fn restore_session(&mut self, s: Session) {
        if let Some(dir) = s.folder.filter(|d| d.is_dir()) {
            self.open_path(dir);
        }
        for p in s.tabs.into_iter().filter(|p| p.is_file()) {
            self.open_path(p);
        }
        match s.active.and_then(|p| self.find_tab(&p)) {
            Some(i) => self.switch_tab(i),
            None => self.switch_tab(0),
        }
    }

    /// Ctrl+N: a new untitled tab (Save asks where it goes).
    pub fn new_untitled_tab(&mut self) {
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
    pub fn new_named_sheet(&mut self, name: &str) {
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

    pub fn any_dirty(&self) -> bool {
        self.dirty
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, d)| i != self.active && d.dirty)
    }

    pub fn tab_dirty(&self, i: usize) -> bool {
        if i == self.active {
            self.dirty
        } else {
            self.tabs[i].dirty
        }
    }

    pub fn tab_label(&self, i: usize) -> String {
        if i == self.active {
            tab_name(self.path.as_deref())
        } else {
            self.tabs[i].name()
        }
    }

    pub fn tab_path(&self, i: usize) -> Option<&Path> {
        if i == self.active {
            self.path.as_deref()
        } else {
            self.tabs[i].path.as_deref()
        }
    }

    /// Close a tab, asking first if it has unsaved changes.
    pub fn close_tab(&mut self, i: usize) {
        if self.tab_dirty(i) {
            self.pending = Some(Pending::CloseTab(i));
        } else {
            self.force_close_tab(i);
        }
    }

    pub fn force_close_tab(&mut self, i: usize) {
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

    /// Autosave: write every sheet that has a file and unsaved changes, once
    /// editing has been quiet for `AUTOSAVE_DELAY` (or right away with
    /// `now`, e.g. when the window loses focus or closes). Untitled sheets
    /// have nowhere to go, so they wait for a real Save.
    pub fn autosave(&mut self, now: bool) {
        let Some(last) = self.last_edit else { return };
        if !now {
            // Wait for the cell editor to close, and for a quiet moment.
            if self.editing.is_some() {
                return;
            }
            let quiet = last.elapsed();
            if quiet < AUTOSAVE_DELAY {
                return;
            }
        }
        self.last_edit = None; // a failed save won't retry until the next edit

        let mut errors = Vec::new();
        if self.dirty
            && let Some(path) = &self.path
        {
            match self.sheet.save(path) {
                Ok(()) => self.dirty = false,
                Err(e) => errors.push(format!("{}: {e}", tab_name(Some(path)))),
            }
        }
        for (i, doc) in self.tabs.iter_mut().enumerate() {
            if i == self.active || !doc.dirty {
                continue;
            }
            if let Some(path) = &doc.path {
                match doc.sheet.save(path) {
                    Ok(()) => doc.dirty = false,
                    Err(e) => errors.push(format!("{}: {e}", doc.name())),
                }
            }
        }
        if !errors.is_empty() {
            self.flash(format!("Autosave failed. {}", errors.join("; ")), false);
        }
    }

    /// Save every sheet with unsaved changes. Returns false if any save
    /// failed or was cancelled.
    pub fn save_all(&mut self) -> bool {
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

    pub fn open_name_prompt(&mut self) {
        self.commit_edit();
        self.naming = Some(NamePrompt {
            field: Field::default(),
        });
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
    fn session_reopens_tabs_and_the_active_one() {
        let dir = tmp_dir("session");
        let a = write(&dir, "a.csv", "A\n1\n");
        let b = write(&dir, "b.csv", "B\n2\n");
        let elsewhere = tmp_dir("session-other");
        let c = write(&elsewhere, "c.csv", "C\n3\n");
        let mut app = App::blank();
        app.open_args(vec![dir.clone(), c.clone()]);
        app.new_untitled_tab(); // not remembered
        app.switch_tab(1);
        let s = app.session();
        assert_eq!(s.folder.as_deref(), Some(dir.as_path()));
        assert_eq!(s.tabs, vec![a.clone(), b.clone(), c.clone()]);
        assert_eq!(s.active.as_deref(), Some(b.as_path()));

        // A new CSV in the folder shows up; a deleted file is skipped.
        let d = write(&dir, "d.csv", "D\n4\n");
        std::fs::remove_file(&c).unwrap();
        let mut app = App::blank();
        app.restore_session(s);
        assert_eq!(app.tab_count(), 3);
        assert_eq!(app.path.as_deref(), Some(b.as_path()));
        assert_eq!(app.sheet.get(1, 0), "2");
        assert_eq!(app.tab_path(2), Some(d.as_path()));
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(elsewhere).unwrap();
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

    /// Pretend the last edit was a while ago, so autosave is due.
    fn age_last_edit(a: &mut App) {
        a.last_edit = Some(std::time::Instant::now() - std::time::Duration::from_secs(5));
    }

    #[test]
    fn autosave_writes_every_dirty_sheet_once_quiet() {
        let dir = tmp_dir("autosave");
        write(&dir, "a.csv", "A\n1\n");
        write(&dir, "b.csv", "B\n2\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "x"); // edit a
        keys(&mut a, "gtx"); // edit b, now active
        assert!(a.any_dirty());

        a.autosave(false); // too soon: nothing written
        assert_eq!(
            std::fs::read_to_string(dir.join("a.csv")).unwrap(),
            "A\n1\n"
        );

        age_last_edit(&mut a);
        a.autosave(false);
        assert!(!a.any_dirty());
        assert_eq!(std::fs::read_to_string(dir.join("a.csv")).unwrap(), "A\n");
        assert_eq!(std::fs::read_to_string(dir.join("b.csv")).unwrap(), "B\n");
        keys(&mut a, "u"); // undo history survives a save
        assert_eq!(a.sheet.get(1, 0), "2");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn autosave_waits_for_cell_editor_unless_forced() {
        let dir = tmp_dir("autosave-edit");
        write(&dir, "a.csv", "A\n1\n");
        let mut a = App::blank();
        a.open_args(vec![dir.clone()]);
        keys(&mut a, "x");
        keys(&mut a, "jihello"); // still typing in a cell
        age_last_edit(&mut a);
        a.autosave(false);
        assert!(a.dirty); // waited
        a.autosave(true); // window lost focus: save what's committed
        assert!(!a.dirty);
        assert_eq!(std::fs::read_to_string(dir.join("a.csv")).unwrap(), "A\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn autosave_leaves_untitled_sheets_alone() {
        let mut a = App::blank();
        keys(&mut a, "x");
        a.sheet.set(1, 0, "x".into());
        a.dirty = true;
        age_last_edit(&mut a);
        a.autosave(true);
        assert!(a.dirty); // nowhere to save it; quitting will still ask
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
