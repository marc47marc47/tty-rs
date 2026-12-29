#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use serial_assistant_rust::{desktop_entry, http, layout, runtime};
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::{Icon, WindowBuilder},
};
use wry::WebViewBuilder;

const INSTALL_ENTRY: &str = "--install-desktop-entry";
const REMOVE_ENTRY: &str = "--remove-desktop-entry";

/// Registers or removes the application-menu entry; `None` for any other start.
fn menu_entry() -> Option<Result<String, String>> {
    let install = std::env::args()
        .skip(1)
        .find_map(|argument| match argument.as_str() {
            INSTALL_ENTRY => Some(true),
            REMOVE_ENTRY => Some(false),
            _ => None,
        })?;
    if !cfg!(target_os = "linux") {
        return Some(Err(
            "desktop entries are a Linux feature; this platform starts the launcher directly"
                .into(),
        ));
    }
    let Some(folder) = desktop_entry::applications(
        std::env::var_os("XDG_DATA_HOME").map(Into::into),
        std::env::var_os("HOME").map(Into::into),
    ) else {
        return Some(Err("neither XDG_DATA_HOME nor HOME is set".into()));
    };
    Some(if install {
        desktop_entry::install(layout::root(), &folder)
            .map(|file| format!("Installed {}", file.display()))
            .map_err(|e| format!("Cannot install the desktop entry: {e}"))
    } else {
        desktop_entry::remove(&folder)
            .map(|removed| {
                let found = if removed { "Removed" } else { "There was no" };
                format!("{found} {}", folder.join(desktop_entry::FILE).display())
            })
            .map_err(|e| format!("Cannot remove the desktop entry: {e}"))
    })
}

fn main() {
    match menu_entry() {
        Some(Ok(message)) => {
            println!("{message}");
            return;
        }
        Some(Err(message)) => {
            layout::log(&format!("Launcher: {message}"));
            eprintln!("{message}");
            std::process::exit(2);
        }
        None => {}
    }
    if let Err(e) = launch() {
        layout::log(&format!("Launcher failed: {e}"));
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn launch() -> Result<(), Box<dyn std::error::Error>> {
    let smoke = std::env::args().any(|arg| arg == "--check-webview");
    layout::ensure()?;
    // The clickable entry next to the launcher follows the folder when it moves.
    if cfg!(target_os = "linux")
        && let Err(e) = desktop_entry::refresh(layout::root())
    {
        layout::log(&format!("Launcher: desktop entry not updated: {e}"));
    }
    let port = runtime::config().map_err(std::io::Error::other)?.port;
    let running = http::request(port, "GET", "/health", "")
        .ok()
        .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
        .is_some_and(|v| v["program"] == "tty-rs");
    let mut child = if !running {
        let executable = layout::root().join("bin").join(if cfg!(windows) {
            "serial-assistant-rust.exe"
        } else {
            "serial-assistant-rust"
        });
        let mut command = Command::new(executable);
        command
            .arg("--hidden")
            .env("TTY_RS_HOME", layout::root())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        Some(command.spawn()?)
    } else {
        None
    };
    let start = Instant::now();
    while http::request(port, "GET", "/health", "").is_err() {
        if let Some(process) = &mut child
            && let Some(status) = process.try_wait()?
        {
            return Err(format!("Desktop app exited: {status}").into());
        }
        if start.elapsed() > Duration::from_secs(15) {
            return Err("Timed out waiting for the app service".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let image = image::load_from_memory(include_bytes!("../assets/icon.png"))?.into_rgba8();
    let icon = Icon::from_rgba(image.clone().into_raw(), image.width(), image.height())?;
    // In the deployment check each stage is logged, so a launcher that stops
    // answering shows how far it came.
    let stage = |name: &str| {
        if smoke {
            layout::log(&format!("WebView deployment check: {name}"));
        }
    };
    stage("starting the window system");
    let event_loop = EventLoop::new();
    stage("creating the window");
    let window = WindowBuilder::new()
        .with_visible(!smoke)
        .with_title("tty-rs · 即時監看")
        .with_inner_size(tao::dpi::LogicalSize::new(1180.0, 850.0))
        .with_window_icon(Some(icon))
        .build(&event_loop)?;
    stage("creating the WebView");
    let base = format!("http://127.0.0.1:{port}");
    let allowed = format!("{base}/");
    let mut web_context = wry::WebContext::new(Some(layout::root().join("data/webview")));
    let loaded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let page_loaded = loaded.clone();
    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_incognito(cfg!(target_os = "macos"))
        .with_url(&base)
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                page_loaded.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })
        .with_navigation_handler(move |url| url.starts_with(&allowed))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny);
    #[cfg(any(windows, target_os = "macos"))]
    let webview = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().ok_or("GTK container unavailable")?)?
    };
    stage("entering the event loop");
    let launched = Instant::now();
    let mut running = false;
    event_loop.run(move |event, _, flow| {
        let _ = &webview;
        if smoke && !running {
            running = true;
            layout::log("WebView deployment check: event loop is running");
        }
        *flow = ControlFlow::Wait;
        if smoke {
            *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(100));
            if loaded.load(std::sync::atomic::Ordering::Relaxed) {
                layout::log("WebView deployment check: page loaded");
                if child.is_some() {
                    let _ = http::request(port, "POST", "/api/shutdown", "");
                }
                *flow = ControlFlow::Exit;
            } else if launched.elapsed() > Duration::from_secs(15) {
                layout::log("WebView deployment check: page load timed out");
                std::process::exit(2);
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            if child.is_some() {
                let _ = http::request(port, "POST", "/api/shutdown", "");
            }
            *flow = ControlFlow::Exit;
        }
    });
}
