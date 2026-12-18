//! The window, drawn with egui: toolbar, sheet tabs, the grid, the status bar,
//! the right-click menu and dialogs. All the behaviour lives in `app.rs`; this
//! file turns its state into pixels and turns key presses and clicks into
//! calls on it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, CornerRadius, CursorIcon, Event, FontId, Galley, Id, Key as EKey, Modifiers,
    Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};

use crate::app::{
    App as State, Cell, Choice, Dialog, FLASH_TIME, FONT_SIZE, HEADER_H, LEADER, MIN_COL_W, PAD_X,
    ROW_H, Visual, YANK_TIME, cell_matches, fmt_num, match_spans,
};
use crate::fonts;
use crate::keys::{Field, Key, KeyPress};
use crate::session::{self, Session};
use crate::sheet::{col_name, first_link, link_spans, looks_date, looks_numeric};
use crate::theme::{self as t, Colour, c};

const TOOLBAR_H: f32 = 36.0;
const TABS_H: f32 = 30.0;
const STATUS_H: f32 = 28.0;
const DROPDOWN_ITEM_H: f32 = 26.0;
/// Two presses this close together (and in about the same place) are a
/// double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const HINT: &str = "i insert · v visual · hjkl move · / search · u undo · right-click for more";

/// A mouse drag in progress.
enum Drag {
    Cells,
    Rows,
    Resize {
        col: usize,
        start_x: f32,
        start_w: f32,
    },
}

#[derive(Clone, Copy)]
enum MenuCmd {
    RowAbove,
    RowBelow,
    DeleteRows,
    ColLeft,
    ColRight,
    DeleteCols,
    SortUp,
    SortDown,
    FitWidth,
}

pub struct SheetView {
    st: State,
    /// Where the grid was last drawn.
    grid: Rect,
    drag: Option<Drag>,
    /// The last left press (for double clicks).
    last_press: Option<(Instant, Pos2)>,
    /// The cell the right-click menu was opened on.
    menu_cell: Cell,
    /// The edit dropdown's box and entries, as last drawn (for clicks).
    dropdown: Option<(Rect, Vec<String>)>,
    /// The text cursor of whatever has the keyboard (for input methods).
    caret: Option<Rect>,
    last_title: String,
    /// Where to remember what's open (none in tests).
    session_file: Option<PathBuf>,
    /// The session as last written.
    saved_session: Session,
}

