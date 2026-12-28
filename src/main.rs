#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
use serial_assistant_rust::{layout, protocol};
mod codec;
mod connection_ui;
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
mod ssh_form;
#[cfg(test)]
mod terminal_input_tests;
mod terminal_select;
mod terminal_view;
mod transfer_ui;
mod transport;
mod ui;
mod ui_check;
#[cfg(test)]
mod ui_tests;
mod wave;
mod worker;
mod worker_transfer;
mod workspace;
mod workspace_transfer;
mod workspace_ui;

fn main() -> eframe::Result {
    // `--rz` / `--sz FILE…`: act as the built-in ZMODEM programs on stdin/stdout.
    let arguments: Vec<String> = std::env::args().collect();
    if let Some(code) = serial_assistant_rust::lrzsz::from_app_arguments(&arguments) {
        std::process::exit(code);
    }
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
    let preview = std::env::args().any(|arg| matches!(arg.as_str(), "--preview" | "--check-ui"));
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
