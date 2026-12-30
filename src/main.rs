#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod article;
#[cfg(windows)]
mod capture;
#[cfg(any(windows, test))]
mod clipboard_source;
#[cfg(any(windows, test))]
mod clipper;
#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod file_export;
mod instance;
#[cfg(windows)]
mod ocr;
#[cfg(windows)]
mod shell;
mod ui;
#[cfg(any(windows, test))]
mod update;

use eframe::egui;
use stash::location::Location;
use stash::store;

fn run() -> anyhow::Result<()> {
    #[cfg(windows)]
    if shell::show_running_instance() {
        return Ok(());
    }
    let location = Location::from_env()?;
    let writer = match instance::Writer::acquire(&location)? {
        Some(writer) => writer,
        None => {
            #[cfg(windows)]
            for _ in 0..60 {
                if shell::show_running_instance() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            anyhow::bail!("Эта библиотека уже открыта в другом экземпляре Stash.");
        }
    };
    let db = store::Store::open_profile(&location)?;
    #[cfg(windows)]
    clipper::setup::refresh(&location);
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
        Box::new(move |cc| {
            let mut app = app::App::new(cc, db, location);
            app.writer = Some(writer);
            Ok(Box::new(app))
        }),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))
}

fn main() {
    // Chrome and Edge start the same EXE with a framed request on stdin.
    // Handle that invocation before the single-instance check or any UI.
    #[cfg(windows)]
    if clipper::serve_if_requested() {
        return;
    }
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