impl SheetView {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: Vec<PathBuf>) -> Self {
        let file = session::default_file();
        let remembered = paths.is_empty();
        let mut st = State::new(paths);
        // Started with no files (e.g. from a launcher): reopen last time's.
        if remembered && let Some(s) = file.as_deref().and_then(Session::load) {
            st.restore_session(s);
        }
        let mut view = Self::with_state(&cc.egui_ctx, st);
        view.session_file = file;
        view
    }

    fn with_state(ctx: &egui::Context, st: State) -> Self {
        t::apply(ctx);
        fonts::install(ctx);
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = vec2(6.0, 6.0);
            style.spacing.button_padding = vec2(10.0, 4.0);
            for (ts, font) in style.text_styles.iter_mut() {
                if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                    font.size = FONT_SIZE;
                }
            }
        });
        Self {
            st,
            grid: Rect::NOTHING,
            drag: None,
            last_press: None,
            menu_cell: (0, 0),
            dropdown: None,
            caret: None,
            last_title: String::new(),
            session_file: None,
            saved_session: Session::default(),
        }
    }

    /// After a frame: hand the app's requests to the platform (clipboard,
    /// file dialogs, closing).
    fn after(&mut self, ctx: &egui::Context) {
        if let Some(text) = self.st.clipboard_out.take() {
            ctx.copy_text(text);
        }
        if let Some(dialog) = self.st.dialog.take() {
            self.show_dialog(dialog);
            ctx.request_repaint();
        }
        if self.st.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Write down what's open whenever it changes. A window with nothing
    /// but untitled sheets leaves the last session alone.
    fn remember_session(&mut self) {
        let Some(file) = &self.session_file else {
            return;
        };
        let s = self.st.session();
        if s == self.saved_session || s.is_empty() {
            return;
        }
        if let Err(e) = s.save(file) {
            self.st
                .flash(format!("Couldn't remember open sheets: {e}"), false);
        }
        self.saved_session = s;
    }

    fn show_dialog(&mut self, dialog: Dialog) {
        let started = Instant::now();
        let picked = match dialog {
            Dialog::Open => match rfd::FileDialog::new()
                .add_filter("CSV", &["csv", "tsv"])
                .add_filter("All files", &["*"])
                .pick_files()
            {
                Some(paths) => {
                    for p in paths {
                        self.st.open_path(p);
                    }
                    true
                }
                None => false,
            },
            Dialog::OpenFolder => match rfd::FileDialog::new().pick_folder() {
                Some(dir) => {
                    self.st.open_path(dir);
                    true
                }
                None => false,
            },
            Dialog::SaveAs => {
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv", "tsv"])
                    .set_file_name(self.st.file_name());
                let dir = self
                    .st
                    .path
                    .as_ref()
                    .and_then(|p| p.parent())
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(PathBuf::from)
                    .or_else(|| self.st.folder.clone());
                if let Some(dir) = dir {
                    dialog = dialog.set_directory(dir);
                }
                match dialog.save_file() {
                    Some(path) => {
                        self.st.save_to(path);
                        true
                    }
                    None => false,
                }
            }
        };
        // A dialog that "cancels" within a blink never actually appeared:
        // the desktop has no file chooser (xdg-desktop-portal FileChooser).
        if !picked && started.elapsed() < Duration::from_millis(250) {
            self.st.flash(
                "No file dialog available (desktop portal has no file chooser). \
                 Open files from the command line, or use Space t for a new sheet"
                    .into(),
                false,
            );
        }
    }

    // ------------------------------------------------------------ keyboard

    fn keyboard(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        let mut events = events.into_iter().peekable();
        while let Some(ev) = events.next() {
            match ev {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    // The text a key types comes as its own event, right after.
                    let text = match events.peek() {
                        Some(Event::Text(s)) => {
                            let s = s.clone();
                            events.next();
                            Some(s)
                        }
                        _ => None,
                    };
                    self.st.key_down(&key_press(key, modifiers, text));
                }
                Event::Key {
                    key,
                    pressed: false,
                    ..
                } => self.st.key_up(map_key(key)),
                // Text with no key: an input method (or compose key) finished.
                Event::Text(s) | Event::Ime(egui::ImeEvent::Commit(s)) => {
                    self.st.key_down(&KeyPress {
                        key: Key::Other,
                        ctrl: false,
                        shift: false,
                        alt: false,
                        text: Some(s),
                    });
                }
                // egui turns the clipboard shortcuts into these.
                Event::Copy => self.st.key_down(&ctrl_key('c')),
                Event::Cut => self.st.key_down(&ctrl_key('x')),
                Event::Paste(text) => self.st.paste_text(&text),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------ mouse

    /// The cell under a screen position: (row, col, on the row numbers).
    /// With `clamp`, points outside the grid snap to the nearest edge cell.
    fn hit(&self, p: Pos2, clamp: bool, allow_header: bool) -> Option<(usize, usize, bool)> {
        let st = &self.st;
        let (x, y) = (p.x - self.grid.min.x, p.y - self.grid.min.y);
        let (w, h) = st.view;
        if !clamp && (x < 0.0 || y < 0.0 || x > w || y > h) {
            return None;
        }
        let (rows, cols) = (st.sheet.rows(), st.sheet.cols());
        let xs = st.col_edges();
        if xs.len() != cols + 1 {
            return None;
        }
        let gutter_hit = x < st.gutter();
        let cx = (x + st.scroll.0).max(xs[0]);
        let col = xs[..cols].partition_point(|&x0| x0 <= cx).saturating_sub(1);
        if !clamp && cx >= xs[cols] && !gutter_hit {
            return None;
        }
        let in_header = y < HEADER_H;
        let row = if in_header && allow_header {
            0
        } else {
            let r = ((y + st.scroll.1 - HEADER_H) / ROW_H).floor() + 1.0;
            let r = if in_header {
                r.max((st.scroll.1 / ROW_H).floor() + 1.0)
            } else {
                r
            };
            if !clamp && r >= rows as f32 {
                return None;
            }
            (r.max(1.0) as usize).min(rows - 1)
        };
        Some((row, col, gutter_hit))
    }

    /// The column whose right border (in the header) is under the pointer.
    fn resize_handle(&self, p: Pos2) -> Option<usize> {
        let (x, y) = (p.x - self.grid.min.x, p.y - self.grid.min.y);
        if !(0.0..HEADER_H).contains(&y) || x < self.st.gutter() {
            return None;
        }
        let cx = x + self.st.scroll.0;
        let xs = self.st.col_edges();
        (0..self.st.sheet.cols().min(xs.len() - 1)).find(|&c| (xs[c + 1] - cx).abs() <= 4.0)
    }

    fn on_corner(&self, p: Pos2) -> bool {
        let (x, y) = (p.x - self.grid.min.x, p.y - self.grid.min.y);
        (0.0..self.st.gutter()).contains(&x) && (0.0..HEADER_H).contains(&y)
    }

    fn fit_column(&mut self, col: usize, ctx: &egui::Context) {
        let measure = measure(ctx);
        let sample = self.st.sheet.rows().min(2000);
        let w = self.st.measure_col(&measure, col, sample);
        self.st.sync_widths();
        self.st.widths[col] = w;
    }

    fn grid_input(&mut self, ui: &egui::Ui, resp: &egui::Response) {
        let ctx = ui.ctx().clone();
        let (pos, pressed, down, released, secondary, mods, wheel) = ui.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.secondary_pressed(),
                i.modifiers,
                i.smooth_scroll_delta,
            )
        });
        let hovered = resp.hovered();
        if hovered && wheel != Vec2::ZERO {
            // (egui already turns Shift+wheel into sideways scrolling.)
            self.st.scroll_by(-wheel.x, -wheel.y);
        }
        let Some(p) = pos else { return };
        let resizing = matches!(self.drag, Some(Drag::Resize { .. }));
        if resizing || (hovered && self.drag.is_none() && self.resize_handle(p).is_some()) {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if pressed && hovered {
            self.mouse_down(p, mods, &ctx);
        } else if secondary && hovered {
            self.right_click(p);
        } else if down {
            self.mouse_move(p);
        }
        if released {
            self.drag = None;
        } else if down && self.drag_autoscroll(p) {
            ctx.request_repaint();
        }
    }

    fn mouse_down(&mut self, p: Pos2, mods: Modifiers, ctx: &egui::Context) {
        let now = Instant::now();
        let double = self
            .last_press
            .is_some_and(|(at, q)| now - at < DOUBLE_CLICK && (q - p).length() < 6.0);
        self.last_press = if double { None } else { Some((now, p)) };

        // A click on the edit dropdown picks that entry.
        if let Some((list, options)) = &self.dropdown
            && list.contains(p)
        {
            let i = (p.y - list.min.y - 4.0) / DROPDOWN_ITEM_H;
            if let Some(choice) = options.get(i.max(0.0) as usize).cloned() {
                self.st.choose_completion(choice);
            }
            return;
        }

        if let Some(col) = self.resize_handle(p) {
            if double {
                self.fit_column(col, ctx);
            } else {
                self.st.sync_widths();
                self.drag = Some(Drag::Resize {
                    col,
                    start_x: p.x,
                    start_w: self.st.widths[col],
                });
            }
            return;
        }

        if self.on_corner(p) {
            // The top-left corner selects the whole sheet.
            self.st.commit_edit();
            self.st.anchor = (self.st.sheet.rows() - 1, self.st.sheet.cols() - 1);
            self.st.sel = (0, 0);
            self.drag = None;
            return;
        }

        let Some((r, col, gutter)) = self.hit(p, false, true) else {
            return;
        };
        let cell = (r, col);
        if self.st.editing.is_some() && cell != self.st.sel {
            self.st.commit_edit();
        }
        let cols = self.st.sheet.cols();
        if gutter {
            // Row numbers select whole rows.
            let a = if mods.shift { self.st.anchor.0 } else { r };
            self.st.anchor = (a, cols - 1);
            self.st.sel = (r, 0);
            self.st.visual = Visual::Rows;
            self.drag = Some(Drag::Rows);
        } else if mods.shift {
            self.st.sel = cell;
            self.drag = Some(Drag::Cells);
        } else {
            self.st.sel = cell;
            self.st.anchor = cell;
            self.st.visual = Visual::Off;
            self.drag = Some(Drag::Cells);
            if mods.ctrl && first_link(self.st.sheet.get(r, col)).is_some() {
                // Ctrl+click on a link opens it.
                self.drag = None;
                self.st.open_link_in_cell();
            } else if double && self.st.editing.is_none() {
                self.drag = None;
                self.st.start_edit(None);
            }
        }
    }

    fn right_click(&mut self, p: Pos2) {
        let Some((r, col, gutter)) = self.hit(p, false, true) else {
            return;
        };
        self.st.commit_edit();
        let (r0, c0, r1, c1) = self.st.range();
        let inside = (r0..=r1).contains(&r) && (c0..=c1).contains(&col);
        if gutter {
            let cols = self.st.sheet.cols();
            self.st.anchor = (r, cols - 1);
            self.st.sel = (r, 0);
            self.st.visual = Visual::Rows;
        } else if !inside {
            // Right-click inside the selection keeps it for the menu.
            self.st.sel = (r, col);
            self.st.anchor = (r, col);
            self.st.visual = Visual::Off;
        }
        self.menu_cell = self.st.sel;
    }

    fn mouse_move(&mut self, p: Pos2) {
        match &self.drag {
            Some(Drag::Resize {
                col,
                start_x,
                start_w,
            }) => {
                let w = (start_w + p.x - start_x).max(MIN_COL_W);
                if let Some(width) = self.st.widths.get_mut(*col) {
                    *width = w;
                }
            }
            Some(drag) => {
                let rows = matches!(drag, Drag::Rows);
                self.drag_select(p, rows);
            }
            None => {}
        }
    }

    /// Extend a drag selection to the pointer.
    fn drag_select(&mut self, p: Pos2, rows: bool) {
        let allow_header = self.st.anchor.0 == 0;
        if let Some((r, col, _)) = self.hit(p, true, allow_header) {
            self.st.sel = if rows { (r, 0) } else { (r, col) };
            self.st.sync_visual();
        }
    }

    /// While drag-selecting past the grid's edge, scroll towards the pointer.
    /// Returns whether it scrolled (so the next frame should too).
    fn drag_autoscroll(&mut self, p: Pos2) -> bool {
        let rows = match self.drag {
            Some(Drag::Cells) => false,
            Some(Drag::Rows) => true,
            _ => return false,
        };
        let (x, y) = (p.x - self.grid.min.x, p.y - self.grid.min.y);
        let (w, h) = self.st.view;
        let allow_header = self.st.anchor.0 == 0;
        let (mut dx, mut dy) = (0.0, 0.0);
        if y > h {
            dy = y - h;
        } else if y < HEADER_H && !allow_header {
            dy = y - HEADER_H;
        }
        if !rows {
            if x > w {
                dx = x - w;
            } else if x < self.st.gutter() {
                dx = x - self.st.gutter();
            }
        }
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        let before = self.st.scroll;
        self.st.scroll_by(dx * 0.3, dy * 0.3);
        self.drag_select(p, rows);
        self.st.scroll != before
    }

    fn run_menu(&mut self, cmd: MenuCmd, ctx: &egui::Context) {
        let (r0, c0, r1, c1) = self.st.range();
        let col = self.menu_cell.1;
        match cmd {
            MenuCmd::RowAbove => self.st.insert_row(r0),
            MenuCmd::RowBelow => self.st.insert_row(r1 + 1),
            MenuCmd::DeleteRows => self.st.delete_rows(),
            MenuCmd::ColLeft => self.st.insert_col(c0),
            MenuCmd::ColRight => self.st.insert_col(c1 + 1),
            MenuCmd::DeleteCols => self.st.delete_cols(),
            MenuCmd::SortUp => self.st.sort(col, true),
            MenuCmd::SortDown => self.st.sort(col, false),
            MenuCmd::FitWidth => self.fit_column(col, ctx),
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(200.0);
        let st = &self.st;
        let (r0, c0, r1, c1) = st.range();
        let n_rows = (r1 + 1).saturating_sub(r0.max(1));
        let n_cols = c1 - c0 + 1;
        let plural = |n: usize, word: &str| {
            if n == 1 {
                word.to_owned()
            } else {
                format!("{n} {word}s")
            }
        };
        let name = st.column_title(self.menu_cell.1);
        let items: Vec<Option<(String, bool, MenuCmd)>> = vec![
            Some(("Insert row above".into(), true, MenuCmd::RowAbove)),
            Some(("Insert row below".into(), true, MenuCmd::RowBelow)),
            Some((
                format!("Delete {}", plural(n_rows, "row")),
                r1 > 0,
                MenuCmd::DeleteRows,
            )),
            None,
            Some(("Insert column left".into(), true, MenuCmd::ColLeft)),
            Some(("Insert column right".into(), true, MenuCmd::ColRight)),
            Some((
                format!("Delete {}", plural(n_cols, "column")),
                n_cols < st.sheet.cols(),
                MenuCmd::DeleteCols,
            )),
            None,
            Some((format!("Sort by {name} ↑"), true, MenuCmd::SortUp)),
            Some((format!("Sort by {name} ↓"), true, MenuCmd::SortDown)),
            Some(("Fit column width".into(), true, MenuCmd::FitWidth)),
        ];
        for item in items {
            match item {
                None => {
                    ui.separator();
                }
                Some((label, enabled, cmd)) => {
                    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                        self.run_menu(cmd, ui.ctx());
                        ui.close();
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ chrome

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // Measure before `horizontal`, which would shrink the row to text height.
        let h = ui.available_height();
        ui.horizontal(|ui| {
            ui.set_min_height(h);
            let st = &mut self.st;
            let (_, c0, r1, c1) = st.range();
            let can_del_col = c1 - c0 + 1 < st.sheet.cols();
            if bar_button(ui, "New", "New untitled sheet (Ctrl+N)", true) {
                st.new_untitled_tab();
            }
            if bar_button(ui, "Open…", "Ctrl+O (adds a tab)", true) {
                st.open_dialog();
            }
            if bar_button(
                ui,
                "Open folder…",
                "Ctrl+Shift+O (a tab for each CSV in it)",
                true,
            ) {
                st.open_folder_dialog();
            }
            if bar_button(ui, "Save", "Ctrl+S  (Ctrl+Shift+S: save as)", true) {
                st.commit_edit();
                st.save(false);
            }
            divider(ui, h);
            if bar_button(ui, "Undo", "Ctrl+Z", st.undo_available()) {
                st.commit_edit();
                st.undo();
            }
            if bar_button(ui, "Redo", "Ctrl+Shift+Z", st.redo_available()) {
                st.commit_edit();
                st.redo();
            }
            divider(ui, h);
            if bar_button(ui, "+ Row", "Insert row below (Ctrl+Enter)", true) {
                st.commit_edit();
                st.insert_row(r1 + 1);
            }
            if bar_button(ui, "− Row", "Delete selected rows (Ctrl+Delete)", r1 > 0) {
                st.commit_edit();
                st.delete_rows();
            }
            if bar_button(ui, "+ Column", "Insert column to the right", true) {
                st.commit_edit();
                st.insert_col(c1 + 1);
            }
            if bar_button(ui, "− Column", "Delete selected columns", can_del_col) {
                st.commit_edit();
                st.delete_cols();
            }
            divider(ui, h);
        });
    }

    /// Flat tabs under the toolbar, one per sheet, plus a `+`.
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let h = ui.available_height();
        let font = FontId::proportional(FONT_SIZE);
        let mut switch_to = None;
        let mut close = None;
        ui.horizontal(|ui| {
            ui.set_min_height(h);
            for i in 0..self.st.tab_count() {
                let active = i == self.st.active;
                let dirty = self.st.tab_dirty(i);
                let colour = c(if active { t::TEXT } else { t::BAR_HINT });
                let galley =
                    ui.painter()
                        .layout_no_wrap(self.st.tab_label(i), font.clone(), colour);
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
                ui.painter().rect_filled(rect, 0.0, c(bg));
                if active {
                    // Accent line along the top, like the cursor cell's border.
                    let top = Rect::from_min_size(rect.min, vec2(rect.width(), 2.0));
                    ui.painter().rect_filled(top, 0.0, c(t::ACCENT));
                }
                let text_pos = pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0);
                ui.painter().galley(text_pos, galley, colour);

                // Close button, or a dot for unsaved changes (× on hover).
                let x_rect = Rect::from_center_size(
                    pos2(rect.right() - close_w / 2.0 - 4.0, rect.center().y),
                    vec2(18.0, 18.0),
                );
                let x = ui.interact(x_rect, Id::unique(("tab-close", i)), Sense::click());
                let show_x = x.hovered() || (resp.hovered() && !dirty) || (active && !dirty);
                if x.hovered() {
                    ui.painter().rect_filled(x_rect, 3.0, c(t::BLACK6));
                }
                if show_x {
                    ui.painter().text(
                        x_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "×",
                        FontId::proportional(FONT_SIZE - 1.0),
                        c(t::BAR_HINT),
                    );
                } else if dirty {
                    // Drawn, not a "●" character: the UI font doesn't have one.
                    ui.painter()
                        .circle_filled(x_rect.center(), 3.5, c(t::ACCENT));
                }
                if x.clicked() || resp.middle_clicked() {
                    close = Some(i);
                } else if resp.clicked() {
                    switch_to = Some(i);
                }
                resp.on_hover_text(match self.st.tab_path(i) {
                    Some(p) => p.display().to_string(),
                    None => "not saved yet".into(),
                });
                divider(ui, h);
            }

            // `+`: new named sheet.
            let (rect, resp) = ui.allocate_exact_size(vec2(34.0, h), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 0.0, c(t::BLACK5));
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "+",
                font.clone(),
                c(t::BAR_HINT),
            );
            if resp.on_hover_text("New sheet (Space t)").clicked() {
                self.st.open_name_prompt();
            }
            divider(ui, h);
        });
        // Bottom edge, so the tab strip reads as one bar.
        let r = ui.max_rect();
        ui.painter().hline(
            r.x_range(),
            r.bottom() - 0.5,
            Stroke::new(1.0, c(t::BAR_LINE)),
        );

        if let Some(i) = close {
            self.st.close_tab(i);
        } else if let Some(i) = switch_to {
            self.st.switch_tab(i);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::new(1.0, c(t::BLACK5));
        let h = ui.available_height();
        ui.horizontal_centered(|ui| {
            let st = &self.st;
            // Lualine-style mode block.
            let (mode, bg) = if st.search.is_some() {
                ("SEARCH", t::YELLOW)
            } else if st.editing.is_some() {
                ("INSERT", t::GREEN)
            } else {
                match st.visual {
                    Visual::Cells => ("VISUAL", t::VIOLET),
                    Visual::Rows => ("V-LINE", t::VIOLET),
                    Visual::Off => ("NORMAL", t::BLUE),
                }
            };
            let font = FontId::new(FONT_SIZE - 1.0, fonts::bold());
            let galley = ui.painter().layout_no_wrap(mode.into(), font, c(t::BLACK0));
            let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, h), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, c(bg));
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, c(t::BLACK0));
            ui.add_space(6.0);

            // Half-typed command, like Vim's showcmd: `3d`, `g`.
            let mut showcmd = String::new();
            if st.vim_count > 0 {
                showcmd += &st.vim_count.to_string();
            }
            if let Some(p) = st.vim_pending {
                if p == LEADER {
                    showcmd += "<leader>";
                } else {
                    showcmd.push(p);
                }
            }
            if !showcmd.is_empty() {
                ui.label(egui::RichText::new(showcmd).monospace().color(c(t::YELLOW)));
                ui.separator();
            }

            // The `/` / `?` command line.
            if let Some(s) = &st.search {
                let prompt = if s.forward { "/" } else { "?" };
                ui.label(egui::RichText::new(prompt).monospace().color(c(t::YELLOW)));
                ui.spacing_mut().item_spacing.x = 0.0;
                self.caret = Some(field_ui(ui, &s.field, FontId::monospace(FONT_SIZE), 260.0));
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.separator();
            }

            let cell_ref = |(r, col): Cell| {
                if r == 0 {
                    format!("{} header", col_name(col))
                } else {
                    format!("{}{}", col_name(col), r)
                }
            };
            let (r0, c0, r1, c1) = st.range();
            let label = if st.is_multi() {
                format!("{}:{}", cell_ref((r0, c0)), cell_ref((r1, c1)))
            } else {
                cell_ref(st.sel)
            };
            ui.label(egui::RichText::new(label).monospace().color(c(t::ACCENT)));

            // Quick stats over the selection, e.g. your average rating.
            if st.is_multi() {
                let n = (r1 - r0 + 1) * (c1 - c0 + 1);
                let mut text = format!("{n} cells");
                if n <= 200_000 {
                    let nums: Vec<f64> = (r0..=r1)
                        .flat_map(|r| (c0..=c1).map(move |col| (r, col)))
                        .filter_map(|(r, col)| st.sheet.get(r, col).trim().parse::<f64>().ok())
                        .collect();
                    if nums.len() > 1 {
                        let sum: f64 = nums.iter().sum();
                        let avg = sum / nums.len() as f64;
                        text += &format!("  ·  sum {}  ·  avg {}", fmt_num(sum), fmt_num(avg));
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new(text).color(c(t::PINK)));
            }

            ui.separator();
            ui.label(
                egui::RichText::new(format!(
                    "{} rows × {} columns",
                    st.sheet.rows() - 1,
                    st.sheet.cols()
                ))
                .color(c(t::GRAY)),
            );
            ui.separator();
            let path = st
                .path
                .as_ref()
                .map_or_else(|| "not saved yet".into(), |p| p.display().to_string());
            let modified = if st.dirty { " (modified)" } else { "" };
            ui.label(
                egui::RichText::new(format!("{}{modified}", st.file_name())).color(c(t::GRAY)),
            )
            .on_hover_text(path);

            if let Some((msg, at, ok)) = &st.flash
                && at.elapsed() < FLASH_TIME
            {
                ui.separator();
                let colour = if *ok { t::GREEN } else { t::ORANGE };
                ui.label(egui::RichText::new(msg.as_str()).color(c(colour)));
            }

            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                // Only show the hint if it fits next to everything else.
                let width = ui
                    .painter()
                    .layout_no_wrap(HINT.into(), FontId::proportional(FONT_SIZE), c(t::DIM))
                    .size()
                    .x;
                if ui.available_width() > width + 24.0 {
                    ui.label(egui::RichText::new(HINT).color(c(t::BAR_HINT)));
                }
            });
        });
    }

    /// The "new sheet" name box.
    fn name_dialog(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &self.st.naming else {
            return;
        };
        let shown = match &self.st.folder {
            Some(dir) => format!("Saved as name.csv in {}", dir.display()),
            None => "Saved as name.csv next to your other sheets".to_owned(),
        };
        let mut caret = None;
        let resp = egui::Modal::new(Id::unique("new-sheet")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("New sheet");
            ui.add_space(4.0);
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, c(t::BLACK2));
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0, c(t::ACCENT)),
                StrokeKind::Inside,
            );
            let inner = rect.shrink2(vec2(8.0, 0.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(egui::Layout::left_to_right(Align::Center)),
            );
            child.spacing_mut().item_spacing.x = 0.0;
            if prompt.field.text.is_empty() {
                let at = field_ui(
                    &mut child,
                    &prompt.field,
                    FontId::proportional(FONT_SIZE),
                    0.0,
                );
                caret = Some(at);
                child.label(egui::RichText::new("e.g. songs").color(c(t::DIM)));
            } else {
                caret = Some(field_ui(
                    &mut child,
                    &prompt.field,
                    FontId::proportional(FONT_SIZE),
                    0.0,
                ));
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new(shown).color(c(t::BAR_HINT)).small());
            ui.label(
                egui::RichText::new("Enter to create · Esc to cancel")
                    .color(c(t::BAR_HINT))
                    .small(),
            );
        });
        self.caret = caret;
        if resp.should_close() {
            self.st.naming = None;
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(question) = self.st.pending_question() else {
            return;
        };
        let mut choice = None;
        let resp = egui::Modal::new(Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Unsaved changes");
            ui.add_space(4.0);
            ui.label(question);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button("Save (s)").clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button("Discard (d)").clicked() {
                    choice = Some(Choice::Discard);
                }
                if ui.button("Cancel (Esc)").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        if resp.backdrop_response.clicked() {
            choice = Some(Choice::Cancel);
        }
        if let Some(choice) = choice {
            self.st.resolve_pending(choice);
        }
    }

    // ------------------------------------------------------------ grid

    fn grid(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        self.grid = rect;
        // Size columns for a sheet that hasn't been shown yet.
        if self.st.needs_autofit || self.st.widths.len() != self.st.sheet.cols() {
            self.st.autofit(&measure(&ctx));
        }
        if self.st.naming.is_none() && self.st.pending.is_none() {
            self.grid_input(ui, &resp);
        }
        resp.context_menu(|ui| self.menu(ui));
        self.st.apply_scroll_requests((rect.width(), rect.height()));

        let mut painter = GridPainter {
            st: &self.st,
            p: ui.painter_at(rect),
            o: rect.min,
            caret: None,
        };
        self.dropdown = painter.paint();
        if painter.caret.is_some() {
            self.caret = painter.caret;
        }
    }
}

