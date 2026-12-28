//! Keyboard and mouse behaviour of the terminal widget, which follows PuTTY:
//! every key goes to the remote program, and the clipboard is driven by the mouse.
use crate::terminal_view::view;
use eframe::egui::{self, Modifiers, Pos2, Rect};
use serial_assistant_rust::terminal::Terminal;

struct Bench {
    ctx: egui::Context,
    terminal: Terminal,
    /// Top-left corner of the terminal and the size of one cell.
    origin: Pos2,
    cell: egui::Vec2,
    time: f64,
}
/// What one frame produced.
struct Frame {
    input: Vec<Vec<u8>>,
    copied: Option<String>,
    paste_asked: bool,
}

fn key(key: egui::Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

impl Bench {
    fn new(content: &str) -> Self {
        let mut bench = Self {
            ctx: egui::Context::default(),
            terminal: Terminal::default(),
            origin: Pos2::ZERO,
            cell: egui::Vec2::ZERO,
            time: 0.0,
        };
        bench.terminal.process(content.as_bytes()).unwrap();
        bench.frame(vec![], Modifiers::NONE);
        bench.click(egui::PointerButton::Primary, bench.at(20, 60), 1);
        // The frame the widget asks for after it received the focus.
        bench.frame(vec![], Modifiers::NONE);
        bench
    }
    fn frame(&mut self, events: Vec<egui::Event>, modifiers: Modifiers) -> Frame {
        self.time += 1.0 / 60.0;
        // The window system reports the held modifier keys ahead of the events.
        let mut events = events;
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        let mut input = vec![];
        let (terminal, origin, cell) = (&mut self.terminal, &mut self.origin, &mut self.cell);
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 560.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                // One more widget, so that Tab would have somewhere to go.
                let _ = ui.button("other");
                *origin = ui.cursor().min;
                let font = egui::FontId::monospace(16.0);
                let width = ui
                    .painter()
                    .layout_no_wrap("M".repeat(80), font, egui::Color32::WHITE)
                    .size()
                    .x
                    / 80.0;
                *cell = egui::vec2(width.max(8.0), 21.0);
                input = view(ui, terminal, "bench", true).input;
            },
        );
        output.textures_delta.clear();
        let copied = output
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
        let paste_asked = output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
        });
        Frame {
            input,
            copied,
            paste_asked,
        }
    }
    /// Centre of the cell at (row, column).
    fn at(&self, row: u16, column: u16) -> Pos2 {
        self.origin
            + egui::vec2(
                (f32::from(column) + 0.5) * self.cell.x,
                (f32::from(row) + 0.5) * self.cell.y,
            )
    }
    fn button(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    /// Presses and releases `count` times in quick succession; the last frame is returned.
    fn click(&mut self, button: egui::PointerButton, point: Pos2, count: usize) -> Frame {
        // Long enough after the previous click not to count as one more of a series.
        self.time += 1.0;
        self.frame(vec![egui::Event::PointerMoved(point)], Modifiers::NONE);
        let mut last = None;
        for _ in 0..count {
            self.frame(vec![Self::button(point, button, true)], Modifiers::NONE);
            last = Some(self.frame(vec![Self::button(point, button, false)], Modifiers::NONE));
        }
        last.expect("at least one click")
    }
    fn keys(&mut self, events: Vec<egui::Event>, modifiers: Modifiers) -> Vec<Vec<u8>> {
        self.frame(events, modifiers).input
    }
}

#[test]
fn terminal_input_tab_escape_and_arrows_stay_in_the_terminal() {
    let mut bench = Bench::new("");
    for (pressed, expected) in [
        (egui::Key::Tab, b"\t".to_vec()),
        (egui::Key::Escape, b"\x1b".to_vec()),
        (egui::Key::ArrowLeft, b"\x1b[D".to_vec()),
        (egui::Key::ArrowDown, b"\x1b[B".to_vec()),
        (egui::Key::Tab, b"\t".to_vec()),
        (egui::Key::Escape, b"\x1b".to_vec()),
    ] {
        let sent = bench.keys(vec![key(pressed, Modifiers::NONE)], Modifiers::NONE);
        assert_eq!(sent, [expected], "{pressed:?}");
    }
    // The focus never left: ordinary text still arrives.
    assert_eq!(
        bench.keys(vec![egui::Event::Text("x".into())], Modifiers::NONE),
        [b"x".to_vec()]
    );
    assert_eq!(
        bench.keys(
            vec![key(egui::Key::Tab, Modifiers::SHIFT)],
            Modifiers::SHIFT
        ),
        [b"\x1b[Z".to_vec()]
    );
}

#[test]
fn terminal_input_control_keys_are_sent_as_control_characters() {
    let mut bench = Bench::new("some text");
    // Select something first: Ctrl+C is still an interrupt, as in PuTTY.
    bench.click(egui::PointerButton::Primary, bench.at(0, 1), 2);
    // What the window system delivers for Ctrl+C, Ctrl+X and Ctrl+V.
    let clipboard = vec![
        egui::Event::Copy,
        egui::Event::Cut,
        egui::Event::Paste("from the clipboard".into()),
    ];
    assert_eq!(
        bench.keys(clipboard, Modifiers::CTRL),
        [vec![0x03], vec![0x18], vec![0x16]]
    );
    let control = |pressed| key(pressed, Modifiers::CTRL);
    for (pressed, expected) in [
        (egui::Key::A, 0x01u8),
        (egui::Key::D, 0x04),
        (egui::Key::L, 0x0c),
        (egui::Key::R, 0x12),
        (egui::Key::Z, 0x1a),
        (egui::Key::OpenBracket, 0x1b),
        (egui::Key::Backslash, 0x1c),
        (egui::Key::CloseBracket, 0x1d),
        (egui::Key::Num6, 0x1e),
        (egui::Key::Minus, 0x1f),
        (egui::Key::Slash, 0x1f),
        (egui::Key::Space, 0x00),
        (egui::Key::Num2, 0x00),
    ] {
        assert_eq!(
            bench.keys(vec![control(pressed)], Modifiers::CTRL),
            [vec![expected]],
            "Ctrl+{pressed:?}"
        );
    }
    // Ctrl+- and Ctrl+0 did not zoom the interface.
    bench.keys(vec![control(egui::Key::Num0)], Modifiers::CTRL);
    assert_eq!(bench.ctx.zoom_factor(), 1.0);
    // Shift+Delete, which Windows reports as a cut, is the Delete key.
    assert_eq!(
        bench.keys(vec![egui::Event::Cut], Modifiers::SHIFT),
        [b"\x1b[3;2~".to_vec()]
    );
}

