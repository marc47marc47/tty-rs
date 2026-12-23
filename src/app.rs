use crate::{
    codec::{self, Utf8Stream},
    legacy, port,
    settings::{Preset, Settings},
    wave::Wave,
    worker::{Command, Event, Worker},
};
use chrono::Local;
use eframe::egui;
use std::{
    fs::{self, File},
    io::Write,
    time::{Duration, Instant},
};

pub struct App {
    pub workspace: crate::workspace::Workspace,
    pub settings: Settings,
    pub ports: Vec<String>,
    pub worker: Option<Worker>,
    pub connected: bool,
    pub busy: bool,
    pub file_sending: bool,
    file_generation: u64,
    pub output: String,
    pub trace: String,
    pub trace_enabled: bool,
    pub capture: Option<File>,
    pub decoder: Utf8Stream,
    pub wave: Wave,
    pub received: u64,
    pub transmitted: u64,
    pub status: String,
    pub error: Option<String>,
    pub checksum_result: String,
    pub tab: usize,
    pub selected: Option<usize>,
    pub schedule: Option<Schedule>,
    pub preview: bool,
    pub started: Instant,
    pub skip_save: bool,
    monitor: Option<serial_assistant_rust::runtime::Service>,
}

pub struct Schedule {
    pub rows: Vec<Preset>,
    pub index: usize,
    pub next: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, preview: bool) -> Self {
        let windows_font = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:/Windows".into())
            .join("Fonts/msjh.ttc");
        let mut font_paths = vec![
            windows_font,
            "/System/Library/Fonts/PingFang.ttc".into(),
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into(),
        ];
        if let Some(path) = std::env::var_os("TTY_RS_FONT") {
            font_paths.insert(0, path.into());
        }
        if let Some(bytes) = font_paths.iter().find_map(|path| fs::read(path).ok()) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("jhenghei".into(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                let fallbacks = fonts.families.entry(family.clone()).or_default();
                if family == egui::FontFamily::Monospace {
                    fallbacks.push("jhenghei".into());
                } else {
                    fallbacks.insert(0, "jhenghei".into());
                }
            }
            cc.egui_ctx.set_fonts(fonts);
        }
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(17.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(17.0));
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        cc.egui_ctx.set_global_style(style);
        let (settings, error) = if preview {
            (Settings::default(), None)
        } else {
            match Settings::read() {
                Ok(s) => (s, None),
                Err(e) => (
                    Settings::default(),
                    Some(format!("無法讀取設定，已使用預設值：{e}")),
                ),
            }
        };
        let mut app = Self {
            workspace: crate::workspace::Workspace::default(),
            monitor: None,
            settings,
            ports: vec![],
            worker: None,
            connected: false,
            busy: false,
            file_sending: false,
            file_generation: 0,
            output: String::new(),
            trace: String::new(),
            trace_enabled: false,
            capture: None,
            decoder: Utf8Stream::default(),
            wave: Wave::default(),
            received: 0,
            transmitted: 0,
            status: "串列埠未開啟".into(),
            error,
            checksum_result: String::new(),
            tab: 0,
            selected: None,
            schedule: None,
            preview,
            started: Instant::now(),
            skip_save: false,
        };
        app.refresh_ports();
        if !preview {
            crate::layout::log("Application started");
            match serial_assistant_rust::runtime::Service::start() {
                Ok(service) => app.monitor = Some(service),
                Err(e) => app.fail(format!("MCP/WebView 服務啟動失敗：{e}")),
            }
        }
        app
    }

    pub fn fail(&mut self, message: impl ToString) {
        if !self.preview {
            crate::layout::log(&format!("ERROR {}", message.to_string()));
        }
        self.error = Some(message.to_string());
    }

    pub fn refresh_ports(&mut self) {
        match port::available() {
            Ok(ports) => {
                self.ports = ports;
                if self.settings.port.is_empty() {
                    self.settings.port = self.ports.first().cloned().unwrap_or_default();
                }
            }
            Err(e) => self.fail(e),
        }
    }

    pub fn toggle_port(&mut self) {
        if self.worker.is_some() {
            self.disconnect();
        } else {
            self.decoder.reset();
            let kind = match self.settings.mode.as_str() {
                "TCP Client" => serial_assistant_rust::session::Kind::TcpClient,
                "TCP Server" => serial_assistant_rust::session::Kind::TcpServer,
                "UDP" => serial_assistant_rust::session::Kind::Udp,
                _ => serial_assistant_rust::session::Kind::Serial,
            };
            self.workspace.raw_begin(kind);
            self.status = "正在開啟串列埠…".into();
            self.worker = Some(Worker::start(self.settings.clone()));
        }
    }

    fn disconnect(&mut self) {
        self.workspace.raw_close();
        if !self.preview {
            crate::layout::log("Connection closed; sending stopped");
        }
        self.schedule = None;
        self.worker = None;
        self.connected = false;
        self.busy = false;
        self.file_sending = false;
        self.decoder.reset();
        self.status = "串列埠未開啟".into();
    }

    pub fn command(&mut self, command: Command) -> bool {
        let result = self
            .worker
            .as_ref()
            .ok_or_else(|| "請先開啟串列埠。".to_owned())
            .and_then(|worker| {
                worker
                    .commands
                    .try_send(command)
                    .map_err(|e| format!("串列埠工作佇列：{e}"))
            });
        if let Err(error) = result {
            self.fail(error);
            return false;
        }
        true
    }

    pub fn send(&mut self, text: &str, hex: bool) -> bool {
        if !self.connected {
            self.fail("請先開啟串列埠。");
            return false;
        }
        if self.busy || self.file_sending {
            self.fail("正在發送，請先停止或等待完成。");
            return false;
        }
        match codec::frame(text, hex, &self.settings) {
            Ok((bytes, added)) => {
                if self.settings.mode == "UDP" && bytes.len() > 65_507 {
                    self.fail("單次 UDP 發送不可超過 65507 位元組。");
                    return false;
                }
                self.checksum_result = if added.is_empty() {
                    String::new()
                } else {
                    format!("校驗 {}", codec::hex(&added))
                };
                if self.command(Command::Write(bytes)) {
                    self.busy = true;
                    return true;
                }
            }
            Err(e) => self.fail(e),
        }
        false
    }

    pub fn send_draft(&mut self) {
        self.send(&self.settings.draft.clone(), self.settings.tx_hex);
    }

    pub fn send_selected(&mut self) {
        if let Some(row) = self
            .selected
            .and_then(|i| self.settings.presets.get(i))
            .cloned()
        {
            self.send(&row.text, row.hex);
        } else {
            self.fail("請先選取一條指令。");
        }
    }

    pub fn start_schedule(&mut self, sequence: bool) {
        if !self.connected {
            self.fail("請先開啟串列埠。");
            return;
        }
        if self.busy {
            self.fail("請等待目前發送完成。");
            return;
        }
        let mut rows = if sequence {
            self.settings
                .presets
                .iter()
                .filter(|row| row.enabled)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        if sequence && rows.is_empty() {
            self.fail("請勾選要循環發送的指令。");
            return;
        }
        rows.sort_by_key(|row| row.order);
        for row in &rows {
            if row.delay > 3_600_000 {
                self.fail("延遲須介於 0 至 3600000 毫秒。");
                return;
            }
            if let Err(e) = codec::frame(&row.text, row.hex, &self.settings) {
                self.fail(e);
                return;
            }
        }
        if !sequence
            && let Err(e) = codec::frame(&self.settings.draft, self.settings.tx_hex, &self.settings)
        {
            self.fail(e);
            return;
        }
        self.stop_sending();
        self.schedule = Some(Schedule {
            rows,
            index: 0,
            next: Instant::now(),
        });
    }

    pub fn stop_sending(&mut self) {
        self.schedule = None;
        self.file_generation = self.file_generation.wrapping_add(1);
        if self.worker.is_some() {
            self.command(Command::StopFile);
        }
        self.file_sending = false;
    }

    pub fn send_file(&mut self) {
        if !self.connected {
            self.fail("請先開啟串列埠。");
            return;
        }
        if self.busy {
            self.fail("請等待目前發送完成。");
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .set_title("發送檔案（原始位元組）")
            .pick_file()
        {
            self.stop_sending();
            if self.command(Command::File(path, self.file_generation)) {
                self.file_sending = true;
                self.status = "正在發送檔案".into();
            }
        }
    }

    pub fn import_presets(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SSCOM 設定檔", &["ini"])
            .pick_file()
        {
            let result = (|| -> Result<Vec<Preset>, String> {
                if fs::metadata(&path).map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
                    return Err("設定檔超過 8 MB。".into());
                }
                legacy::import(&fs::read(path).map_err(|e| e.to_string())?)
            })();
            match result {
                Ok(rows) => {
                    self.status = format!("已匯入 {} 條指令", rows.len());
                    self.settings.presets.extend(rows);
                }
                Err(e) => self.fail(e),
            }
        }
    }

    pub fn save_output(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("UTF-8 文字檔", &["txt"])
            .set_file_name("receive.txt")
            .save_file()
        {
            match fs::write(path, &self.output) {
                Ok(()) => self.status = "已儲存接收畫面".into(),
                Err(e) => self.fail(e),
            }
        }
    }

    pub fn toggle_capture(&mut self) {
        if let Some(mut file) = self.capture.take() {
            if let Err(e) = file.flush() {
                self.fail(format!("記錄寫入失敗：{e}"));
            }
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("二進位檔", &["bin"])
            .set_file_name("receive.bin")
            .save_file()
        {
            match File::create(path) {
                Ok(file) => self.capture = Some(file),
                Err(e) => self.fail(e),
            }
        }
    }

    pub fn clear_output(&mut self) {
        self.output.clear();
        self.wave.clear();
        self.decoder.reset();
        self.received = 0;
        self.transmitted = 0;
    }

    fn trace_data(&mut self, direction: &str, bytes: &[u8]) {
        if !self.preview && !bytes.is_empty() {
            crate::layout::log(&format!(
                "{direction} {} B {}{}",
                bytes.len(),
                codec::hex(&bytes[..bytes.len().min(64)]),
                if bytes.len() > 64 { " …" } else { "" }
            ));
        }
        if !self.trace_enabled || bytes.is_empty() {
            return;
        }
        let line = format!(
            "{}  {direction}  {} B  {}{}\n",
            Local::now().format("%H:%M:%S%.3f"),
            bytes.len(),
            codec::hex(&bytes[..bytes.len().min(512)]),
            if bytes.len() > 512 { " …" } else { "" }
        );
        codec::append_bounded(&mut self.trace, &line, 200_000);
    }

    pub fn poll(&mut self) {
        // A finite budget keeps rendering responsive at high receive rates.
        for _ in 0..4 {
            let Some(worker) = &self.worker else {
                break;
            };
            let event = match worker.events.try_recv() {
                Ok(event) => event,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.disconnect();
                    self.fail("串列埠工作執行緒已停止。");
                    break;
                }
            };
            match event {
                Event::Opened => {
                    self.workspace
                        .raw_state(serial_assistant_rust::session::State::Ready);
                    crate::layout::log(&format!(
                        "Connection opened: {} {}",
                        self.settings.mode, self.settings.port
                    ));
                    self.connected = true;
                    self.status = if self.settings.mode == "Serial" {
                        format!("{} 已開啟", self.settings.port)
                    } else {
                        format!("{} 已連線", self.settings.mode)
                    };
                }
                Event::Waiting => {
                    self.workspace
                        .raw_state(serial_assistant_rust::session::State::Listening);
                    crate::layout::log("TCP server waiting for a client");
                    self.connected = false;
                    self.schedule = None;
                    self.file_sending = false;
                    self.busy = false;
                    self.decoder.reset();
                    self.status = format!("TCP Server {} 等待連線", self.settings.local_address);
                }
                Event::Received(bytes) => {
                    let replies = self.workspace.raw_data(&bytes);
                    if !replies.is_empty() && self.schedule.is_none() && !self.file_sending {
                        self.command(Command::TerminalReply(
                            replies.into_iter().flatten().collect(),
                        ));
                    }
                    self.received += bytes.len() as u64;
                    self.wave.history.add(&bytes);
                    self.trace_data("接收", &bytes);
                    if let Some(file) = &mut self.capture
                        && let Err(e) = file.write_all(&bytes)
                    {
                        self.capture = None;
                        self.fail(format!("原始資料記錄失敗：{e}"));
                    }
                    let mut text = if self.settings.rx_hex {
                        format!("{} ", codec::hex(&bytes))
                    } else {
                        self.decoder.push(&bytes)
                    };
                    if !text.is_empty() && self.settings.timestamp {
                        text = format!("\n[{}] {text}", Local::now().format("%H:%M:%S%.3f"));
                    }
                    codec::append_bounded(&mut self.output, &text, 900_000);
                }
                Event::Sent(bytes) => {
                    let _ =
                        self.workspace
                            .manager
                            .apply(serial_assistant_rust::session::Envelope {
                                identity: self.workspace.raw,
                                event: serial_assistant_rust::session::Event::Sent(bytes.len()),
                            });
                    self.transmitted += bytes.len() as u64;
                    self.trace_data("發送", &bytes);
                }
                Event::WriteDone => self.busy = false,
                Event::FileDone(generation) => {
                    if generation == self.file_generation {
                        self.file_sending = false;
                        self.status = "檔案發送完成".into();
                    }
                }
                Event::Error(e) => {
                    self.disconnect();
                    self.status = "收發已停止".into();
                    self.fail(e);
                    break;
                }
            }
        }
        if self.busy {
            return;
        }
        if let Some(mut schedule) = self.schedule.take() {
            if Instant::now() < schedule.next {
                self.schedule = Some(schedule);
                return;
            }
            let (text, hex, delay) = if schedule.rows.is_empty() {
                (
                    self.settings.draft.clone(),
                    self.settings.tx_hex,
                    self.settings.interval,
                )
            } else {
                let row = &schedule.rows[schedule.index];
                let values = (row.text.clone(), row.hex, row.delay);
                schedule.index = (schedule.index + 1) % schedule.rows.len();
                values
            };
            if self.send(&text, hex) {
                schedule.next = Instant::now() + Duration::from_millis(delay.clamp(10, 3_600_000));
                self.schedule = Some(schedule);
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        self.workspace.poll();
        if let Some(monitor) = &self.monitor {
            use std::sync::atomic::Ordering;
            if monitor.shared.show.swap(false, Ordering::Relaxed) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            if monitor.shared.shutdown.swap(false, Ordering::Relaxed) {
                match self.settings.write().and_then(|()| self.workspace.save()) {
                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => crate::layout::log(&format!("Shutdown settings error: {e}")),
                }
            }
            let text: String = self
                .output
                .chars()
                .rev()
                .take(16_000)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            monitor.publish(serde_json::json!({
                "program":"tty-rs", "updated_at":Local::now().to_rfc3339(),
                "sessions":self.workspace.snapshots(self.error.as_deref()),
                "status":self.status, "connected":self.connected, "mode":self.settings.mode,
                "port":self.settings.port, "baud":self.settings.baud, "ports":self.ports,
                "received":self.received, "transmitted":self.transmitted,
                "sending_file":self.file_sending, "scheduled":self.schedule.is_some(),
                "capturing":self.capture.is_some(), "error":self.error,
                "receive_text":text, "samples":self.wave.history.page(self.wave.history.end.saturating_sub(500),500)
            }));
        }
        ctx.request_repaint_after(Duration::from_millis(25));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.preview && self.started.elapsed() > Duration::from_secs(2) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.preview
            && !self.skip_save
            && let Err(e) = self.settings.write().and_then(|()| self.workspace.save())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.fail(format!("無法儲存設定：{e}"));
        }
        crate::ui::render(self, ui);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if !self.preview {
            crate::layout::log("Application stopped");
        }
        self.disconnect();
        if let Some(mut file) = self.capture.take() {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