impl eframe::App for SheetView {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl SheetView {
    /// One frame: input, then the whole window.
    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.caret = None;

        // Drag a CSV onto the window to open it.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            self.st.commit_edit();
            for p in dropped {
                self.st.open_path(p);
            }
        }

        // Closing the window: autosave everything, then only ask about sheets
        // that have nowhere to save (untitled ones).
        if ctx.input(|i| i.viewport().close_requested()) && !self.st.allow_close {
            self.st.commit_edit();
            self.st.autosave(true);
            if self.st.any_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.st.pending = Some(crate::app::Pending::Quit);
            }
        }

        // Pick up edits to vibe-sheet.toml.
        if let Some(folder) = self.st.rules_folder()
            && let Some(err) = self.st.rules.refresh(&folder)
        {
            self.st.flash(err, false);
        }

        self.keyboard(&ctx);

        egui::Panel::top("toolbar")
            .exact_size(TOOLBAR_H)
            .frame(egui::Frame::new().fill(c(t::BAR_BG)))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::top("tabs")
            .exact_size(TABS_H)
            .frame(egui::Frame::new().fill(c(t::BAR_BG)))
            .show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(STATUS_H)
            .frame(
                egui::Frame::new()
                    .fill(c(t::BAR_BG))
                    .inner_margin(egui::Margin {
                        right: 6,
                        ..Default::default()
                    }),
            )
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.grid(ui));
        self.st.sync_visual();

        self.confirm_dialog(&ctx);
        self.name_dialog(&ctx);

        // Autosave after a quiet second, or straight away when you switch
        // to another window.
        let unfocused = ctx.input(|i| i.viewport().focused == Some(false));
        self.st.autosave(unfocused);

        let title = self.st.title();
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        // Let an input method type into whatever has the keyboard.
        if let Some(r) = self.caret {
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: Default::default(),
                    rect: r,
                    cursor_rect: r,
                    should_interrupt_composition: false,
                });
            });
        }

        // Nothing should ever hold egui's keyboard focus: every key goes to
        // the app (a focused button would also take Space and Enter).
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }

        self.after(&ctx);
        self.remember_session();

        // Keep animating while highlight-on-yank fades; otherwise wake up
        // now and then for autosave, rules reloads and expiring messages.
        let fading = self
            .st
            .yank_flash
            .is_some_and(|(.., at)| at.elapsed() < YANK_TIME);
        if fading {
            ctx.request_repaint();
        } else if self.st.dirty || self.st.flash.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self
            .st
            .flash
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() > FLASH_TIME)
        {
            self.st.flash = None;
        }
    }
}

