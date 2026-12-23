#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
use serial_assistant_rust::{layout, protocol};
mod codec;
mod legacy;
#[cfg(windows)]
mod port;
#[cfg(not(windows))]
#[path = "portable_port.rs"]
mod port;
mod settings;
#[cfg(test)]
#[path = "../test/support/ssh.rs"]
mod ssh_fixture;
mod terminal_view;
mod transport;
mod ui;
mod wave;
mod worker;
mod workspace;
mod workspace_ui;

fn main() -> eframe::Result {
    if std::env::args().any(|arg| arg == "--mcp") {
        if let Err(e) = protocol::stdio() {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Err(e) = layout::ensure() {
        eprintln!("Directory setup failed: {e}");
    }
    let preview = std::env::args().any(|arg| arg == "--preview");
    let pinned = !preview
        && settings::Settings::read()
            .map(|s| s.pinned)
            .unwrap_or(false);
    let image = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .expect("embedded icon")
        .into_rgba8();
    let icon = eframe::egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_visible(!std::env::args().any(|arg| arg == "--hidden"))
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([900.0, 650.0])
            .with_window_level(if pinned {
                eframe::egui::WindowLevel::AlwaysOnTop
            } else {
                eframe::egui::WindowLevel::Normal
            }),
        ..Default::default()
    };
    eframe::run_native(
        "離線串列埠助手 · Rust",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, preview)))),
    )
}
