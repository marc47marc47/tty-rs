use crate::settings::Settings;

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !digits.is_ascii() || !digits.len().is_multiple_of(2) {
        return Err("HEX 每個位元組需要兩位數，例如 0D 0A。".into());
    }
    digits
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16)
                .map_err(|_| "HEX 只接受 0–9、A–F 和空白。".into())
        })
        .collect()
}

pub fn checksum(
    data: &[u8],
    kind: usize,
    first: usize,
    trailer: usize,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    if kind == 0 {
        return Ok((data.to_vec(), vec![]));
    }
    let end = data
        .len()
        .checked_sub(trailer)
        .ok_or("校驗範圍沒有資料。")?;
    if first == 0 || first > end {
        return Err("請檢查校驗起始位元組與訊框尾端長度。".into());
    }
    let range = &data[first - 1..end];
    let added = match kind {
        1 => {
            let mut crc = 0xffffu16;
            for b in range {
                crc ^= *b as u16;
                for _ in 0..8 {
                    crc = if crc & 1 == 0 {
                        crc >> 1
                    } else {
                        (crc >> 1) ^ 0xa001
                    };
                }
            }
            crc.to_le_bytes().to_vec()
        }
        2 => vec![
            range
                .iter()
                .fold(0u8, |sum, b| sum.wrapping_add(*b))
                .wrapping_neg(),
        ],
        3 => vec![range.iter().fold(0, |sum, b| sum ^ b)],
        _ => return Err("不支援的校驗種類。".into()),
    };
    let mut frame = data[..end].to_vec();
    frame.extend(&added);
    frame.extend(&data[end..]);
    Ok((frame, added))
}

pub fn frame(text: &str, is_hex: bool, settings: &Settings) -> Result<(Vec<u8>, Vec<u8>), String> {
    let data = if is_hex {
        parse_hex(text)?
    } else {
        text.as_bytes().to_vec()
    };
    let (mut data, added) = checksum(
        &data,
        settings.checksum,
        settings.checksum_first,
        settings.checksum_trailer,
    )?;
    if settings.crlf && !is_hex {
        data.extend(b"\r\n");
    }
    Ok((data, added))
}

#[derive(Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn reset(&mut self) {
        self.pending.clear();
    }
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend(bytes);
        let mut result = String::new();
        let mut consumed = 0;
        while consumed < self.pending.len() {
            match std::str::from_utf8(&self.pending[consumed..]) {
                Ok(text) => {
                    result.push_str(text);
                    consumed = self.pending.len();
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    result.push_str(
                        std::str::from_utf8(&self.pending[consumed..consumed + valid]).unwrap(),
                    );
                    consumed += valid;
                    match error.error_len() {
                        Some(length) => {
                            result.push('\u{fffd}');
                            consumed += length;
                        }
                        None => break,
                    }
                }
            }
        }
        self.pending.drain(..consumed);
        result
    }
}

pub fn append_bounded(target: &mut String, text: &str, limit: usize) {
    target.push_str(text);
    if target.len() > limit {
        let mut at = target.len() - limit * 3 / 4;
        while !target.is_char_boundary(at) {
            at += 1;
        }
        target.drain(..at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_vectors_and_validation() {
        assert_eq!(parse_hex("13 00\nFF 88").unwrap(), [19, 0, 255, 136]);
        for value in ["F?", "A", "中文", "0xFF"] {
            assert!(parse_hex(value).is_err());
        }
        assert_eq!(checksum(b"123456789", 1, 1, 0).unwrap().1, [0x37, 0x4b]);
        assert_eq!(
            checksum(&[0xaa, 1, 2, 0xff], 2, 2, 1).unwrap().0,
            [0xaa, 1, 2, 0xfd, 0xff]
        );
        assert_eq!(checksum(&[0x38, 0x1f], 3, 1, 0).unwrap().1, [0x27]);
        assert!(checksum(&[], 1, 1, 0).is_err());
        assert!(checksum(&[1], 1, 1, 2).is_err());
        let s = Settings {
            crlf: true,
            ..Settings::default()
        };
        assert_eq!(frame("繁體", false, &s).unwrap().0, "繁體\r\n".as_bytes());
        assert_eq!(frame("0D", true, &s).unwrap().0, [13]);
    }
    #[test]
    fn streaming_utf8_and_invalid_bytes() {
        let mut decoder = Utf8Stream::default();
        let bytes = "繁體\r\n".as_bytes();
        assert_eq!(decoder.push(&bytes[..2]), "");
        assert_eq!(decoder.push(&bytes[2..]), "繁體\r\n");
        assert_eq!(decoder.push(&[255, b'A']), "�A");
        decoder.push(&[0xe7]);
        decoder.reset();
        assert_eq!(decoder.push(b"B"), "B");
    }
}