// ------------------------------------------------------------------ helpers

fn map_key(key: EKey) -> Key {
    match key {
        EKey::Escape => Key::Escape,
        EKey::Enter => Key::Enter,
        EKey::Tab => Key::Tab,
        EKey::Backspace => Key::Backspace,
        EKey::Delete => Key::Delete,
        EKey::ArrowUp => Key::Up,
        EKey::ArrowDown => Key::Down,
        EKey::ArrowLeft => Key::Left,
        EKey::ArrowRight => Key::Right,
        EKey::Home => Key::Home,
        EKey::End => Key::End,
        EKey::PageUp => Key::PageUp,
        EKey::PageDown => Key::PageDown,
        EKey::F2 => Key::F2,
        EKey::Space => Key::Space,
        other => {
            let mut chars = other.symbol_or_name().chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => Key::Char(ch.to_ascii_lowercase()),
                _ => Key::Other,
            }
        }
    }
}

fn key_press(key: EKey, m: Modifiers, text: Option<String>) -> KeyPress {
    KeyPress {
        key: map_key(key),
        ctrl: m.ctrl || m.command,
        shift: m.shift,
        alt: m.alt,
        text,
    }
}

fn ctrl_key(ch: char) -> KeyPress {
    KeyPress {
        key: Key::Char(ch),
        ctrl: true,
        shift: false,
        alt: false,
        text: None,
    }
}

