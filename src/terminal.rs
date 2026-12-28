//! VT screen state and input encoding, independent of egui and transport.
use std::num::NonZeroU16;

#[derive(Default)]
pub struct Effects {
    replies: Vec<Vec<u8>>,
}
impl vt100::Callbacks for Effects {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if i1.is_some() || i2.is_some() {
            return;
        }
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (c, first) {
            ('n', 5) => self.replies.push(b"\x1b[0n".to_vec()),
            ('n', 6) => {
                let (r, c) = screen.cursor_position();
                self.replies
                    .push(format!("\x1b[{};{}R", r + 1, c + 1).into_bytes());
            }
            ('c', 0) => self.replies.push(b"\x1b[?1;2c".to_vec()),
            _ => {}
        }
    }
}

pub struct Terminal {
    parser: vt100::Parser<Effects>,
}
impl Default for Terminal {
    fn default() -> Self {
        Self::new(24, 80).expect("valid default size")
    }
}
impl Terminal {
    pub fn new(rows: u16, columns: u16) -> Option<Self> {
        if rows > 200 || columns > 300 {
            return None;
        }
        Some(Self {
            parser: vt100::Parser::new_with_callbacks(
                NonZeroU16::new(rows)?,
                NonZeroU16::new(columns)?,
                2000,
                Effects::default(),
            ),
        })
    }
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }
    pub fn process(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
        if bytes.len() > 8192 {
            return Err("terminal input exceeds 8192 bytes");
        }
        self.parser.process(bytes);
        Ok(std::mem::take(&mut self.parser.callbacks_mut().replies))
    }
    pub fn resize(&mut self, rows: u16, columns: u16) -> Result<(), &'static str> {
        if rows == 0 || columns == 0 || rows > 200 || columns > 300 {
            return Err("terminal size outside supported range");
        }
        self.parser.set_size(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(columns).unwrap(),
        );
        Ok(())
    }
    pub fn scrollback(&mut self, lines: usize) {
        self.parser.screen_mut().set_scrollback(lines.min(2000));
    }
    pub fn key(&self, key: Key, control: bool, alt: bool, shift: bool) -> Vec<u8> {
        let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
        let arrow = match key {
            Key::Up => Some('A'),
            Key::Down => Some('B'),
            Key::Right => Some('C'),
            Key::Left => Some('D'),
            Key::Home => Some('H'),
            Key::End => Some('F'),
            _ => None,
        };
        if modifier > 1
            && let Some(letter) = arrow
        {
            return format!("\x1b[1;{modifier}{letter}").into_bytes();
        }
        if let Key::Function(number) = key {
            if (1..=4).contains(&number) {
                let letter = (b'P' + number - 1) as char;
                return if modifier == 1 {
                    format!("\x1bO{letter}")
                } else {
                    format!("\x1b[1;{modifier}{letter}")
                }
                .into_bytes();
            }
            let Some(code) = [15, 17, 18, 19, 20, 21, 23, 24].get(number.wrapping_sub(5) as usize)
            else {
                return vec![];
            };
            return if modifier == 1 {
                format!("\x1b[{code}~")
            } else {
                format!("\x1b[{code};{modifier}~")
            }
            .into_bytes();
        }
        let edit_code = match key {
            Key::Insert => Some(2),
            Key::Delete => Some(3),
            Key::PageUp => Some(5),
            Key::PageDown => Some(6),
            _ => None,
        };
        if modifier > 1
            && let Some(code) = edit_code
        {
            return format!("\x1b[{code};{modifier}~").into_bytes();
        }
        let prefix = if self.screen().application_cursor() {
            b'O'
        } else {
            b'['
        };
        let mut result = match key {
            Key::Up => vec![27, prefix, b'A'],
            Key::Down => vec![27, prefix, b'B'],
            Key::Right => vec![27, prefix, b'C'],
            Key::Left => vec![27, prefix, b'D'],
            Key::Home => vec![27, prefix, b'H'],
            Key::End => vec![27, prefix, b'F'],
            Key::Enter => vec![13],
            Key::Backspace => vec![127],
            Key::Escape => vec![27],
            Key::Tab if shift => b"\x1b[Z".to_vec(),
            Key::Tab => vec![9],
            Key::Delete => b"\x1b[3~".to_vec(),
            Key::Insert => b"\x1b[2~".to_vec(),
            Key::PageUp => b"\x1b[5~".to_vec(),
            Key::PageDown => b"\x1b[6~".to_vec(),
            Key::Character(c) if control && c.is_ascii() => {
                let c = c.to_ascii_uppercase() as u8;
                if matches!(c, b' ' | b'2') {
                    vec![0]
                } else if matches!(c, b'?' | b'8') {
                    vec![127]
                } else if (b'3'..=b'7').contains(&c) {
                    vec![c - b'3' + 27]
                } else if (b'@'..=b'_').contains(&c) {
                    vec![c & 31]
                } else {
                    vec![]
                }
            }
            Key::Character(c) => c.to_string().into_bytes(),
            Key::Function(_) => unreachable!(),
        };
        if alt && !result.is_empty() {
            result.insert(0, 27);
        }
        result
    }
    pub fn paste(&self, text: &str) -> Result<Vec<u8>, &'static str> {
        if text.len() > 64 * 1024 {
            return Err("paste exceeds 64 KiB; split into smaller pastes");
        }
        // Escape characters in a paste must not be able to close the bracket.
        let text = text
            .replace('\x1b', "")
            .replace("\r\n", "\r")
            .replace('\n', "\r");
        Ok(if self.screen().bracketed_paste() {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.into_bytes()
        })
    }
}

