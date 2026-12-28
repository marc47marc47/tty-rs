//! Recognises the hex header a remote `rz`/`sz` starts with, so the terminal
//! can hand the stream to the transfer engine without drawing it.
use crate::{zmodem, zmodem_transfer::Direction};

const HEADER: usize = 18;
const LEAD: &[u8; 4] = b"**\x18B";

pub struct Hit {
    pub direction: Direction,
    /// From the first `*` of the 18-byte hex header to the end of this input.
    pub rest: Vec<u8>,
}
pub struct Scan {
    /// Bytes that can go to the terminal right away.
    pub passthrough: Vec<u8>,
    pub hit: Option<Hit>,
}

/// Keeps a possible header cut off by the end of the input: at most 17 bytes,
/// plus the 3-byte `rz\r` announcement when it directly precedes them.
#[derive(Default)]
pub struct Detector {
    pending: Vec<u8>,
}

fn direction(candidate: &[u8]) -> Option<Direction> {
    if !candidate.starts_with(LEAD) {
        return None;
    }
    let mut raw = [0u8; 7];
    for (target, pair) in raw.iter_mut().zip(candidate[4..HEADER].chunks(2)) {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        *target = (high << 4 | low) as u8;
    }
    if zmodem::crc16(&raw[..5]) != u16::from_be_bytes([raw[5], raw[6]]) {
        return None;
    }
    match raw[0] {
        zmodem::ZRQINIT => Some(Direction::Download),
        zmodem::ZRINIT => Some(Direction::Upload),
        _ => None,
    }
}

fn partial(tail: &[u8]) -> bool {
    tail.len() < HEADER
        && tail.iter().enumerate().all(|(index, &byte)| match index {
            0..=3 => byte == LEAD[index],
            _ => byte.is_ascii_hexdigit(),
        })
}

impl Detector {
    pub fn feed(&mut self, data: &[u8]) -> Scan {
        let mut buffer = std::mem::take(&mut self.pending);
        buffer.extend_from_slice(data);
        let mut index = 0;
        while index + HEADER <= buffer.len() {
            if buffer[index] == zmodem::ZPAD
                && let Some(direction) = direction(&buffer[index..index + HEADER])
            {
                let rest = buffer.split_off(index);
                if buffer.ends_with(b"rz\r") {
                    buffer.truncate(buffer.len() - 3);
                }
                return Scan {
                    passthrough: buffer,
                    hit: Some(Hit { direction, rest }),
                };
            }
            index += 1;
        }
        let first = buffer.len().saturating_sub(HEADER - 1);
        if let Some(mut start) = (first..buffer.len()).find(|&start| partial(&buffer[start..])) {
            // Keep the "rz\r" that `sz` prints right before its header with it,
            // so it can still be removed when the header completes.
            if buffer[..start].ends_with(b"rz\r") {
                start -= 3;
            }
            self.pending = buffer.split_off(start);
        }
        Scan {
            passthrough: buffer,
            hit: None,
        }
    }