/// Text width in the cell font, for sizing columns.
fn measure(ctx: &egui::Context) -> impl Fn(&str) -> f32 + use<> {
    let ctx = ctx.clone();
    move |s: &str| {
        ctx.fonts_mut(|f| {
            f.layout_no_wrap(
                s.to_owned(),
                FontId::proportional(FONT_SIZE),
                egui::Color32::WHITE,
            )
            .size()
            .x
        })
    }
}

/// A flat, full-height toolbar button. Returns whether it was clicked.
fn bar_button(ui: &mut egui::Ui, text: &str, hint: &str, enabled: bool) -> bool {
    let h = ui.available_height();
    let colour = c(if enabled { t::TEXT } else { t::DIM });
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(FONT_SIZE), colour);
    let size = vec2(galley.size().x + 28.0, h);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, c(t::BLACK6));
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, c(t::BLACK5));
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, colour);
    resp.on_hover_text(hint).clicked()
}

/// A 1px vertical line, like a grid line between cells.
fn divider(ui: &mut egui::Ui, h: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, h), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, c(t::BAR_LINE)),
    );
}

/// A one-line text field with its cursor, at least `min_w` wide. Returns the
/// cursor's rectangle.
fn field_ui(ui: &mut egui::Ui, field: &Field, font: FontId, min_w: f32) -> Rect {
    let cursor = field.cursor.min(field.text.len());
    let (before, after) = field.text.split_at(cursor);
    let colour = c(t::TEXT);
    let painter = ui.painter();
    let g1 = painter.layout_no_wrap(before.to_owned(), font.clone(), colour);
    let g2 = painter.layout_no_wrap(after.to_owned(), font.clone(), colour);
    let h = g1.size().y.max(FONT_SIZE + 4.0);
    let w = (g1.size().x + 2.0 + g2.size().x).max(min_w);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let x = rect.min.x + g1.size().x;
    let caret = Rect::from_min_size(pos2(x, rect.min.y + 1.0), vec2(2.0, h - 2.0));
    let painter = ui.painter();
    if field.all_selected {
        let sel = Rect::from_min_size(rect.min, vec2(x - rect.min.x, h));
        painter.rect_filled(sel, 2.0, c(t::WAVE_BLUE));
    }
    painter.galley(rect.min, g1, colour);
    painter.rect_filled(caret, 0.0, c(t::ACCENT));
    painter.galley(pos2(x + 2.0, rect.min.y), g2, colour);
    caret
}

// ------------------------------------------------------------------ grid painting

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.0), h.max(0.0)))
}

struct GridPainter<'a> {
    st: &'a State,
    p: Painter,
    /// The grid's top-left corner on screen.
    o: Pos2,
    /// The cell editor's text cursor, if it's open.
    caret: Option<Rect>,
}

