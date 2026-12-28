//! ZMODEM framing: constants, CRCs, header/subpacket encoding and an
//! incremental parser. No I/O, no UI, no transport.

pub const ZPAD: u8 = b'*';
pub const ZDLE: u8 = 0x18;
pub const XON: u8 = 0x11;
pub const ZBIN: u8 = b'A';
pub const ZHEX: u8 = b'B';
pub const ZBIN32: u8 = b'C';
pub const ZRQINIT: u8 = 0;
pub const ZRINIT: u8 = 1;
pub const ZSINIT: u8 = 2;
pub const ZACK: u8 = 3;
pub const ZFILE: u8 = 4;
pub const ZSKIP: u8 = 5;
pub const ZNAK: u8 = 6;
pub const ZABORT: u8 = 7;
pub const ZFIN: u8 = 8;
pub const ZRPOS: u8 = 9;
pub const ZDATA: u8 = 10;
pub const ZEOF: u8 = 11;
pub const ZFERR: u8 = 12;
pub const ZCRC: u8 = 13;
pub const ZCHALLENGE: u8 = 14;
pub const ZCOMPL: u8 = 15;
pub const ZCAN: u8 = 16;
pub const ZFREECNT: u8 = 17;
pub const ZCOMMAND: u8 = 18;
pub const ZSTDERR: u8 = 19;
pub const ZCRCE: u8 = b'h';
pub const ZCRCG: u8 = b'i';
pub const ZCRCQ: u8 = b'j';
pub const ZCRCW: u8 = b'k';
pub const CANFDX: u8 = 0x01;
pub const CANOVIO: u8 = 0x02;
pub const CANFC32: u8 = 0x20;
pub const ESCCTL: u8 = 0x40;
/// Eight CAN (0x18) followed by eight BS (0x08).
pub const ABORT: [u8; 16] = [
    0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 8, 8, 8, 8, 8, 8, 8, 8,
];
pub const MAX_PAYLOAD: usize = 8192;

const ZRUB0: u8 = b'l';
const ZRUB1: u8 = b'm';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Hex,
    Bin16,
    Bin32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    pub data: [u8; 4],
}
impl Header {
    pub fn new(kind: u8, data: [u8; 4]) -> Self {
        Self { kind, data }
    }
    /// The offset is stored little-endian (`data[0]` is the lowest byte).
    pub fn with_offset(kind: u8, offset: u32) -> Self {
        Self {
            kind,
            data: offset.to_le_bytes(),
        }
    }
    pub fn offset(&self) -> u32 {
        u32::from_le_bytes(self.data)
    }
    fn body(&self) -> [u8; 5] {
        [
            self.kind,
            self.data[0],
            self.data[1],
            self.data[2],
            self.data[3],
        ]
    }
}

const CRC16_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = (index as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};
fn crc16_add(crc: u16, data: &[u8]) -> u16 {
    data.iter().fold(crc, |crc, &byte| {
        (crc << 8) ^ CRC16_TABLE[((crc >> 8) as u8 ^ byte) as usize]
    })
}
/// Running CRC-32 without the initial and final inversion.
pub(crate) fn crc32_add(crc: u32, data: &[u8]) -> u32 {
    data.iter().fold(crc, |crc, &byte| {
        (crc >> 8) ^ CRC32_TABLE[(crc as u8 ^ byte) as usize]
    })
}
/// CRC-16/XMODEM: polynomial 0x1021, initial value 0, not reflected.
pub fn crc16(data: &[u8]) -> u16 {
    crc16_add(0, data)
}
/// CRC-32/IEEE, identical to zlib.
pub fn crc32(data: &[u8]) -> u32 {
    !crc32_add(!0, data)
}

fn escape(byte: u8, escape_all: bool, out: &mut Vec<u8>) {
    match byte {
        0x18 | 0x10 | 0x11 | 0x13 | 0x0D | 0x90 | 0x91 | 0x93 | 0x8D => {
            out.extend_from_slice(&[ZDLE, byte ^ 0x40])
        }
        0x7F if escape_all => out.extend_from_slice(&[ZDLE, ZRUB0]),
        0xFF if escape_all => out.extend_from_slice(&[ZDLE, ZRUB1]),
        _ if escape_all && byte & 0x60 == 0 => out.extend_from_slice(&[ZDLE, byte ^ 0x40]),
        _ => out.push(byte),
    }
}