    /// Whether part of a possible header is being held back.
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Hands back the held bytes (on timeout or when detection is disabled).
    pub fn flush(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zmodem::{Encoding, Header, encode_header};

    fn hex(kind: u8, data: [u8; 4]) -> Vec<u8> {
        let mut out = vec![];
        encode_header(Header::new(kind, data), Encoding::Hex, false, &mut out);
        out
    }
    fn upload() -> Vec<u8> {
        let mut input = b"rz waiting to receive.\r\n".to_vec();
        input.extend(hex(zmodem::ZRINIT, [0, 0, 0, 0x23]));
        input
    }
    fn download() -> Vec<u8> {
        let mut input = b"rz\r".to_vec();
        input.extend(hex(zmodem::ZRQINIT, [0; 4]));
        input
    }

    #[test]
    fn detect_real_lrzsz_headers() {
        let scan = Detector::default().feed(&upload());
        let hit = scan.hit.unwrap();
        assert_eq!(scan.passthrough, b"rz waiting to receive.\r\n");
        assert_eq!(hit.direction, Direction::Upload);
        assert_eq!(hit.rest, b"**\x18B0100000023be50\r\x8a\x11");
        let scan = Detector::default().feed(&download());
        let hit = scan.hit.unwrap();
        assert!(scan.passthrough.is_empty());
        assert_eq!(hit.direction, Direction::Download);
        assert_eq!(hit.rest, b"**\x18B00000000000000\r\x8a\x11");
    }

    #[test]
    fn detect_split_at_every_point() {
        for (input, lead) in [(upload(), 24), (download(), 3)] {
            let whole = Detector::default().feed(&input);
            let expected = whole.hit.unwrap();
            for split in 0..=input.len() {
                let mut detector = Detector::default();
                let first = detector.feed(&input[..split]);
                let mut passthrough = first.passthrough;
                // After a hit the caller stops feeding the detector; the bytes
                // that follow belong to the transfer.
                let hit = match first.hit {
                    Some(mut hit) => {
                        hit.rest.extend_from_slice(&input[split..]);
                        hit
                    }
                    None => {
                        let second = detector.feed(&input[split..]);
                        passthrough.extend(second.passthrough);
                        second.hit.unwrap()
                    }
                };
                assert_eq!(hit.direction, expected.direction, "split {split}");
                assert_eq!(hit.rest, expected.rest, "split {split}");
                assert!(!detector.pending());
                // The "rz\r" prefix can only be removed when it arrives in the
                // same input as the header; earlier pieces were already shown.
                if lead == 3 && (1..=3).contains(&split) {
                    assert_eq!(passthrough, b"rz\r", "split {split}");
                } else {
                    assert_eq!(passthrough, whole.passthrough, "split {split}");
                }
            }
        }
    }

    #[test]
    fn detect_ignores_bad_crc_and_other_kinds() {
        let mut bad = b"**\x18B0100000023be51\r\x8a\x11".to_vec();
        bad.extend_from_slice(b"text");
        let other = hex(zmodem::ZRPOS, [0; 4]);
        for input in [bad, other] {
            for split in 0..=input.len() {
                let mut detector = Detector::default();
                let mut seen = vec![];
                for part in [&input[..split], &input[split..]] {
                    let scan = detector.feed(part);
                    assert!(scan.hit.is_none());
                    seen.extend(scan.passthrough);
                }
                seen.extend(detector.flush());
                assert_eq!(seen, input, "split {split}");
            }
        }
    }

    #[test]
    fn detect_holds_and_flushes_partial() {
        let mut detector = Detector::default();
        let scan = detector.feed(b"say rz\r**\x18B00");
        assert_eq!(scan.passthrough, b"say ");
        assert_eq!(detector.flush(), b"rz\r**\x18B00");
        let scan = detector.feed(b"abc*");
        assert_eq!(scan.passthrough, b"abc");
        assert!(scan.hit.is_none());
        assert!(detector.pending());
        assert_eq!(detector.flush(), b"*");
        assert!(!detector.pending());
        let scan = detector.feed(b"x**\x18B0100000023be5");
        assert_eq!(scan.passthrough, b"x");
        assert_eq!(detector.pending.len(), 17);
        let scan = detector.feed(b"0");
        assert_eq!(scan.hit.unwrap().direction, Direction::Upload);
        let scan = detector.feed(b"***");
        assert_eq!(scan.passthrough, b"*");
        assert_eq!(detector.flush(), b"**");
    }

    #[test]
    fn detect_plain_text_passes_unchanged() {
        let mut seed = 0x1234_5678_9ABC_DEFFu64;
        let input: Vec<u8> = (0..10 * 1024)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                match (seed >> 24) as u8 {
                    b'*' => b'+',
                    byte => byte,
                }
            })
            .collect();
        let mut detector = Detector::default();
        let mut seen = vec![];
        for chunk in input.chunks(333) {
            let scan = detector.feed(chunk);
            assert!(scan.hit.is_none());
            assert!(!detector.pending());
            seen.extend(scan.passthrough);
        }
        assert_eq!(seen, input);
    }
}