impl GridPainter<'_> {
    fn fill(&self, r: Rect, colour: Colour) {
        self.p.rect_filled(r, 0.0, c(colour));
    }

    fn rounded(&self, r: Rect, radius: f32, colour: Colour) {
        self.p
            .rect_filled(r, CornerRadius::same(radius as u8), c(colour));
    }

    fn outline(&self, r: Rect, width: f32, radius: f32, colour: Colour) {
        self.p.rect_stroke(
            r,
            CornerRadius::same(radius as u8),
            Stroke::new(width, c(colour)),
            StrokeKind::Inside,
        );
    }

    fn layout(&self, text: &str, font: FontId, colour: Colour) -> Arc<Galley> {
        self.p.layout_no_wrap(text.to_owned(), font, c(colour))
    }

    /// Draw a line of text, vertically centred in `y..y + h`, clipped to `clip`.
    fn text(&self, galley: Arc<Galley>, x: f32, y: f32, h: f32, clip: Rect) {
        let pos = pos2(x, y + (h - galley.size().y) / 2.0);
        self.p
            .with_clip_rect(clip.intersect(self.p.clip_rect()))
            .galley(pos, galley, c(t::TEXT));
    }

    /// Paint the grid. Returns the edit dropdown's box and entries, if shown.
    fn paint(&mut self) -> Option<(Rect, Vec<String>)> {
        let st = self.st;
        let (rows, cols) = (st.sheet.rows(), st.sheet.cols());
        let xs = st.col_edges();
        if xs.len() != cols + 1 {
            return None;
        }
        let (ox, oy) = (self.o.x, self.o.y);
        let (vw, vh) = st.view;
        let (sx, sy) = st.scroll;
        let gutter = st.gutter();
        let (vis_rows, vis_cols) = st.visible();
        let sans = FontId::proportional(FONT_SIZE);
        let bold = FontId::new(FONT_SIZE, fonts::bold());
        let mono = FontId::monospace(FONT_SIZE - 2.0);

        let col_x = |col: usize| ox + xs[col] - sx;
        let row_y = |r: usize| oy + State::row_y(r) - sy;
        let cell = |r: usize, col: usize| {
            let (y, h) = if r == 0 {
                (oy, HEADER_H)
            } else {
                (row_y(r), ROW_H)
            };
            rect(col_x(col), y, xs[col + 1] - xs[col], h)
        };

        let (r0, c0, r1, c1) = st.range();
        let multi = st.is_multi();
        let editing = st.editing.is_some();

        // Column rules, and each "scale" column's min/max when the rule
        // doesn't give a range itself.
        let col_rules = st.column_rules();
        let data_ranges: Vec<Option<(f64, f64)>> = col_rules
            .iter()
            .enumerate()
            .map(|(col, rule)| {
                rule.as_ref().filter(|r| r.wants_data_range())?;
                (1..rows)
                    .filter_map(|r| st.sheet.get(r, col).trim().parse::<f64>().ok())
                    .fold(None, |acc: Option<(f64, f64)>, v| {
                        Some(acc.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v))))
                    })
            })
            .collect();

        // Search highlight: the live query while typing, else the last search.
        let hl_query = match (&st.search, &st.last_search) {
            (Some(s), _) => Some(s.field.text.clone()),
            (None, Some((q, _))) if st.hl_search => Some(q.clone()),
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

        // Highlight on yank: fades out.
        let yank = st.yank_flash.and_then(|(a, b, cc, d, at)| {
            let left = 1.0 - at.elapsed().as_secs_f32() / YANK_TIME.as_secs_f32();
            (left > 0.0).then_some((a, b, cc, d, left))
        });

        self.fill(rect(ox, oy, vw, vh), t::GRID_BG);

        // --- body
        for r in vis_rows.clone() {
            let row = rect(col_x(0), row_y(r), xs[cols] - xs[0], ROW_H);
            if r % 2 == 0 {
                self.fill(row, t::STRIPE);
            }
            if r == st.sel.0 && !multi {
                self.fill(row, t::CURSOR_LINE);
            }
        }
        // Conditional colours from vibe-sheet.toml, under everything else.
        for col in vis_cols.clone() {
            let Some(rule) = &col_rules[col] else {
                continue;
            };
            for r in vis_rows.clone() {
                if let Some(colour) = rule.fill(st.sheet.get(r, col), data_ranges[col]) {
                    self.fill(cell(r, col), colour.fade(0.30));
                }
            }
        }
        let body_range = (multi && r1 >= 1).then(|| {
            let top = row_y(r0.max(1));
            rect(col_x(c0), top, xs[c1 + 1] - xs[c0], row_y(r1) + ROW_H - top)
        });
        if let Some(b) = body_range {
            self.fill(b, t::RANGE_FILL);
        }
        if hl_query.is_some() {
            for r in vis_rows.clone() {
                for col in vis_cols.clone() {
                    if is_match(st.sheet.get(r, col)) {
                        self.fill(cell(r, col), t::MATCH_FILL);
                    }
                }
            }
        }
        if let Some((yr0, yc0, yr1, yc1, left)) = yank
            && yr1 >= 1
        {
            let top = row_y(yr0.max(1));
            let b = rect(
                col_x(yc0),
                top,
                xs[yc1 + 1] - xs[yc0],
                row_y(yr1) + ROW_H - top,
            );
            self.fill(b, t::YANK_FILL.fade(left));
        }
        let hl = hl_query.as_deref().map(|q| (q, hl_lower.as_str()));
        for r in vis_rows.clone() {
            for col in vis_cols.clone() {
                let text = st.sheet.get(r, col);
                if !text.is_empty() {
                    self.cell_text(cell(r, col), text, &sans, hl);
                }
            }
        }
        // Values that break the column's rules get a red underline.
        for col in vis_cols.clone() {
            let Some(rule) = &col_rules[col] else {
                continue;
            };
            for r in vis_rows.clone() {
                let v = st.sheet.get(r, col);
                if !v.trim().is_empty() && rule.check(v).is_err() {
                    let b = cell(r, col);
                    self.fill(
                        rect(b.min.x + 4.0, b.max.y - 4.0, b.width() - 8.0, 2.0),
                        t::RED,
                    );
                }
            }
        }
        // Grid lines.
        for col in vis_cols.start..=vis_cols.end.min(cols) {
            self.fill(rect(col_x(col), oy, 1.0, vh), t::GRIDLINE);
        }
        for r in vis_rows.start..=vis_rows.end {
            self.fill(rect(col_x(0), row_y(r), xs[cols] - xs[0], 1.0), t::GRIDLINE);
        }
        if let Some(b) = body_range {
            self.outline(b, 1.0, 0.0, t::ACCENT);
        }
        if st.sel.0 > 0 && !editing {
            self.outline(cell(st.sel.0, st.sel.1), 2.0, 2.0, t::ACCENT);
        }

        // --- pinned row-number gutter
        self.fill(rect(ox, oy, gutter, vh), t::HEADER_BG);
        for r in vis_rows.clone() {
            let selected = (r0..=r1).contains(&r);
            let y = row_y(r);
            if selected {
                self.fill(rect(ox, y, gutter, ROW_H), t::HEADER_SEL);
            }
            let colour = if selected { t::ACCENT } else { t::DIM };
            let galley = self.layout(&r.to_string(), mono.clone(), colour);
            let x = ox + gutter - PAD_X - galley.size().x;
            self.text(galley, x, y, ROW_H, rect(ox, y, gutter, ROW_H));
        }
        self.fill(rect(ox + gutter, oy, 1.0, vh), t::GRIDLINE);

        // --- pinned header row
        self.fill(rect(ox, oy, vw, HEADER_H), t::HEADER_BG);
        for col in vis_cols.clone() {
            let b = cell(0, col);
            let in_cols = (c0..=c1).contains(&col);
            if in_cols {
                self.fill(b, t::HEADER_SEL);
            }
            if in_cols && multi && r0 == 0 {
                self.fill(b, t::RANGE_FILL);
            }
            let text = st.sheet.get(0, col);
            if is_match(text) {
                self.fill(b, t::MATCH_FILL);
            }
            if let Some((0, yc0, _, yc1, left)) = yank
                && (yc0..=yc1).contains(&col)
            {
                self.fill(b, t::YANK_FILL.fade(left));
            }
            let (shown, colour) = if text.is_empty() {
                (col_name(col), t::DIM)
            } else {
                (text.lines().next().unwrap_or("").to_owned(), t::HEADER_TEXT)
            };
            let galley = self.layout(&shown, bold.clone(), colour);
            let clip = rect(b.min.x + PAD_X, oy, b.width() - 2.0 * PAD_X, HEADER_H);
            self.text(galley, b.min.x + PAD_X, oy, HEADER_H, clip);
            self.fill(rect(b.max.x, oy, 1.0, HEADER_H), t::GRIDLINE);
        }
        self.fill(rect(ox, oy + HEADER_H, vw, 1.0), t::GRIDLINE);
        if st.sel.0 == 0 && !editing {
            self.outline(cell(0, st.sel.1), 2.0, 2.0, t::ACCENT);
        }
        // Corner.
        self.fill(rect(ox, oy, gutter, HEADER_H), t::HEADER_BG);
        self.fill(rect(ox + gutter, oy, 1.0, HEADER_H), t::GRIDLINE);
        self.fill(rect(ox, oy + HEADER_H, gutter, 1.0), t::GRIDLINE);

        // Search peek: if the cursor is on a match whose text is cut off,
        // drop down the full, wrapped text with the matches highlighted.
        if let Some((q, lower)) = hl
            && !editing
            && !multi
        {
            let (r, col) = st.sel;
            let text = st.sheet.get(r, col);
            let b = cell(r, col);
            let first = text.lines().next().unwrap_or("");
            let truncated = text.contains('\n')
                || self.layout(first, sans.clone(), t::TEXT).size().x > b.width() - 2.0 * PAD_X;
            if truncated && is_match(text) {
                self.peek(b, text, &sans, q, lower);
            }
        }

        // --- in-cell editor
        if let Some(ed) = &st.editing
            && st.sel.0 < rows
            && st.sel.1 < cols
        {
            let b = cell(st.sel.0, st.sel.1);
            let (x, y) = (b.min.x, b.min.y);
            let (w, h) = (b.width().max(220.0), b.height());
            let edit = rect(x, y, w, h);
            self.rounded(edit, 2.0, t::BLACK2);
            self.outline(edit, 2.0, 2.0, t::ACCENT);
            let inner_w = w - 2.0 * PAD_X;
            let text = &ed.field.text;
            let cursor = ed.field.cursor.min(text.len());
            let cursor_x = self.layout(&text[..cursor], sans.clone(), t::TEXT).size().x;
            // Long text scrolls so the cursor stays visible.
            let shift = (cursor_x - inner_w + 4.0).max(0.0);
            let clip = rect(x + PAD_X - 2.0, y, inner_w + 4.0, h);
            let galley = self.layout(text, sans.clone(), t::TEXT);
            if ed.field.all_selected {
                let sel = rect(x + PAD_X - shift, y + 5.0, galley.size().x, h - 10.0);
                self.p
                    .with_clip_rect(clip.intersect(self.p.clip_rect()))
                    .rect_filled(sel, 2.0, c(t::WAVE_BLUE));
            }
            self.text(galley, x + PAD_X - shift, y, h, clip);
            let caret = rect(x + PAD_X + cursor_x - shift, y + 6.0, 2.0, h - 12.0);
            self.fill(caret, t::ACCENT);
            self.caret = Some(caret);
        }

        // --- dropdown under the cell editor
        let options = st.current_completions();
        let ed = st.editing.as_ref()?;
        if options.is_empty() {
            return None;
        }
        let picked = ed.pick.filter(|_| ed.pick_for == ed.field.text);
        // In a list column, Enter takes the best match even without a
        // highlight, so show that one softly.
        let is_list = col_rules
            .get(st.sel.1)
            .and_then(Option::as_ref)
            .is_some_and(|r| r.one_of().is_some());
        let implicit =
            (picked.is_none() && is_list && !ed.field.text.trim().is_empty()).then_some(0);
        let b = cell(st.sel.0, st.sel.1);
        let w = b.width().max(220.0);
        let h = options.len() as f32 * DROPDOWN_ITEM_H + 8.0;
        let mut top = b.max.y + 2.0;
        if top + h > oy + vh {
            top = b.min.y - 2.0 - h; // no room below: open upwards
        }
        let x = b.min.x;
        let list = rect(x, top, w, h);
        self.rounded(rect(x, top + 3.0, w, h), 4.0, t::SHADOW);
        self.rounded(list, 4.0, t::BLACK2);
        self.outline(list, 1.0, 4.0, t::BLACK5);
        for (i, option) in options.iter().enumerate() {
            let row = rect(
                x + 4.0,
                top + 4.0 + i as f32 * DROPDOWN_ITEM_H,
                w - 8.0,
                DROPDOWN_ITEM_H,
            );
            if picked == Some(i) {
                self.rounded(row, 3.0, t::BLACK5);
                self.fill(rect(x + 4.0, row.min.y, 2.0, DROPDOWN_ITEM_H), t::ACCENT);
            } else if implicit == Some(i) {
                self.rounded(row, 3.0, t::BLACK4);
            }
            let galley = self.layout(option, sans.clone(), t::TEXT);
            self.text(galley, x + 4.0 + PAD_X, row.min.y, DROPDOWN_ITEM_H, row);
        }
        Some((list, options))
    }

    /// A cell's text: first line only, numbers right-aligned, links blue and
    /// underlined, search matches highlighted behind the text.
    fn cell_text(&self, b: Rect, text: &str, font: &FontId, hl: Option<(&str, &str)>) {
        let first = text.lines().next().unwrap_or("");
        let shown = if first.len() < text.len() {
            format!("{first} …")
        } else {
            first.to_owned()
        };
        let colour = if looks_numeric(text) {
            t::NUMBER
        } else if looks_date(text) {
            t::DATE
        } else {
            t::TEXT
        };
        let matches = hl.map_or_else(Vec::new, |(q, lower)| match_spans(first, q, lower));
        let job = styled_job(&shown, font, colour, &link_spans(first), &matches, None);
        let galley = self.p.layout_job(job);
        let (x, w) = (b.min.x + PAD_X, b.width() - 2.0 * PAD_X);
        let tx = if looks_numeric(text) {
            x + w - galley.size().x
        } else {
            x
        };
        self.text(
            galley,
            tx,
            b.min.y,
            b.height(),
            rect(x, b.min.y, w, b.height()),
        );
    }

    /// The full, wrapped text of a cell, dropped down over the rows below it.
    fn peek(&self, cell: Rect, text: &str, font: &FontId, query: &str, lower: &str) {
        let (vw, vh) = self.st.view;
        let (ox, oy) = (self.o.x, self.o.y);
        let width = cell.width().max(320.0).min(vw - 16.0);
        let job = styled_job(
            text,
            font,
            t::TEXT,
            &[],
            &match_spans(text, query, lower),
            Some(width - 2.0 * PAD_X),
        );
        let galley = self.p.layout_job(job);
        let h = galley.size().y + 12.0;
        let (mut x, mut y) = (cell.min.x, cell.min.y);
        if y + h > oy + vh {
            y = (cell.max.y - h).max(oy);
        }
        x = x.min(ox + vw - width - 4.0);
        let b = rect(x, y, width, h);
        self.rounded(rect(x, y + 3.0, width, h), 3.0, t::SHADOW);
        self.rounded(b, 3.0, t::BLACK2);
        self.outline(b, 1.5, 3.0, t::ACCENT);
        self.p.galley(pos2(x + PAD_X, y + 6.0), galley, c(t::TEXT));
    }
}