pub fn encode_header(header: Header, encoding: Encoding, escape_all: bool, out: &mut Vec<u8>) {
    let body = header.body();
    match encoding {
        Encoding::Hex => {
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            out.extend_from_slice(&[ZPAD, ZPAD, ZDLE, ZHEX]);
            for byte in body.into_iter().chain(crc16(&body).to_be_bytes()) {
                out.push(DIGITS[(byte >> 4) as usize]);
                out.push(DIGITS[(byte & 15) as usize]);
            }
            out.extend_from_slice(&[0x0D, 0x8A]);
            if header.kind != ZACK && header.kind != ZFIN {
                out.push(XON);
            }
        }
        Encoding::Bin16 => {
            out.extend_from_slice(&[ZPAD, ZDLE, ZBIN]);
            for byte in body.into_iter().chain(crc16(&body).to_be_bytes()) {
                escape(byte, escape_all, out);
            }
        }
        Encoding::Bin32 => {
            out.extend_from_slice(&[ZPAD, ZDLE, ZBIN32]);
            for byte in body.into_iter().chain(crc32(&body).to_le_bytes()) {
                escape(byte, escape_all, out);
            }
        }
    }
}

/// `wide` selects CRC32, otherwise CRC16.
pub fn encode_data(payload: &[u8], end: u8, wide: bool, escape_all: bool, out: &mut Vec<u8>) {
    out.reserve(payload.len() + payload.len() / 16 + 8);
    for &byte in payload {
        escape(byte, escape_all, out);
    }
    out.extend_from_slice(&[ZDLE, end]);
    if wide {
        let crc = !crc32_add(crc32_add(!0, payload), &[end]);
        for byte in crc.to_le_bytes() {
            escape(byte, escape_all, out);
        }
    } else {
        let crc = crc16_add(crc16_add(0, payload), &[end]);
        for byte in crc.to_be_bytes() {
            escape(byte, escape_all, out);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Token {
    Header(Header, Encoding),
    Data { payload: Vec<u8>, end: u8 },
    BadCrc,
    Cancel,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Hunt,
    Pad,
    Kind,
    Hex,
    Binary,
    Data,
    DataCrc,
}

enum Unescaped {
    Byte(u8),
    End(u8),
    Nothing,
    Invalid,
}

#[derive(Default)]
pub struct Parser {
    state: State,
    wide: bool,
    escaped: bool,
    cancels: u8,
    end: u8,
    scratch: Vec<u8>,
    payload: Vec<u8>,
}
impl Parser {
    /// Consumes `input` until one token is produced or the input is exhausted.
    /// Returns (bytes consumed, token). Call again with `&input[consumed..]`
    /// until it returns `(input.len(), None)`.
    pub fn step(&mut self, input: &[u8]) -> (usize, Option<Token>) {
        for (index, &byte) in input.iter().enumerate() {
            if byte == ZDLE {
                self.cancels += 1;
                if self.cancels >= 5 {
                    self.reset();
                    return (index + 1, Some(Token::Cancel));
                }
            } else {
                self.cancels = 0;
            }
            if let Some(token) = self.advance(byte) {
                return (index + 1, Some(token));
            }
        }
        (input.len(), None)
    }

    fn reset(&mut self) {
        self.state = State::Hunt;
        self.escaped = false;
        self.cancels = 0;
        self.scratch.clear();
        self.payload.clear();
    }

    fn hunt(&mut self, byte: u8) {
        self.escaped = false;
        self.scratch.clear();
        self.state = if byte == ZPAD {
            State::Pad
        } else {
            State::Hunt
        };
    }

    fn unescape(&mut self, byte: u8) -> Unescaped {
        if self.escaped {
            return match byte {
                ZDLE => Unescaped::Nothing,
                ZCRCE..=ZCRCW => {
                    self.escaped = false;
                    Unescaped::End(byte)
                }
                ZRUB0 => {
                    self.escaped = false;
                    Unescaped::Byte(0x7F)
                }
                ZRUB1 => {
                    self.escaped = false;
                    Unescaped::Byte(0xFF)
                }
                _ if byte & 0x60 == 0x40 => {
                    self.escaped = false;
                    Unescaped::Byte(byte ^ 0x40)
                }
                _ => {
                    self.escaped = false;
                    Unescaped::Invalid
                }
            };
        }
        match byte {
            ZDLE => {
                self.escaped = true;
                Unescaped::Nothing
            }
            0x11 | 0x13 | 0x91 | 0x93 => Unescaped::Nothing,
            _ => Unescaped::Byte(byte),
        }
    }

    fn header(&mut self, header: Header, encoding: Encoding) -> Token {
        self.escaped = false;
        self.scratch.clear();
        self.payload.clear();
        self.wide = encoding == Encoding::Bin32;
        self.state = if matches!(header.kind, ZSINIT | ZFILE | ZDATA | ZCOMMAND | ZSTDERR) {
            State::Data
        } else {
            State::Hunt
        };
        Token::Header(header, encoding)
    }

    fn advance(&mut self, byte: u8) -> Option<Token> {
        match self.state {
            State::Hunt => self.hunt(byte),
            State::Pad => match byte {
                ZPAD => {}
                ZDLE => self.state = State::Kind,
                _ => self.state = State::Hunt,
            },
            State::Kind => {
                self.scratch.clear();
                self.escaped = false;
                match byte {
                    ZHEX => self.state = State::Hex,
                    ZBIN => {
                        self.wide = false;
                        self.state = State::Binary;
                    }
                    ZBIN32 => {
                        self.wide = true;
                        self.state = State::Binary;
                    }
                    _ => self.hunt(byte),
                }
            }
            State::Hex => {
                let Some(digit) = (byte as char).to_digit(16) else {
                    self.hunt(byte);
                    return None;
                };
                self.scratch.push(digit as u8);
                if self.scratch.len() == 14 {
                    let mut raw = [0u8; 7];
                    for (target, pair) in raw.iter_mut().zip(self.scratch.chunks(2)) {
                        *target = pair[0] << 4 | pair[1];
                    }
                    self.state = State::Hunt;
                    self.scratch.clear();
                    if crc16(&raw[..5]) == u16::from_be_bytes([raw[5], raw[6]]) {
                        let header = Header::new(raw[0], [raw[1], raw[2], raw[3], raw[4]]);
                        return Some(self.header(header, Encoding::Hex));
                    }
                }
            }
            State::Binary => match self.unescape(byte) {
                Unescaped::Byte(value) => {
                    self.scratch.push(value);
                    let needed = if self.wide { 9 } else { 7 };
                    if self.scratch.len() == needed {
                        let raw = std::mem::take(&mut self.scratch);
                        self.state = State::Hunt;
                        let valid = if self.wide {
                            crc32(&raw[..5]) == u32::from_le_bytes([raw[5], raw[6], raw[7], raw[8]])
                        } else {
                            crc16(&raw[..5]) == u16::from_be_bytes([raw[5], raw[6]])
                        };
                        if valid {
                            let header = Header::new(raw[0], [raw[1], raw[2], raw[3], raw[4]]);
                            let encoding = if self.wide {
                                Encoding::Bin32
                            } else {
                                Encoding::Bin16
                            };
                            return Some(self.header(header, encoding));
                        }
                    }
                }
                Unescaped::Nothing => {}
                Unescaped::End(_) | Unescaped::Invalid => self.hunt(byte),
            },
            State::Data => match self.unescape(byte) {
                Unescaped::Byte(value) => {
                    if self.payload.len() >= MAX_PAYLOAD {
                        return Some(self.bad());
                    }
                    self.payload.push(value);
                }
                Unescaped::End(end) => {
                    self.end = end;
                    self.scratch.clear();
                    self.state = State::DataCrc;
                }
                Unescaped::Nothing => {}
                Unescaped::Invalid => return Some(self.bad()),
            },
            State::DataCrc => match self.unescape(byte) {
                Unescaped::Byte(value) => {
                    self.scratch.push(value);
                    let needed = if self.wide { 4 } else { 2 };
                    if self.scratch.len() == needed {
                        let valid = if self.wide {
                            let crc = !crc32_add(crc32_add(!0, &self.payload), &[self.end]);
                            crc.to_le_bytes()[..] == self.scratch[..]
                        } else {
                            let crc = crc16_add(crc16_add(0, &self.payload), &[self.end]);
                            crc.to_be_bytes()[..] == self.scratch[..]
                        };
                        if !valid {
                            return Some(self.bad());
                        }
                        self.scratch.clear();
                        self.state = if matches!(self.end, ZCRCG | ZCRCQ) {
                            State::Data
                        } else {
                            State::Hunt
                        };
                        return Some(Token::Data {
                            payload: std::mem::take(&mut self.payload),
                            end: self.end,
                        });
                    }
                }
                Unescaped::Nothing => {}
                Unescaped::End(_) | Unescaped::Invalid => return Some(self.bad()),
            },
        }
        None
    }

    fn bad(&mut self) -> Token {
        self.state = State::Hunt;
        self.escaped = false;
        self.scratch.clear();
        self.payload.clear();
        Token::BadCrc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }
    fn header(kind: u8, data: [u8; 4], encoding: Encoding) -> Vec<u8> {
        let mut out = vec![];
        encode_header(Header::new(kind, data), encoding, false, &mut out);
        out
    }
    fn position(kind: u8, offset: u32, encoding: Encoding) -> Vec<u8> {
        header(kind, offset.to_le_bytes(), encoding)
    }
    fn data(payload: &[u8], end: u8, wide: bool) -> Vec<u8> {
        let mut out = vec![];
        encode_data(payload, end, wide, false, &mut out);
        out
    }
    fn parse(parser: &mut Parser, mut input: &[u8]) -> Vec<Token> {
        let mut tokens = vec![];
        loop {
            let (used, token) = parser.step(input);
            input = &input[used..];
            match token {
                Some(token) => tokens.push(token),
                None => return tokens,
            }
        }
    }
    fn random(seed: &mut u64) -> u8 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 24) as u8
    }

    #[test]
    fn zmodem_crc_check_values() {
        assert_eq!(crc16(b"123456789"), 0x31C3);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn zmodem_golden_vectors() {
        use Encoding::*;
        let vectors: [(Vec<u8>, &str); 17] = [
            (
                header(ZRQINIT, [0; 4], Hex),
                "2a2a184230303030303030303030303030300d8a11",
            ),
            (
                header(ZRINIT, [0, 0, 0, CANFDX | CANOVIO | CANFC32], Hex),
                "2a2a184230313030303030303233626535300d8a11",
            ),
            (
                position(ZRPOS, 0, Hex),
                "2a2a184230393030303030303030613837630d8a11",
            ),
            (
                position(ZRPOS, 0x12345, Hex),
                "2a2a184230393435323330313030393630320d8a11",
            ),
            (
                position(ZACK, 0, Hex),
                "2a2a184230333030303030303030656564320d8a",
            ),
            (
                header(ZFIN, [0; 4], Hex),
                "2a2a184230383030303030303030303232640d8a",
            ),
            (
                header(ZSKIP, [0; 4], Hex),
                "2a2a184230353030303030303030323335370d8a11",
            ),
            (
                header(ZNAK, [0; 4], Hex),
                "2a2a184230363030303030303030636438350d8a11",
            ),
            (
                header(ZFILE, [0, 0, 0, 1], Bin32),
                "2a184304000000014b61a544",
            ),
            (header(ZFILE, [0, 0, 0, 1], Bin16), "2a184104000000019927"),
            (position(ZDATA, 0, Bin32), "2a18430a00000000bcef928c"),
            (position(ZDATA, 0, Bin16), "2a18410a0000000046ae"),
            (position(ZEOF, 5, Bin32), "2a18430b050000003e362c86"),
            (data(b"hello", ZCRCE, true), "68656c6c6f186854308695"),
            (data(b"hello", ZCRCE, false), "68656c6c6f18686681"),
            (
                data(
                    &[0x18, 0x11, 0x13, 0x0d, 0x7f, 0xff, 0x90, 0x41],
                    ZCRCW,
                    true,
                ),
                "185818511853184d7fff18d041186b745f3ec0",
            ),
            (
                data(b"a.txt\x005 0 100644 0 1 5\x00", ZCRCW, true),
                "612e747874003520302031303036343420302031203500186b68de178b",
            ),
        ];
        for (index, (actual, expected)) in vectors.iter().enumerate() {
            assert_eq!(actual, &unhex(expected), "golden vector {index}");
        }
        assert_eq!(ABORT[..8], [0x18; 8]);
        assert_eq!(ABORT[8..], [8; 8]);
    }

    #[test]
    fn zmodem_escape_all_escapes_controls() {
        for byte in (0x00..=0x1Fu8).chain(0x80..=0x9F) {
            let mut out = vec![];
            escape(byte, true, &mut out);
            assert_eq!(out, [ZDLE, byte ^ 0x40], "byte {byte:#x}");
        }
        let mut out = vec![];
        escape(0x7F, true, &mut out);
        escape(0xFF, true, &mut out);
        assert_eq!(out, [0x18, 0x6c, 0x18, 0x6d]);
        let mut plain = vec![];
        for byte in [0x00, 0x01, 0x1F, 0x7F, 0x80, 0xFF, b'a'] {
            escape(byte, false, &mut plain);
        }
        assert_eq!(plain, [0x00, 0x01, 0x1F, 0x7F, 0x80, 0xFF, b'a']);
    }

    #[test]
    fn zmodem_parser_round_trips_all_encodings() {
        for encoding in [Encoding::Hex, Encoding::Bin16, Encoding::Bin32] {
            for kind in 0..20u8 {
                for escape_all in [false, true] {
                    let expected = Header::new(kind, [0x18, 0x11, kind, 0xFF]);
                    let mut bytes = vec![];
                    encode_header(expected, encoding, escape_all, &mut bytes);
                    let tokens = parse(&mut Parser::default(), &bytes);
                    assert_eq!(tokens.first(), Some(&Token::Header(expected, encoding)));
                    assert_eq!(tokens.len(), 1);
                }
            }
        }
        assert_eq!(
            Header::with_offset(ZRPOS, 0x0102_0304).offset(),
            0x0102_0304
        );
        assert_eq!(Header::with_offset(ZRPOS, 0x12345).data, [0x45, 0x23, 1, 0]);
    }

    #[test]
    fn zmodem_parser_data_all_byte_values() {
        let payload: Vec<u8> = (0..=255).collect();
        for wide in [false, true] {
            for end in [ZCRCE, ZCRCG, ZCRCQ, ZCRCW] {
                for escape_all in [false, true] {
                    let encoding = if wide {
                        Encoding::Bin32
                    } else {
                        Encoding::Bin16
                    };
                    let mut bytes = position(ZDATA, 0, encoding);
                    encode_data(&payload, end, wide, escape_all, &mut bytes);
                    let tokens = parse(&mut Parser::default(), &bytes);
                    assert_eq!(
                        tokens,
                        [
                            Token::Header(Header::with_offset(ZDATA, 0), encoding),
                            Token::Data {
                                payload: payload.clone(),
                                end
                            }
                        ]
                    );
                }
            }
        }
    }

    fn sample_stream() -> Vec<u8> {
        let mut stream = b"rz waiting\r\n".to_vec();
        stream.extend(header(ZFILE, [0, 0, 0, 1], Encoding::Bin32));
        stream.extend(data(b"a.txt\x005 0 100644 0 1 5\x00", ZCRCW, true));
        stream.extend(position(ZRPOS, 0x12345, Encoding::Hex));
        stream.extend(position(ZDATA, 0x12345, Encoding::Bin32));
        stream.extend(data(&[0x18, 0x11, 0x13, 0x0d, 0x7f, 0xff], ZCRCG, true));
        stream.extend(data(b"tail", ZCRCE, true));
        stream.extend(header(ZFIN, [0; 4], Encoding::Hex));
        stream
    }

    #[test]
    fn zmodem_parser_split_at_every_point() {
        let stream = sample_stream();
        let whole = parse(&mut Parser::default(), &stream);
        assert_eq!(whole.len(), 7);
        assert_eq!(
            whole[5],
            Token::Data {
                payload: b"tail".to_vec(),
                end: ZCRCE
            }
        );
        for split in 0..=stream.len() {
            let mut parser = Parser::default();
            let mut tokens = parse(&mut parser, &stream[..split]);
            tokens.extend(parse(&mut parser, &stream[split..]));
            assert_eq!(tokens, whole, "split {split}");
        }
        let mut parser = Parser::default();
        let mut tokens = vec![];
        for byte in &stream {
            tokens.extend(parse(&mut parser, std::slice::from_ref(byte)));
        }
        assert_eq!(tokens, whole);
    }

    #[test]
    fn zmodem_parser_rejects_corruption() {
        let payload: Vec<u8> = (0..64u8).map(|n| n.wrapping_mul(37) ^ 0x18).collect();
        for wide in [true, false] {
            let encoding = if wide {
                Encoding::Bin32
            } else {
                Encoding::Bin16
            };
            let prefix = position(ZDATA, 0, encoding);
            let packet = data(&payload, ZCRCE, wide);
            for bit in 0..packet.len() * 8 {
                let mut damaged = packet.clone();
                damaged[bit / 8] ^= 1 << (bit % 8);
                let mut stream = prefix.clone();
                stream.extend(damaged);
                // Following traffic must not be mistaken for the damaged packet.
                stream.extend(position(ZEOF, 64, encoding));
                for token in parse(&mut Parser::default(), &stream) {
                    assert!(
                        !matches!(token, Token::Data { .. }),
                        "bit {bit} produced {token:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn zmodem_parser_cancel_and_noise() {
        assert_eq!(parse(&mut Parser::default(), &[0x18; 5]), [Token::Cancel]);
        assert_eq!(parse(&mut Parser::default(), &ABORT), [Token::Cancel]);
        assert!(parse(&mut Parser::default(), b"\x18\x18\x18\x18x\x18").is_empty());
        let mut in_data = position(ZDATA, 0, Encoding::Bin32);
        in_data.extend(b"partial");
        in_data.extend([0x18; 5]);
        assert_eq!(
            parse(&mut Parser::default(), &in_data),
            [
                Token::Header(Header::with_offset(ZDATA, 0), Encoding::Bin32),
                Token::Cancel
            ]
        );
        let mut noisy = b"login: \x11hello **\r\n".to_vec();
        noisy.extend(position(ZRPOS, 7, Encoding::Hex));
        noisy.extend(b"\x11 trailing text");
        assert_eq!(
            parse(&mut Parser::default(), &noisy),
            [Token::Header(Header::with_offset(ZRPOS, 7), Encoding::Hex)]
        );
        let mut upper = b"**\x18B".to_vec();
        upper.extend(b"0100000023BE50");
        assert_eq!(
            parse(&mut Parser::default(), &upper),
            [Token::Header(
                Header::new(ZRINIT, [0, 0, 0, 0x23]),
                Encoding::Hex
            )]
        );
        let mut bad = b"**\x18B".to_vec();
        bad.extend(b"0100000023be51");
        assert!(parse(&mut Parser::default(), &bad).is_empty());
    }

    #[test]
    fn zmodem_parser_payload_limit() {
        let mut fits = position(ZDATA, 0, Encoding::Bin32);
        fits.extend(data(&vec![b'a'; MAX_PAYLOAD], ZCRCE, true));
        assert_eq!(
            parse(&mut Parser::default(), &fits)[1],
            Token::Data {
                payload: vec![b'a'; MAX_PAYLOAD],
                end: ZCRCE
            }
        );
        let mut long = position(ZDATA, 0, Encoding::Bin32);
        long.extend(data(&vec![b'a'; MAX_PAYLOAD + 1], ZCRCE, true));
        let tokens = parse(&mut Parser::default(), &long);
        assert!(tokens.contains(&Token::BadCrc));
        assert!(!tokens.iter().any(|t| matches!(t, Token::Data { .. })));
    }

    #[test]
    fn zmodem_parser_never_panics() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..200 {
            let noise: Vec<u8> = (0..4096)
                .map(|n| match random(&mut seed) {
                    // Bias towards protocol bytes so deeper states are reached.
                    value if n % 3 == 0 => b"*\x18ABChijklm0a"[value as usize % 13],
                    value => value,
                })
                .collect();
            let mut parser = Parser::default();
            for chunk in noise.chunks(97) {
                for token in parse(&mut parser, chunk) {
                    if let Token::Data { payload, .. } = token {
                        assert!(payload.len() <= MAX_PAYLOAD);
                    }
                }
            }
        }
    }
}
