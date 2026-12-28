use crate::terminal_select as select;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke};
use serial_assistant_rust::terminal::{Key, Terminal};

const BACKGROUND: Color32 = Color32::from_rgb(12, 18, 27);
/// Longest batch of cells laid out as one piece of text.
const RUN_LIMIT: u16 = 300;

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Color32,
    bold: bool,
    italic: bool,
    underline: bool,
}

/// Adjacent cells drawn with a single galley; `end` is exclusive.
struct Run {
    start: u16,
    end: u16,
    style: Style,
    text: String,
    visible: bool,
}
impl Run {
    fn paint(
        &self,
        painter: &egui::Painter,
        font: &FontId,
        point: Pos2,
        cell_width: f32,
        cell_height: f32,
    ) {
        if !self.visible {
            return;
        }
        let job = egui::text::LayoutJob::single_section(
            self.text.clone(),
            egui::TextFormat {
                font_id: font.clone(),
                color: self.style.fg,
                italics: self.style.italic,
                ..Default::default()
            },
        );
        let galley = painter.layout_job(job);
        painter.galley(point, galley.clone(), self.style.fg);
        if self.style.bold {
            painter.galley(point + egui::vec2(0.4, 0.0), galley, self.style.fg);
        }
        if self.style.underline {
            let width = (self.end - self.start) as f32 * cell_width;
            painter.line_segment(
                [
                    point + egui::vec2(0.0, cell_height - 2.0),
                    point + egui::vec2(width, cell_height - 2.0),
                ],
                Stroke::new(1.0, self.style.fg),
            );
        }
    }
}

/// Width of one terminal cell for the given monospace font. Averaged over a long
/// run: a single glyph's measured width is rounded, and that error would add up
/// across the cells of a batched run.
fn cell_width(ui: &egui::Ui, font: &FontId) -> f32 {
    (ui.painter()
        .layout_no_wrap("M".repeat(80), font.clone(), Color32::WHITE)
        .size()
        .x
        / 80.0)
        .max(8.0)
}

pub struct Output {
    pub input: Vec<Vec<u8>>,
    pub size: (u16, u16),
    pub error: Option<String>,
    /// The widget that takes the keyboard, for callers that hand it the focus.
    pub widget: egui::Id,
}

