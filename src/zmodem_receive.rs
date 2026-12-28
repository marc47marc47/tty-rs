//! Blocking ZMODEM receiver: the peer is a sender such as `sz`.
use crate::{
    zmodem::{self, Encoding, Header, Token, encode_header},
    zmodem_transfer::{
        ABORT_LIMIT, ABORT_QUIET, Ending, FileInfo, FileResult, FileStatus, Link, Outcome,
        Progress, Sink, Stop, Timing, Wire, ending,
    },
};
use std::time::{Duration, Instant};

struct Receiver<'a, 'b> {
    wire: Wire<'a>,
    sink: &'b mut dyn Sink,
    timing: Timing,
    files: Vec<FileResult>,
    failure: Option<String>,
    reported: Instant,
    /// ZRQINIT headers that were already in `initial`: the first ZRINIT answers them.
    answered: usize,
}

/// Counts the sender's requests in the bytes that started the session.
fn requests(initial: &[u8]) -> usize {
    let mut parser = zmodem::Parser::default();
    let (mut at, mut count) = (0, 0);
    loop {
        let (used, token) = parser.step(&initial[at..]);
        at += used;
        match token {
            Some(Token::Header(header, _)) if header.kind == zmodem::ZRQINIT => count += 1,
            Some(_) => {}
            None => return count,
        }
    }
}

/// Always sends ZRINIT first. `initial` may be empty or hold the peer's
/// ZRQINIT.
pub fn receive_files(
    link: &mut dyn Link,
    sink: &mut dyn Sink,
    initial: &[u8],
    timing: Timing,
) -> Outcome {
    let mut receiver = Receiver {
        wire: Wire::new(link, initial),
        sink,
        timing,
        files: vec![],
        failure: None,
        reported: Instant::now(),
        answered: requests(initial),
    };
    let ending = match receiver.run() {
        Ok(()) => Ending::Completed,
        Err(stop) => {
            receiver.sink.discard();
            match stop {
                Stop::Cancelled => {
                    let _ = receiver.wire.send(&zmodem::ABORT);
                    // A fast sender has megabytes on the way; none of it is terminal text.
                    receiver.wire.drain(ABORT_QUIET, ABORT_LIMIT);
                }
                Stop::RemoteCancelled => receiver.wire.skip_abort(),
                _ => {}
            }
            match receiver.failure.take() {
                Some(message) => Ending::Failed(message),
                None => ending(stop),
            }
        }
    };
    let (leftover, wire_in, wire_out) = receiver.wire.finish();
    Outcome {
        ending,
        files: receiver.files,
        leftover,
        wire_in,
        wire_out,
    }
}

fn hex(header: Header) -> Vec<u8> {
    let mut out = vec![];
    encode_header(header, Encoding::Hex, false, &mut out);
    out
}
fn position(kind: u8, offset: u64) -> Vec<u8> {
    hex(Header::with_offset(kind, offset as u32))
}
fn ready() -> Vec<u8> {
    hex(Header::new(
        zmodem::ZRINIT,
        [0, 0, 0, zmodem::CANFDX | zmodem::CANOVIO | zmodem::CANFC32],
    ))
}

/// File name up to the first NUL, then decimal size and octal time.
fn describe(payload: &[u8]) -> FileInfo {
    let mut parts = payload.splitn(2, |&byte| byte == 0);
    let name = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    let rest = parts.next().unwrap_or_default();
    let rest = rest.split(|&byte| byte == 0).next().unwrap_or_default();
    let rest = String::from_utf8_lossy(rest);
    let mut fields = rest.split_ascii_whitespace();
    let size = fields.next().and_then(|field| field.parse().ok());
    let modified = fields
        .next()
        .and_then(|field| u64::from_str_radix(field, 8).ok())
        .filter(|&time| time != 0);
    FileInfo {
        name,
        size,
        modified,
    }
}

impl Receiver<'_, '_> {
    /// Sets the reason and aborts the session (the caller sends ABORT).
    fn fail(&mut self, message: impl Into<String>) -> Stop {
        self.failure = Some(message.into());
        Stop::Cancelled
    }

    /// Next token; `resend` goes out again on each timeout. Returns the
    /// number of timeouts through `tries`.
    fn next(&mut self, tries: &mut u32, resend: &[u8]) -> Result<Token, Stop> {
        loop {
            match self.wire.next(self.timing.frame) {
                Ok(Token::Header(header, _))
                    if matches!(header.kind, zmodem::ZCAN | zmodem::ZABORT) =>
                {
                    return Err(Stop::RemoteCancelled);
                }
                Ok(token) => return Ok(token),
                Err(Stop::Timeout) => {
                    *tries += 1;
                    if *tries >= self.timing.retries {
                        return Err(Stop::Timeout);
                    }
                    self.wire.send(resend)?;
                }
                Err(stop) => return Err(stop),
            }
        }
    }

