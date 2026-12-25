#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod shell;
mod ui;

use eframe::egui;
use stash::store;
use std::path::PathBuf;

fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("STASH_DIR").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    #[cfg(windows)]
    let dir = std::env::var_os("LOCALAPPDATA").map(|s| PathBuf::from(s).join("Stash"));
    #[cfg(not(windows))]
    let dir = std::env::var_os("HOME").map(|s| PathBuf::from(s).join(".local/share/stash"));
    dir.ok_or_else(|| anyhow::anyhow!("Укажите папку для данных в STASH_DIR"))
}

fn run() -> anyhow::Result<()> {
    #[cfg(windows)]
    if shell::show_running_instance() {
        return Ok(());
    }
    let db = store::Store::open(&data_dir()?)?;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(ui::logo())
            .with_inner_size([1110., 690.])
            .with_min_inner_size([680., 420.])
            .with_drag_and_drop(true),
        centered: true,
        #[cfg(windows)]
        event_loop_builder: Some(Box::new(desktop::install_paste_handler)),
        ..Default::default()
    };

    eframe::run_native(
        "Stash",
        opts,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, db)))),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))
}

fn main() {
    if let Err(err) = run() {
        #[cfg(windows)]
        rfd::MessageDialog::new()
            .set_title("Stash")
            .set_description(format!("Не удалось запустить Stash.\n{err:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        eprintln!("{err:#}");
        std::process::exit(1);
    }
}