/// Set while a paste was asked for with the mouse or Ctrl+Shift+V: the clipboard
/// text that arrives next is a paste whatever keys are held.
fn paste_requested() -> egui::Id {
    egui::Id::unique("terminal-paste-requested")
}
fn request_paste(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(paste_requested(), true));
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
}
pub fn view(
    ui: &mut egui::Ui,
    terminal: &mut Terminal,
    id: impl std::hash::Hash + std::fmt::Debug,
    enabled: bool,
) -> Output {
    let font = FontId::monospace(16.0);
    let cell_width = cell_width(ui, &font);
    let cell_height = 21.0;
    let size = ui.available_size().max(egui::vec2(100.0, 100.0));
    let columns = (size.x / cell_width).floor().clamp(2.0, 300.0) as u16;
    let rows = (size.y / cell_height).floor().clamp(2.0, 200.0) as u16;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    // Layout metric read by the --check-ui renderer check.
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::unique("terminal-top"), rect.top()));
    let identity = ui.make_persistent_id(id);
    let mut selection = ui
        .ctx()
        .data_mut(|data| data.get_temp::<select::Span>(identity));
    let screen_size = terminal.screen().size();
    let selectable_rows = rows.min(screen_size.0.get());
    let selectable_columns = columns.min(screen_size.1.get());
    selection = selection.map(|(a, b)| {
        (
            (
                a.0.min(selectable_rows - 1),
                a.1.min(selectable_columns - 1),
            ),
            (
                b.0.min(selectable_rows - 1),
                b.1.min(selectable_columns - 1),
            ),
        )
    });
    let position = |point: Pos2| {
        (
            (((point.y - rect.top()) / cell_height).floor().max(0.0) as u16)
                .min(selectable_rows - 1),
            (((point.x - rect.left()) / cell_width).floor().max(0.0) as u16)
                .min(selectable_columns - 1),
        )
    };
    if response.clicked() || response.drag_started() || response.secondary_clicked() {
        response.request_focus();
    }
    if response.gained_focus() {
        // The key filter below only takes effect on the frame after the focus
        // arrived; make sure that frame happens before the next key does.
        ui.ctx().request_repaint();
    }
    if response.has_focus() {
        // Tab, Esc and the arrow keys belong to the remote program; without this
        // egui uses them to move or drop the keyboard focus.
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        // Ctrl+- and Ctrl+0 are control characters here, not zoom shortcuts.
        ui.ctx()
            .options_mut(|options| options.zoom_with_keyboard = false);
    }
    // As in PuTTY: selecting copies, a double click takes a word, a triple click
    // the line, and the right button pastes.
    let mut copy = false;
    let pointed = response.interact_pointer_pos().map(position);
    if response.triple_clicked()
        && let Some(point) = pointed
    {
        selection = Some(select::line(point.0, selectable_columns));
        copy = true;
    } else if response.double_clicked()
        && let Some(point) = pointed
    {
        selection = Some(select::word(terminal.screen(), point, selectable_columns));
        copy = true;
    } else if response.clicked() {
        selection = None;
        ui.ctx().data_mut(|d| d.remove::<select::Span>(identity));
    }
    if response.secondary_clicked() && enabled {
        request_paste(ui.ctx());
    }
    // A drag is only recognised after the pointer has moved a little: the
    // selection starts where the button went down, not where that was noticed.
    if response.drag_started()
        && let Some(point) = ui
            .input(|i| i.pointer.press_origin())
            .or(response.interact_pointer_pos())
    {
        let p = position(point);
        selection = Some((p, p));
    }
    if response.dragged()
        && let (Some((start, _)), Some(point)) = (selection, response.interact_pointer_pos())
    {
        selection = Some((start, position(point)));
    }
    copy |= response.drag_stopped();
    if copy && let Some(span) = selection {
        let text = select::text(terminal.screen(), span);
        if !text.trim().is_empty() {
            ui.ctx().copy_text(text);
        }
    }
    ui.ctx().data_mut(|data| {
        if let Some(s) = selection {
            data.insert_temp(identity, s);
        }
    });
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, BACKGROUND);
    let screen = terminal.screen();
    let (screen_rows, screen_columns) = screen.size();
    let selected = selection.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
    let limit = screen_columns.get().min(columns);
    for row in 0..screen_rows.get().min(rows) {
        let y = rect.top() + row as f32 * cell_height;
        let at = |col: u16| egui::pos2(rect.left() + col as f32 * cell_width, y);
        let colors = |cell: &vt100::Cell, col: u16| {
            let mut fg = color(cell.fgcolor(), Color32::from_rgb(220, 230, 240));
            let mut bg = color(cell.bgcolor(), BACKGROUND);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if selected.is_some_and(|(a, b)| (a..=b).contains(&(row, col))) {
                bg = Color32::from_rgb(35, 75, 110);
            }
            (fg, bg)
        };
        // Backgrounds first, one rectangle per run that differs from the cleared area.
        let mut fill: Option<(u16, u16, Color32)> = None;
        for col in 0..limit {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (_, bg) = colors(cell, col);
            let width = if cell.is_wide() { 2 } else { 1 };
            match &mut fill {
                Some((_, end, current)) if *current == bg && *end == col => *end += width,
                _ => {
                    if let Some((first, end, shade)) = fill.take() {
                        painter.rect_filled(
                            Rect::from_two_pos(at(first), at(end) + egui::vec2(0.0, cell_height)),
                            0.0,
                            shade,
                        );
                    }
                    if bg != BACKGROUND {
                        fill = Some((col, col + width, bg));
                    }
                }
            }
        }
        if let Some((first, end, shade)) = fill {
            painter.rect_filled(
                Rect::from_two_pos(at(first), at(end) + egui::vec2(0.0, cell_height)),
                0.0,
                shade,
            );
        }
        // Text: printable ASCII with equal attributes is laid out once per run.
        let mut run: Option<Run> = None;
        for col in 0..limit {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (fg, _) = colors(cell, col);
            let style = Style {
                fg,
                bold: cell.bold(),
                italic: cell.italic(),
                underline: cell.underline(),
            };
            let contents = cell.contents();
            let blank = contents.is_empty() || contents == " ";
            let ascii = !cell.is_wide()
                && contents.len() == 1
                && matches!(contents.as_bytes()[0], 0x21..=0x7e);
            if blank || ascii {
                let joins = run.as_ref().is_some_and(|r| {
                    r.end == col
                        && r.end - r.start < RUN_LIMIT
                        && (r.style == style || (blank && !style.underline && !r.style.underline))
                });
                if !joins {
                    if let Some(done) = run.take() {
                        done.paint(&painter, &font, at(done.start), cell_width, cell_height);
                    }
                    run = Some(Run {
                        start: col,
                        end: col,
                        style,
                        text: String::new(),
                        visible: false,
                    });
                }
                let current = run.as_mut().expect("run started above");
                current.text.push_str(if blank { " " } else { contents });
                current.end += 1;
                current.visible |= ascii || style.underline;
                continue;
            }
            if let Some(done) = run.take() {
                done.paint(&painter, &font, at(done.start), cell_width, cell_height);
            }
            let width = if cell.is_wide() { 2 } else { 1 };
            Run {
                start: col,
                end: col + width,
                style,
                text: contents.to_owned(),
                visible: true,
            }
            .paint(&painter, &font, at(col), cell_width, cell_height);
        }
        if let Some(done) = run {
            done.paint(&painter, &font, at(done.start), cell_width, cell_height);
        }
    }
    if !screen.hide_cursor() && response.has_focus() && enabled {
        let (r, c) = screen.cursor_position();
        let p = rect.min + egui::vec2(c as f32 * cell_width, r as f32 * cell_height);
        painter.line_segment(
            [
                p + egui::vec2(0.0, cell_height - 2.0),
                p + egui::vec2(cell_width, cell_height - 2.0),
            ],
            Stroke::new(2.0, Color32::LIGHT_GREEN),
        );
    }
    let mut input = vec![];
    let mut error = None;
    let mut pages = 0i32;
    if response.has_focus() && enabled {
        let events = ui.input(|i| i.events.clone());
        let held = ui.input(|i| i.modifiers);
        let ime = events
            .iter()
            .any(|e| matches!(e, egui::Event::Ime(egui::ImeEvent::Commit(_))));
        for event in events {
            match event {
                // The window system turns Ctrl+C, Ctrl+X and Ctrl+V into clipboard
                // events. As in PuTTY they are control characters for the remote
                // program; copying is done by selecting, pasting with the mouse.
                egui::Event::Copy => input.push(vec![0x03]),
                egui::Event::Cut if held.shift && !held.ctrl => {
                    // Shift+Delete arrives as a cut on Windows.
                    input.push(terminal.key(Key::Delete, false, held.alt, true));
                }
                egui::Event::Cut => input.push(vec![0x18]),
                egui::Event::Paste(text) => {
                    let asked = ui
                        .ctx()
                        .data_mut(|d| d.remove_temp::<bool>(paste_requested()))
                        .is_some();
                    if !asked && held.ctrl && !held.shift {
                        input.push(vec![0x16]);
                        continue;
                    }
                    match terminal.paste(&text) {
                        Ok(data) => input.push(data),
                        Err(message) => error = Some(message.into()),
                    }
                }
                egui::Event::Ime(egui::ImeEvent::Commit(text)) if enabled => {
                    input.push(text.into_bytes())
                }
                egui::Event::Text(text) if enabled && !ime => {
                    let mut data = text.into_bytes();
                    if ui.input(|i| i.modifiers.alt && !i.modifiers.ctrl) {
                        data.insert(0, 27);
                    }
                    input.push(data);
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if enabled => {
                    if (modifiers.ctrl || modifiers.command)
                        && modifiers.shift
                        && key == egui::Key::C
                    {
                        ui.ctx().copy_text(match selection {
                            Some(span) => select::text(screen, span),
                            None => screen.contents(),
                        });
                        continue;
                    }
                    if (modifiers.ctrl || modifiers.command)
                        && modifiers.shift
                        && key == egui::Key::V
                    {
                        request_paste(ui.ctx());
                        continue;
                    }
                    // Shift+PageUp/PageDown look back through the history.
                    if modifiers.shift && !modifiers.ctrl && !modifiers.alt {
                        match key {
                            egui::Key::PageUp => pages += 1,
                            egui::Key::PageDown => pages -= 1,
                            _ => {}
                        }
                        if matches!(key, egui::Key::PageUp | egui::Key::PageDown) {
                            continue;
                        }
                    }
                    if let Some(key) = translate(key, modifiers.ctrl && !modifiers.alt) {
                        let data = terminal.key(
                            key,
                            modifiers.ctrl && !modifiers.alt,
                            modifiers.alt,
                            modifiers.shift,
                        );
                        if !data.is_empty() {
                            input.push(data);
                        }
                    }
                }
                _ => {}
            }
        }
        // Typing returns to the live screen.
        if !input.is_empty() && terminal.screen().scrollback() > 0 {
            terminal.scrollback(0);
        }
        if pages != 0 {
            let step = usize::from(rows.saturating_sub(1).max(1));
            let current = terminal.screen().scrollback();
            terminal.scrollback(if pages > 0 {
                current.saturating_add(step * pages as usize)
            } else {
                current.saturating_sub(step * pages.unsigned_abs() as usize)
            });
        }
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.0 {
            let current = terminal.screen().scrollback();
            terminal.scrollback(if scroll > 0.0 {
                current.saturating_add(3)
            } else {
                current.saturating_sub(3)
            });
        }
    }
    Output {
        input,
        size: (rows, columns),
        error,
        widget: response.id,
    }
}