/// Lay out `text`: links blue and underlined, `matches` (byte ranges) with the
/// search highlight behind them. Wrapped at `wrap` if given.
fn styled_job(
    text: &str,
    font: &FontId,
    colour: Colour,
    links: &[(usize, usize)],
    matches: &[(usize, usize)],
    wrap: Option<f32>,
) -> LayoutJob {
    let mut cuts: Vec<usize> = vec![0, text.len()];
    for &(a, b) in links.iter().chain(matches) {
        cuts.extend([a.min(text.len()), b.min(text.len())]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let inside =
        |spans: &[(usize, usize)], at: usize| spans.iter().any(|&(a, b)| a <= at && at < b);
    let mut job = LayoutJob::default();
    if let Some(w) = wrap {
        job.wrap.max_width = w;
    }
    for w in cuts.windows(2).filter(|w| w[1] > w[0]) {
        let mut format = TextFormat::simple(font.clone(), c(colour));
        if inside(links, w[0]) {
            format.color = c(t::BLUE);
            format.underline = Stroke::new(1.0, c(t::BLUE));
        }
        if inside(matches, w[0]) {
            format.background = c(t::MATCH_TEXT);
        }
        job.append(&text[w[0]..w[1]], 0.0, format);
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Vec2 = vec2(1000.0, 700.0);

    fn view() -> (egui::Context, SheetView) {
        let mut st = State::blank();
        st.sheet.restore(vec![
            vec!["Album".into(), "Rating".into(), "Mood".into()],
            vec!["Kid A".into(), "10".into(), "chill".into()],
            vec!["OK Computer".into(), "9".into(), "sad".into()],
            vec!["Untrue".into(), "10".into(), "sad".into()],
        ]);
        let ctx = egui::Context::default();
        let v = SheetView::with_state(&ctx, st);
        (ctx, v)
    }

    fn frame(ctx: &egui::Context, v: &mut SheetView, events: Vec<Event>) -> egui::PlatformOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| v.show(ui));
        out.textures_delta.clear();
        out.platform_output
    }

    fn key(key: EKey, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Typing as egui-winit reports it: a key event, then its text.
    fn typed(s: &str) -> Vec<Event> {
        s.chars()
            .flat_map(|ch| {
                let k = match ch {
                    ' ' => EKey::Space,
                    _ => EKey::from_name(&ch.to_ascii_uppercase().to_string())
                        .unwrap_or(EKey::Questionmark),
                };
                let shift = Modifiers {
                    shift: ch.is_uppercase(),
                    ..Default::default()
                };
                [key(k, shift), Event::Text(ch.to_string())]
            })
            .collect()
    }

    fn click(p: Pos2, count: usize) -> Vec<Event> {
        let mut events = vec![Event::PointerMoved(p)];
        for _ in 0..count {
            for pressed in [true, false] {
                events.push(Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                });
            }
        }
        events
    }

    /// The centre of a cell on screen, as last drawn.
    fn centre(v: &SheetView, (r, col): Cell) -> Pos2 {
        let xs = v.st.col_edges();
        let x = v.grid.min.x + (xs[col] + xs[col + 1]) / 2.0 - v.st.scroll.0;
        let y = v.grid.min.y + State::row_y(r) + ROW_H / 2.0 - v.st.scroll.1;
        pos2(x, y)
    }

    #[test]
    fn keys_and_text_reach_the_sheet() {
        let (ctx, mut v) = view();
        frame(&ctx, &mut v, vec![]);
        frame(&ctx, &mut v, typed("jl"));
        assert_eq!(v.st.sel, (2, 1));
        // A appends; Enter commits and moves down.
        let mut events = typed("A");
        events.extend(typed("8 "));
        events.push(key(EKey::Enter, Modifiers::default()));
        frame(&ctx, &mut v, events);
        assert!(v.st.editing.is_none());
        assert_eq!(v.st.sheet.get(2, 1), "98 ");
        assert_eq!(v.st.sel, (3, 1));
    }

    #[test]
    fn clipboard_events_copy_and_paste() {
        let (ctx, mut v) = view();
        frame(&ctx, &mut v, vec![]);
        let out = frame(&ctx, &mut v, vec![Event::Copy]);
        let copied = out
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Kid A"));
        assert!(copied);
        frame(&ctx, &mut v, vec![Event::Paste("Burial".into())]);
        assert_eq!(v.st.sheet.get(1, 0), "Burial");
    }

    #[test]
    fn input_method_text_goes_into_the_editor() {
        let (ctx, mut v) = view();
        frame(&ctx, &mut v, vec![]);
        frame(&ctx, &mut v, typed("ji"));
        let out = frame(
            &ctx,
            &mut v,
            vec![Event::Ime(egui::ImeEvent::Commit("ぼく".into()))],
        );
        assert_eq!(v.st.editing.as_ref().unwrap().field.text, "OK Computerぼく");
        // The editor asks for the input method at its cursor.
        assert!(out.ime.is_some());
    }

    #[test]
    fn clicks_select_and_double_click_edits() {
        let (ctx, mut v) = view();
        frame(&ctx, &mut v, vec![]);
        let p = centre(&v, (3, 2));
        frame(&ctx, &mut v, click(p, 1));
        assert_eq!(v.st.sel, (3, 2));
        assert!(v.st.editing.is_none());
        frame(&ctx, &mut v, click(p, 1));
        assert!(v.st.editing.is_some());
    }

    #[test]
    fn new_tab_and_dialogs_draw() {
        let (ctx, mut v) = view();
        frame(&ctx, &mut v, vec![]);
        frame(
            &ctx,
            &mut v,
            vec![key(
                EKey::N,
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            )],
        );
        assert_eq!(v.st.tab_count(), 2);
        frame(&ctx, &mut v, typed(" t"));
        assert!(v.st.naming.is_some());
        frame(&ctx, &mut v, typed("songs"));
        frame(&ctx, &mut v, vec![]);
        assert_eq!(v.st.naming.as_ref().unwrap().field.text, "songs");
        frame(&ctx, &mut v, vec![key(EKey::Escape, Modifiers::default())]);
        assert!(v.st.naming.is_none());
    }
}
