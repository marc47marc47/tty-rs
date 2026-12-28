//! Drives the real UI code with synthetic pointer input: what is on screen, and
//! what a click does. Native file dialogs are outside egui and are not covered.
use crate::app::App;
use eframe::egui::{self, Pos2, Rect};

/// The app rendered headlessly at the default window size.
pub(crate) struct Screen {
    pub app: App,
    ctx: egui::Context,
    time: f64,
}

fn collect(shape: &egui::Shape, texts: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            Rect::from_min_size(text.pos, text.galley.size()),
        )),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, texts)),
        _ => {}
    }
}

impl Screen {
    pub fn new() -> Self {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        Self::with(App::new(&cc, true), ctx)
    }
    pub fn with(app: App, ctx: egui::Context) -> Self {
        let mut screen = Self {
            app,
            ctx,
            time: 0.0,
        };
        // The first frames only size the layout.
        screen.frame(vec![]);
        screen.frame(vec![]);
        screen
    }
    /// Renders one frame and returns every piece of text that was painted.
    pub fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
        self.time += 1.0 / 60.0;
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 820.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| crate::ui::render(app, ui),
        );
        let mut texts = vec![];
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut texts);
        }
        output.textures_delta.clear();
        texts
    }
    /// Centres of every painted text equal to `text`, left to right, top to bottom.
    pub fn places(&mut self, text: &str) -> Vec<Pos2> {
        let mut places: Vec<Pos2> = self
            .frame(vec![])
            .into_iter()
            .filter(|(painted, _)| painted == text)
            .map(|(_, rect)| rect.center())
            .collect();
        places.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
        places
    }
    /// True when some widget has the keyboard.
    pub fn focused(&self) -> bool {
        self.ctx.memory(|memory| memory.focused().is_some())
    }
    pub fn shows(&mut self, text: &str) -> bool {
        !self.places(text).is_empty()
    }
    /// True when some painted text contains `part`.
    pub fn mentions(&mut self, part: &str) -> bool {
        self.frame(vec![])
            .iter()
            .any(|(painted, _)| painted.contains(part))
    }
    pub fn click_at(&mut self, point: Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(point)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![]);
    }
    /// Clicks the `index`-th widget labelled exactly `text`.
    pub fn click(&mut self, text: &str, index: usize) {
        let places = self.places(text);
        let point = *places.get(index).unwrap_or_else(|| {
            panic!(
                "{text:?} #{index} is not on screen ({} found)",
                places.len()
            )
        });
        self.click_at(point);
    }
    /// Rests the pointer on a widget long enough for its tooltip.
    pub fn hover(&mut self, text: &str) {
        let point = self.places(text)[0];
        self.frame(vec![egui::Event::PointerMoved(point)]);
        for _ in 0..90 {
            self.frame(vec![]);
        }
    }
}

#[test]
fn ui_tabs_switch_and_the_ssh_tab_has_no_serial_row() {
    let mut screen = Screen::new();
    // The six main tabs are the first row, in this order.
    let tabs = ["接收", "多條指令", "波形", "收發檢視", "SSH", "終端"];
    let places: Vec<Pos2> = tabs.iter().map(|tab| screen.places(tab)[0]).collect();
    assert!(places.windows(2).all(|pair| pair[0].x < pair[1].x));
    assert!(places.iter().all(|place| place.y < 30.0));
    for removed in ["串列埠助手", "Rust · egui", "MCP / WebView", "介面預覽"] {
        assert!(!screen.shows(removed), "{removed} is still shown");
    }
    assert!(screen.shows("開啟連線") && screen.shows("8N1 · 無流控"));

    screen.click("SSH", 0);
    assert_eq!(screen.app.tab, 4);
    assert!(!screen.shows("開啟連線"), "serial settings on the SSH tab");
    assert!(!screen.shows("進階"));
    assert!(screen.shows("尚未建立 SSH 連線"));
    // With no session yet the connection form is offered right away.
    assert!(screen.shows("新增 SSH 連線") && screen.shows("主機") && screen.shows("連線"));

    screen.click("終端", 0);
    assert_eq!(screen.app.tab, 5);
    assert!(screen.shows("互動終端") && screen.shows("開啟連線"));
    screen.click("多條指令", 0);
    assert_eq!(screen.app.tab, 1);
    assert!(screen.shows("匯入舊 INI"));
}