#[test]
fn terminal_input_selecting_copies_like_putty() {
    let mut bench = Bench::new("ls /var/log/syslog now\r\nsecond line here");
    // A double click takes the word, a triple click the line; both copy at once.
    let double = bench.click(egui::PointerButton::Primary, bench.at(0, 8), 2);
    assert_eq!(double.copied.as_deref(), Some("/var/log/syslog"));
    assert!(double.input.is_empty(), "selecting sends nothing");
    let triple = bench.click(egui::PointerButton::Primary, bench.at(1, 3), 3);
    assert_eq!(triple.copied.as_deref(), Some("second line here"));
    // A single click only clears the selection.
    let single = bench.click(egui::PointerButton::Primary, bench.at(5, 5), 1);
    assert_eq!(single.copied, None);

    // Dragging selects, and releasing the button copies.
    let (from, to) = (bench.at(0, 3), bench.at(0, 6));
    bench.frame(vec![egui::Event::PointerMoved(from)], Modifiers::NONE);
    bench.frame(
        vec![Bench::button(from, egui::PointerButton::Primary, true)],
        Modifiers::NONE,
    );
    let moving = bench.frame(vec![egui::Event::PointerMoved(to)], Modifiers::NONE);
    assert_eq!(moving.copied, None, "nothing is copied while dragging");
    let released = bench.frame(
        vec![Bench::button(to, egui::PointerButton::Primary, false)],
        Modifiers::NONE,
    );
    assert_eq!(released.copied.as_deref(), Some("/var"));

    // Ctrl+Shift+C copies the selection again; without one, the whole screen.
    let both = Modifiers::CTRL | Modifiers::SHIFT;
    let again = bench.frame(vec![key(egui::Key::C, both)], both);
    assert_eq!(again.copied.as_deref(), Some("/var"));
    assert!(again.input.is_empty());
    bench.click(egui::PointerButton::Primary, bench.at(5, 5), 1);
    let screen = bench.frame(vec![key(egui::Key::C, both)], both);
    assert!(screen.copied.unwrap().contains("second line here"));
}

#[test]
fn terminal_input_paste_with_the_mouse_or_shift_insert() {
    let mut bench = Bench::new("");
    // The right button asks for the clipboard; its text is then typed.
    let right = bench.click(egui::PointerButton::Secondary, bench.at(3, 3), 1);
    assert!(right.paste_asked && right.input.is_empty());
    // Even with Ctrl held when the text arrives, this is the paste that was asked for.
    assert_eq!(
        bench.keys(vec![egui::Event::Paste("one\ntwo".into())], Modifiers::CTRL),
        [b"one\rtwo".to_vec()]
    );
    // That request is used up: the next Ctrl+V is a control character again.
    assert_eq!(
        bench.keys(vec![egui::Event::Paste("x".into())], Modifiers::CTRL),
        [vec![0x16]]
    );
    // Shift+Insert pastes.
    assert_eq!(
        bench.keys(vec![egui::Event::Paste("abc".into())], Modifiers::SHIFT),
        [b"abc".to_vec()]
    );
    // Ctrl+Shift+V asks for the clipboard as well.
    let both = Modifiers::CTRL | Modifiers::SHIFT;
    let asked = bench.frame(vec![key(egui::Key::V, both)], both);
    assert!(asked.paste_asked && asked.input.is_empty());
    assert_eq!(
        bench.keys(vec![egui::Event::Paste("v".into())], both),
        [b"v".to_vec()]
    );
}

#[test]
fn terminal_input_shift_page_keys_scroll_and_typing_returns() {
    let mut bench = Bench::new("");
    let lines: String = (0..200).map(|line| format!("line {line}\r\n")).collect();
    bench.terminal.process(lines.as_bytes()).unwrap();
    bench.frame(vec![], Modifiers::NONE);
    assert_eq!(bench.terminal.screen().scrollback(), 0);
    let page = |pressed| vec![key(pressed, Modifiers::SHIFT)];
    assert!(
        bench
            .keys(page(egui::Key::PageUp), Modifiers::SHIFT)
            .is_empty()
    );
    let up = bench.terminal.screen().scrollback();
    assert!(up > 5, "scrolled back {up} lines");
    assert!(
        bench
            .keys(page(egui::Key::PageDown), Modifiers::SHIFT)
            .is_empty()
    );
    assert_eq!(bench.terminal.screen().scrollback(), 0);
    bench.keys(page(egui::Key::PageUp), Modifiers::SHIFT);
    // Without Shift the key goes to the program, and the view returns to the live screen.
    assert_eq!(
        bench.keys(
            vec![key(egui::Key::PageUp, Modifiers::NONE)],
            Modifiers::NONE
        ),
        [b"\x1b[5~".to_vec()]
    );
    assert_eq!(bench.terminal.screen().scrollback(), 0);
}