#[derive(Clone, Copy)]
pub enum Key {
    Function(u8),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Backspace,
    Escape,
    Tab,
    Delete,
    Insert,
    PageUp,
    PageDown,
    Character(char),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_model_fragmentation_unicode_attributes_and_queries() {
        let data = "繁體 e\u{301}\x1b[31mX\x1b[0m\x1b[6nY".as_bytes();
        let mut whole = Terminal::default();
        let replies = whole.process(data).unwrap();
        for split in 0..=data.len() {
            let mut part = Terminal::default();
            let mut r = part.process(&data[..split]).unwrap();
            r.extend(part.process(&data[split..]).unwrap());
            assert_eq!(
                part.screen().contents_formatted(),
                whole.screen().contents_formatted()
            );
            assert_eq!(r, replies);
        }
        assert_eq!(replies, [b"\x1b[1;8R".to_vec()]);
        assert!(whole.screen().cell(0, 0).unwrap().is_wide());
        assert!(whole.screen().cell(0, 1).unwrap().is_wide_continuation());
    }
    #[test]
    fn terminal_input_modes_and_alternate_screen() {
        let mut t = Terminal::default();
        t.process(b"original").unwrap();
        assert_eq!(t.key(Key::Up, false, false, false), b"\x1b[A");
        t.process(b"\x1b[?1049h\x1b[?1h\x1b[?2004h").unwrap();
        assert_eq!(t.key(Key::Up, false, false, false), b"\x1bOA");
        assert_eq!(t.key(Key::Character('c'), true, false, false), [3]);
        assert_eq!(t.key(Key::Left, true, false, false), b"\x1b[1;5D");
        assert_eq!(t.key(Key::Function(1), false, false, false), b"\x1bOP");
        assert_eq!(t.key(Key::Function(12), false, false, false), b"\x1b[24~");
        assert_eq!(t.paste("a\nb").unwrap(), b"\x1b[200~a\rb\x1b[201~");
        t.process(b"temporary\x1b[?1049l").unwrap();
        assert_eq!(t.screen().contents(), "original");
        assert!(t.resize(0, 80).is_err());
        t.resize(30, 100).unwrap();
        assert_eq!(t.screen().size().0.get(), 30);
    }
}