#[test]
fn ui_advanced_and_checksum_rows_toggle() {
    let mut screen = Screen::new();
    for hidden in ["資料位元", "同位檢查", "停止位元", "流量控制", "DTR", "RTS"] {
        assert!(!screen.shows(hidden), "{hidden} shown while collapsed");
    }
    screen.click("進階", 0);
    assert!(screen.app.advanced);
    for shown in ["資料位元", "同位檢查", "停止位元", "流量控制", "DTR", "RTS"] {
        assert!(screen.shows(shown), "{shown} missing when expanded");
    }
    screen.click("進階", 0);
    assert!(!screen.app.advanced && !screen.shows("資料位元"));

    assert!(!screen.shows("起始位元組（從 1 起算）"));
    screen.click("校驗：無", 0);
    assert!(screen.app.checksum_open);
    assert!(screen.shows("附加校驗") && screen.shows("起始位元組（從 1 起算）"));
    screen.click("校驗：無", 0);
    assert!(!screen.app.checksum_open && !screen.shows("附加校驗"));
    // A checksum that is in use keeps its settings visible.
    screen.app.settings.checksum = 1;
    assert!(screen.shows("校驗：Modbus CRC16") && screen.shows("附加校驗"));
}

#[test]
fn ui_port_and_baud_menus() {
    let mut screen = Screen::new();
    assert_eq!(
        screen.places("選").len(),
        2,
        "one menu each for port and baud"
    );
    assert!(!screen.shows("921600"));
    screen.click("選", 1);
    for rate in ["9600", "115200", "921600"] {
        assert!(screen.shows(rate), "{rate} missing from the baud menu");
    }
    screen.click("921600", 0);
    assert_eq!(screen.app.settings.baud, "921600");
    assert!(!screen.shows("460800"), "the menu closes after a choice");

    // Opening the port menu refreshes the list; closing it arms the next refresh.
    screen.app.ports = vec!["STALE-PORT".into()];
    assert!(!screen.app.ports_menu_open);
    screen.click("選", 0);
    assert!(screen.app.ports_menu_open);
    assert!(!screen.app.ports.contains(&"STALE-PORT".to_owned()));
    let listed = screen.app.ports.clone();
    match listed.first() {
        Some(port) => assert!(screen.shows(port)),
        None => assert!(screen.shows("找不到串列埠")),
    }
    // A click elsewhere closes the menu.
    screen.click_at(egui::pos2(640.0, 400.0));
    screen.frame(vec![]);
    assert!(!screen.app.ports_menu_open);
}

#[test]
fn ui_ssh_form_and_session_strip() {
    use serial_assistant_rust::session::State;
    let mut screen = Screen::new();
    screen.click("SSH", 0);
    assert!(screen.app.workspace.form_open);
    for field in [
        "已儲存",
        "主機",
        "使用者",
        "私鑰",
        "名稱",
        "儲存設定",
        "連線",
    ] {
        assert!(screen.shows(field), "{field} missing from the form");
    }
    screen.click("+", 0);
    assert!(!screen.app.workspace.form_open && !screen.shows("私鑰"));
    // Without a session and without the form there is a button to bring it back.
    screen.click("新增 SSH 連線", 0);
    assert!(screen.app.workspace.form_open && screen.shows("私鑰"));
    screen.click("+", 0);

    // A session tab: status dot, caption, close button; details in the status line.
    screen.app.workspace.fixture_tab();
    let id = screen.app.workspace.tabs[0].identity;
    assert!(screen.shows("demo@fixture（傳輸）") && screen.shows("×"));
    assert!(screen.mentions("demo@fixture:22 · Disconnected · 80×24"));
    assert!(!screen.shows("重新連線"));
    // The synthetic transfer of the fixture is drawn as a progress line.
    assert!(screen.mentions("上傳 2/3  fixture-file.bin") && screen.shows("取消"));
    assert!(screen.mentions("45%  1.9 MB / 4.2 MB"));

    // × on a live session closes it; reconnect is offered only then.
    screen.click("×", 0);
    let state = |screen: &Screen| screen.app.workspace.manager.get(id.session).unwrap().state;
    assert_eq!(state(&screen), State::Closed);
    assert_eq!(screen.app.workspace.tabs.len(), 1);
    assert!(screen.shows("重新連線"));
    // × on a closed session removes its tab.
    screen.click("×", 0);
    assert!(screen.app.workspace.tabs.is_empty());
    assert!(screen.shows("尚未建立 SSH 連線"));
}

#[test]
fn ui_hover_texts() {
    let mut screen = Screen::new();
    screen.click("終端", 0);
    assert!(!screen.mentions("回覆終端查詢"));
    screen.hover("互動終端");
    assert!(screen.mentions("回覆終端查詢"), "checkbox tooltip");

    screen.click("SSH", 0);
    screen.click("+", 0);
    screen.app.workspace.fixture_tab();
    assert!(!screen.mentions("Ctrl+Shift+C"));
    // Empty part of the session strip, right of the tabs.
    let plus = screen.places("+")[0];
    let empty = egui::pos2(plus.x + 300.0, plus.y);
    screen.frame(vec![egui::Event::PointerMoved(empty)]);
    for _ in 0..90 {
        screen.frame(vec![]);
    }
    assert!(screen.mentions("Ctrl+Shift+C"), "session strip tooltip");
}