fn translate(key: egui::Key, control: bool) -> Option<Key> {
    Some(match key {
        egui::Key::ArrowUp => Key::Up,
        egui::Key::ArrowDown => Key::Down,
        egui::Key::ArrowLeft => Key::Left,
        egui::Key::ArrowRight => Key::Right,
        egui::Key::Home => Key::Home,
        egui::Key::End => Key::End,
        egui::Key::Enter => Key::Enter,
        egui::Key::Backspace => Key::Backspace,
        egui::Key::Escape => Key::Escape,
        egui::Key::Tab => Key::Tab,
        egui::Key::Delete => Key::Delete,
        egui::Key::Insert => Key::Insert,
        egui::Key::Space if control => Key::Character(' '),
        // Ctrl with punctuation: ^[ ^\ ^] and, as in xterm and PuTTY, ^_ for
        // Ctrl+- and Ctrl+/, ^\ for Ctrl+` and DEL for Ctrl+?.
        egui::Key::OpenBracket if control => Key::Character('['),
        egui::Key::Backslash | egui::Key::Backtick if control => Key::Character('\\'),
        egui::Key::CloseBracket if control => Key::Character(']'),
        egui::Key::Minus | egui::Key::Slash if control => Key::Character('_'),
        egui::Key::Questionmark if control => Key::Character('?'),
        egui::Key::PageUp => Key::PageUp,
        egui::Key::PageDown => Key::PageDown,
        egui::Key::F1 => Key::Function(1),
        egui::Key::F2 => Key::Function(2),
        egui::Key::F3 => Key::Function(3),
        egui::Key::F4 => Key::Function(4),
        egui::Key::F5 => Key::Function(5),
        egui::Key::F6 => Key::Function(6),
        egui::Key::F7 => Key::Function(7),
        egui::Key::F8 => Key::Function(8),
        egui::Key::F9 => Key::Function(9),
        egui::Key::F10 => Key::Function(10),
        egui::Key::F11 => Key::Function(11),
        egui::Key::F12 => Key::Function(12),
        key if control => {
            let name = key.name();
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Key::Character(c)
        }
        _ => return None,
    })
}
fn color(color: vt100::Color, default: Color32) -> Color32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(index) => {
            const COLORS: [[u8; 3]; 16] = [
                [0, 0, 0],
                [205, 49, 49],
                [13, 188, 121],
                [229, 229, 16],
                [36, 114, 200],
                [188, 63, 188],
                [17, 168, 205],
                [229, 229, 229],
                [102, 102, 102],
                [241, 76, 76],
                [35, 209, 139],
                [245, 245, 67],
                [59, 142, 234],
                [214, 112, 214],
                [41, 184, 219],
                [255, 255, 255],
            ];
            let [r, g, b] = if index < 16 {
                COLORS[index as usize]
            } else if index < 232 {
                let n = index - 16;
                let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
                [level(n / 36), level((n / 6) % 6), level(n % 6)]
            } else {
                let n = 8 + (index - 232) * 10;
                [n, n, n]
            };
            Color32::from_rgb(r, g, b)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(
        ctx: &egui::Context,
        terminal: &mut Terminal,
        events: Vec<egui::Event>,
        enabled: bool,
    ) -> Vec<Vec<u8>> {
        let mut output = vec![];
        let mut frame_output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 500.0))),
                events,
                ..Default::default()
            },
            |ui| {
                let result = view(ui, terminal, "test-terminal", enabled);
                output = result.input;
            },
        );
        frame_output.textures_delta.clear();
        output
    }
    #[test]
    fn terminal_view_focus_key_once_ime_once_and_disabled_secret_isolation() {
        let ctx = egui::Context::default();
        let mut terminal = Terminal::default();
        assert!(
            frame(
                &ctx,
                &mut terminal,
                vec![egui::Event::Text("unfocused".into())],
                true
            )
            .is_empty()
        );
        let point = egui::pos2(50.0, 50.0);
        frame(
            &ctx,
            &mut terminal,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            true,
        );
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let actual = frame(
            &ctx,
            &mut terminal,
            vec![
                egui::Event::Text("a".into()),
                key(egui::Key::ArrowUp, egui::Modifiers::NONE),
                key(egui::Key::C, egui::Modifiers::CTRL),
            ],
            true,
        );
        assert_eq!(actual, [b"a".to_vec(), b"\x1b[A".to_vec(), vec![3]]);
        assert!(
            frame(
                &ctx,
                &mut terminal,
                vec![egui::Event::Text("password-must-not-send".into())],
                false
            )
            .is_empty()
        );
        let actual = frame(
            &ctx,
            &mut terminal,
            vec![
                egui::Event::Ime(egui::ImeEvent::Commit("繁體".into())),
                egui::Event::Text("繁體".into()),
            ],
            true,
        );
        assert_eq!(actual, ["繁體".as_bytes()]);
    }
    /// Draws the terminal and returns (text shapes, all shapes, cell width, width of 160 cells of text).
    fn painted(
        ctx: &egui::Context,
        terminal: &mut Terminal,
    ) -> (Vec<(String, Pos2)>, usize, f32, f32) {
        let mut metrics = (0.0, 0.0);
        let mut result = (vec![], 0);
        // The first frame only sizes the layout.
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 500.0))),
                    ..Default::default()
                },
                |ui| {
                    let font = FontId::monospace(16.0);
                    metrics = (
                        cell_width(ui, &font),
                        ui.painter()
                            .layout_no_wrap("M".repeat(160), font, Color32::WHITE)
                            .size()
                            .x,
                    );
                    view(ui, terminal, "test-terminal", true);
                },
            );
            let texts = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                    _ => None,
                })
                .collect();
            result = (texts, output.shapes.len());
            output.textures_delta.clear();
        }
        (result.0, result.1, metrics.0, metrics.1)
    }
    #[test]
    fn terminal_view_batches_ascii_runs() {
        let ctx = egui::Context::default();
        let mut terminal = Terminal::default();
        terminal.process(&[b'x'; 24 * 80]).unwrap();
        let (texts, shapes, _, _) = painted(&ctx, &mut terminal);
        assert!(shapes <= 60, "{shapes} shapes for one uniform screen");
        assert!(texts.iter().all(|(text, _)| text == &"x".repeat(80)));
        assert!(texts.len() >= 20, "every visible row is drawn");
    }
    #[test]
    fn terminal_view_keeps_grid_for_wide_cells() {
        let ctx = egui::Context::default();
        let mut terminal = Terminal::default();
        terminal.process("ab中文cd".as_bytes()).unwrap();
        let (texts, _, cell, _) = painted(&ctx, &mut terminal);
        let drawn: Vec<_> = texts
            .iter()
            .map(|(text, pos)| (text.trim_end(), *pos))
            .collect();
        let names: Vec<_> = drawn.iter().map(|(text, _)| *text).collect();
        assert_eq!(names, ["ab", "中", "文", "cd"]);
        let left = drawn[0].1.x;
        for ((_, pos), column) in drawn.iter().zip([0.0, 2.0, 4.0, 6.0]) {
            assert!(
                (pos.x - left - column * cell).abs() < 0.5,
                "column {column}"
            );
            assert_eq!(pos.y, drawn[0].1.y);
        }
    }
    #[test]
    fn terminal_view_run_width_matches_grid() {
        let ctx = egui::Context::default();
        let mut terminal = Terminal::default();
        let (_, _, cell, run) = painted(&ctx, &mut terminal);
        // A batched run twice as long as the calibration text still ends on the grid.
        assert!((run - 160.0 * cell).abs() < 0.5, "run {run} cell {cell}");
    }
}