    fn run(&mut self) -> Result<(), Stop> {
        let ready = ready();
        self.wire.send(&ready)?;
        let mut tries = 0;
        loop {
            let token = self.next(&mut tries, &ready)?;
            let Token::Header(header, _) = token else {
                continue;
            };
            match header.kind {
                zmodem::ZRQINIT => {
                    // A request that arrives over the line is always answered at once:
                    // lrzsz's sz discards its input when it starts, so a ZRINIT sent
                    // before its ZRQINIT was never seen and it would wait for a timeout.
                    // Only the requests that started this session are already answered.
                    if self.answered > 0 {
                        self.answered -= 1;
                    } else {
                        self.wire.send(&ready)?;
                    }
                }
                zmodem::ZSINIT => {
                    let _ = self.wire.next(self.timing.frame);
                    self.wire
                        .send(&hex(Header::new(zmodem::ZACK, [1, 0, 0, 0])))?;
                }
                zmodem::ZFILE => {
                    tries = 0;
                    match self.next(&mut tries, &ready)? {
                        Token::Data { payload, .. } => {
                            let info = describe(&payload);
                            match self.sink.create(&info) {
                                Ok(()) => {
                                    self.file(&info)?;
                                    self.wire.send(&ready)?;
                                }
                                Err(e) => {
                                    self.wire.send(&hex(Header::new(zmodem::ZSKIP, [0; 4])))?;
                                    self.files.push(FileResult {
                                        name: info.name,
                                        bytes: 0,
                                        status: FileStatus::Failed(e.to_string()),
                                    });
                                }
                            }
                        }
                        _ => self.wire.send(&hex(Header::new(zmodem::ZNAK, [0; 4])))?,
                    }
                    tries = 0;
                }
                zmodem::ZFIN => {
                    self.wire.send(&hex(Header::new(zmodem::ZFIN, [0; 4])))?;
                    self.wire.skip_oo(Duration::from_secs(1));
                    return Ok(());
                }
                zmodem::ZCOMMAND => return Err(self.fail("遠端要求執行指令，已拒絕")),
                _ => {}
            }
        }
    }

    fn progress(&mut self, info: &FileInfo, bytes: u64, force: bool) {
        if force || self.reported.elapsed() >= Duration::from_millis(100) {
            self.reported = Instant::now();
            let index = self.files.len();
            self.wire.link().progress(&Progress {
                index,
                count: 0,
                name: info.name.clone(),
                bytes,
                total: info.size,
            });
        }
    }

    /// Receives one file after `sink.create` succeeded; returns once the
    /// sender's ZEOF matches what was written.
    fn file(&mut self, info: &FileInfo) -> Result<(), Stop> {
        let mut pos: u64 = 0;
        let mut sync = false;
        // A ZRPOS is on its way and the matching ZDATA has not arrived yet:
        // further mismatches are the old stream, not a reason to ask again.
        let mut asked = true;
        self.wire.send(&position(zmodem::ZRPOS, pos))?;
        self.progress(info, pos, true);
        let mut tries = 0;
        loop {
            let before = tries;
            let token = self.next(&mut tries, &position(zmodem::ZRPOS, pos))?;
            if tries != before {
                asked = true;
                sync = false;
            }
            match token {
                Token::Header(header, _) => match header.kind {
                    zmodem::ZDATA => {
                        if u64::from(header.offset()) == pos {
                            sync = true;
                            asked = false;
                            tries = 0;
                        } else {
                            sync = false;
                            if !asked {
                                asked = true;
                                self.wire.send(&position(zmodem::ZRPOS, pos))?;
                            }
                        }
                    }
                    zmodem::ZEOF => {
                        if u64::from(header.offset()) == pos {
                            let status = match self.sink.finish() {
                                Ok(()) => FileStatus::Done,
                                Err(e) => FileStatus::Failed(e.to_string()),
                            };
                            self.progress(info, pos, true);
                            self.files.push(FileResult {
                                name: info.name.clone(),
                                bytes: pos,
                                status,
                            });
                            return Ok(());
                        }
                        sync = false;
                        if !asked {
                            asked = true;
                            self.wire.send(&position(zmodem::ZRPOS, pos))?;
                        }
                    }
                    zmodem::ZFILE => {
                        // The sender did not see the ZRPOS: always answer.
                        sync = false;
                        asked = true;
                        self.wire.send(&position(zmodem::ZRPOS, pos))?;
                    }
                    zmodem::ZFIN => {
                        self.wire.send(&hex(Header::new(zmodem::ZFIN, [0; 4])))?;
                        self.failure = Some("遠端提前結束".into());
                        // Not an abort: the peer already said goodbye.
                        return Err(Stop::Closed);
                    }
                    _ => {}
                },
                Token::Data { payload, end } => {
                    if !sync {
                        continue;
                    }
                    if let Err(e) = self.sink.write(&payload) {
                        return Err(self.fail(format!("寫入檔案失敗：{e}")));
                    }
                    pos += payload.len() as u64;
                    tries = 0;
                    if matches!(end, zmodem::ZCRCQ | zmodem::ZCRCW) {
                        self.wire.send(&position(zmodem::ZACK, pos))?;
                    }
                    self.progress(info, pos, false);
                }
                Token::BadCrc => {
                    sync = false;
                    if !asked {
                        asked = true;
                        self.wire.send(&position(zmodem::ZRPOS, pos))?;
                    }
                }
                Token::Cancel => return Err(Stop::RemoteCancelled),
            }
        }
    }
}
