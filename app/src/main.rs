mod app;
mod capture;
mod config;
mod input;
mod mechanics;
mod net;
mod protocol;
mod secure;

#[cfg(test)]
mod origin;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let mut screenshot: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--screenshot" {
            if let Some(path) = args.next() {
                screenshot = Some(PathBuf::from(path));
            }
        } else if arg == "--version" || arg == "-V" {
            println!("Desk Livre {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 760.0])
        .with_min_inner_size([900.0, 620.0])
        .with_title("Desk Livre");
    if screenshot.is_some() {
        viewport = viewport
            .with_active(false)
            .with_window_level(egui::WindowLevel::AlwaysOnBottom);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let shot = screenshot.map(app::Shot::new);
    eframe::run_native(
        "Desk Livre",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, shot)))),
    )
}
