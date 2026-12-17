#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod fonts;
mod keys;
mod rules;
mod session;
mod sheet;
mod theme;
mod ui;

use std::path::PathBuf;

fn main() -> eframe::Result {
    // Any number of CSV files and/or folders (a folder opens all its CSVs).
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_app_id("vibe-sheet")
            .with_title("vibe-sheet")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([480.0, 320.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "vibe-sheet",
        options,
        Box::new(|cc| Ok(Box::new(ui::SheetView::new(cc, paths)))),
    )
}
