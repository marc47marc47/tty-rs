use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke};
use serial_assistant_rust::terminal::{Key, Terminal};

pub struct Output {
    pub input: Vec<Vec<u8>>,
    pub size: (u16, u16),
    pub error: Option<String>,
}
pub fn view(
    ui: &mut egui::Ui,
    terminal: &mut Terminal,
    id: impl std::hash::Hash + std::fmt::Debug,
    enabled: bool,
) -> Output {
    let font = FontId::monospace(16.0);
    let cell_width = ui
        .painter()
        .layout_no_wrap("M".into(), font.clone(), Color32::WHITE)
        .size()
        .x
        .max(8.0);
    let cell_height = 21.0;
    let size = ui.available_size().max(egui::vec2(100.0, 100.0));
    let columns = (size.x / cell_width).floor().clamp(2.0, 300.0) as u16;
    let rows = (size.y / cell_height).floor().clamp(2.0, 200.0) as u16;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let identity = ui.make_persistent_id(id);
    let mut selection = ui
        .ctx()
        .data_mut(|data| data.get_temp::<((u16, u16), (u16, u16))>(identity));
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
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if response.clicked() {
        selection = None;
        ui.ctx()
            .data_mut(|d| d.remove::<((u16, u16), (u16, u16))>(identity));
    }
    if response.drag_started()
        && let Some(point) = response.interact_pointer_pos()
    {
        let p = position(point);
        selection = Some((p, p));
    }
    if response.dragged()
        && let (Some((start, _)), Some(point)) = (selection, response.interact_pointer_pos())
    {
        selection = Some((start, position(point)));
    }
    ui.ctx().data_mut(|data| {
        if let Some(s) = selection {
            data.insert_temp(identity, s);
        }
    });
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(12, 18, 27));
    let screen = terminal.screen();
    let (screen_rows, screen_columns) = screen.size();
    for row in 0..screen_rows.get().min(rows) {
        for col in 0..screen_columns.get().min(columns) {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut fg = color(cell.fgcolor(), Color32::from_rgb(220, 230, 240));
            let mut bg = color(cell.bgcolor(), Color32::from_rgb(12, 18, 27));
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if let Some((a, b)) = selection {
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                if (a..=b).contains(&(row, col)) {
                    bg = Color32::from_rgb(35, 75, 110);
                }
            }
            let point = rect.min + egui::vec2(col as f32 * cell_width, row as f32 * cell_height);
            let width = if cell.is_wide() {
                cell_width * 2.0
            } else {
                cell_width
            };
            painter.rect_filled(
                Rect::from_min_size(point, egui::vec2(width, cell_height)),
                0.0,
                bg,
            );
            let job = egui::text::LayoutJob::single_section(
                cell.contents().into(),
                egui::TextFormat {
                    font_id: font.clone(),
                    color: fg,
                    italics: cell.italic(),
                    ..Default::default()
                },
            );
            let galley = painter.layout_job(job);
            painter.galley(point, galley.clone(), fg);
            if cell.bold() {
                painter.galley(point + egui::vec2(0.4, 0.0), galley, fg);
            }
            if cell.underline() {
                painter.line_segment(
                    [
                        point + egui::vec2(0.0, cell_height - 2.0),
                        point + egui::vec2(width, cell_height - 2.0),
                    ],
                    Stroke::new(1.0, fg),
                );
            }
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
    if response.has_focus() && enabled {
        let events = ui.input(|i| i.events.clone());
        let ime = events
            .iter()
            .any(|e| matches!(e, egui::Event::Ime(egui::ImeEvent::Commit(_))));
        for event in events {
            match event {
                egui::Event::Copy if selection.is_some() => {
                    let text = if let Some((a, b)) = selection {
                        let (a, b) = if a <= b { (a, b) } else { (b, a) };
                        screen.contents_between(a.0, a.1, b.0, b.1.saturating_add(1))
                    } else {
                        screen.contents()
                    };
                    ui.ctx().copy_text(text);
                }
                egui::Event::Paste(text) if enabled => match terminal.paste(&text) {
                    Ok(data) => input.push(data),
                    Err(message) => error = Some(message.into()),
                },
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
                    if modifiers.command && key == egui::Key::C && selection.is_some() {
                        continue;
                    }
                    if modifiers.command && modifiers.shift && key == egui::Key::C {
                        ui.ctx().copy_text(screen.contents());
                        continue;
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
}
