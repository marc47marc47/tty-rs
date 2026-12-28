//! Native renderer smoke check with synthetic, clearly marked terminal content.
//! Runs only with --check-ui; no networking, user settings or credentials.
use eframe::egui;
use std::time::{Duration, Instant};

pub struct Check {
    started: Instant,
    requested: bool,
    done: bool,
    image: Option<std::sync::mpsc::Receiver<std::sync::Arc<egui::ColorImage>>>,
    /// Main tab shown while checking (--check-ui-tab=N, default 5).
    pub tab: usize,
}
impl Check {
    pub fn requested() -> Option<Self> {
        let tab = std::env::args()
            .find_map(|a| a.strip_prefix("--check-ui-tab=")?.parse::<usize>().ok())
            .filter(|tab| *tab <= 5)
            .unwrap_or(5);
        std::env::args().any(|a| a == "--check-ui").then(|| Self {
            started: Instant::now(),
            requested: false,
            done: false,
            image: None,
            tab,
        })
    }
    pub fn update(&mut self, ctx: &egui::Context) {
        if self.done {
            return;
        }
        let image = self
            .image
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if let Some(image) = image {
            let result = self.save(&image);
            let directory = crate::layout::root().join("tmp");
            let _ = std::fs::create_dir_all(&directory);
            let terminal_top =
                ctx.data_mut(|d| d.get_temp::<f32>(egui::Id::unique("terminal-top")));
            let result = serde_json::json!({
                "passed": result.is_ok(), "error": result.err(),
                "width": image.size[0], "height": image.size[1],
                "tab": self.tab, "terminal_top": terminal_top,
            });
            let _ = std::fs::write(
                directory.join(format!("ui-check-{}.json", std::process::id())),
                result.to_string(),
            );
            self.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.started.elapsed() > Duration::from_secs(10) {
            self.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if !self.requested && self.started.elapsed() > Duration::from_millis(500) {
            self.requested = true;
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            self.image = Some(receiver);
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |image| {
                    let _ = sender.try_send(image);
                }),
            ));
        }
        ctx.request_repaint_after(Duration::from_millis(25));
    }
    fn save(&self, image: &egui::ColorImage) -> Result<(), String> {
        let colors: std::collections::BTreeSet<_> =
            image.pixels.iter().map(|p| p.to_array()).collect();
        if colors.len() < 64 {
            return Err(format!(
                "Native renderer returned only {} colors",
                colors.len()
            ));
        }
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
        let pixels = image::RgbaImage::from_raw(image.size[0] as u32, image.size[1] as u32, bytes)
            .ok_or("Invalid renderer image")?;
        let directory = crate::layout::root().join("tmp");
        std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        pixels
            .save(directory.join(format!("ui-check-{}.png", std::process::id())))
            .map_err(|e| e.to_string())
    }
}
