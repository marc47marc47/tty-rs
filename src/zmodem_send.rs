//! Blocking ZMODEM sender: the peer is a receiver such as `rz`.
use crate::{
    zmodem::{self, Encoding, Header, Token, encode_data, encode_header},
    zmodem_transfer::{
        ABORT_LIMIT, ABORT_QUIET, Ending, FileInfo, FileResult, FileStatus, Link, Outcome,
        Progress, Source, Stop, Timing, Wire, ending,
    },
};
use std::time::{Duration, Instant};

const BLOCK: usize = 1024;

struct Sender<'a, 'b> {
    wire: Wire<'a>,
    source: &'b mut dyn Source,
    timing: Timing,
    wide: bool,
    escape_all: bool,
    window: usize,
    files: Vec<FileResult>,
    reported: Instant,
    failure: Option<String>,
}

enum Sent {
    Done,
    Skipped,
}

/// Counts timeouts for one protocol step and resends on each of them.
struct Wait {
    tries: u32,
    limit: u32,
}

/// `announce`: send `b"rz\r"` and ZRQINIT first, like a remote `sz` (only the
/// test doubles use it). Product code passes false with the peer's ZRINIT in
/// `initial`.
pub fn send_files(
    link: &mut dyn Link,
    source: &mut dyn Source,
    initial: &[u8],
    announce: bool,
    timing: Timing,
) -> Outcome {
    let mut sender = Sender {
        wire: Wire::new(link, initial),
        source,
        timing,
        wide: false,
        escape_all: false,
        window: 0,
        files: vec![],
        reported: Instant::now(),
        failure: None,
    };
    let ending = match sender.run(announce) {
        Ok(()) => Ending::Completed,
        Err(stop) => {
            match stop {
                Stop::Cancelled => {
                    let _ = sender.wire.send(&zmodem::ABORT);
                    // The receiver may still be answering what it already got.
                    sender.wire.drain(ABORT_QUIET, ABORT_LIMIT);
                }
                Stop::RemoteCancelled => sender.wire.skip_abort(),
                _ => {}
            }
            match sender.failure.take() {
                Some(message) => Ending::Failed(message),
                None => ending(stop),
            }
        }
    };
    sender.source.close();
    let (leftover, wire_in, wire_out) = sender.wire.finish();
    Outcome {
        ending,
        files: sender.files,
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

impl Sender<'_, '_> {
    fn wait(&self) -> Wait {
        Wait {
            tries: 0,
            limit: self.timing.retries,
        }
    }

    /// Next token for the current step; `resend` goes out again on a timeout.
    fn next(&mut self, wait: &mut Wait, resend: Option<&[u8]>) -> Result<Token, Stop> {
        loop {
            match self.wire.next(self.timing.frame) {
                Ok(Token::Header(header, _))
                    if matches!(header.kind, zmodem::ZCAN | zmodem::ZABORT) =>
                {
                    return Err(Stop::RemoteCancelled);
                }
                Ok(token) => return Ok(token),
                Err(Stop::Timeout) => {
                    wait.tries += 1;
                    if wait.tries >= wait.limit {
                        return Err(Stop::Timeout);
                    }
                    if let Some(bytes) = resend {
                        self.wire.send(bytes)?;
                    }
                }
                Err(stop) => return Err(stop),
            }
        }
    }

    fn binary(&self, header: Header) -> Vec<u8> {
        let encoding = if self.wide {
            Encoding::Bin32
        } else {
            Encoding::Bin16
        };
        let mut out = vec![];
        encode_header(header, encoding, self.escape_all, &mut out);
        out
    }

    fn run(&mut self, announce: bool) -> Result<(), Stop> {
        let request = announce.then(|| {
            let mut bytes = b"rz\r".to_vec();
            bytes.extend(hex(Header::new(zmodem::ZRQINIT, [0; 4])));
            bytes
        });
        if let Some(bytes) = &request {
            self.wire.send(bytes)?;
        }
        let mut wait = self.wait();
        loop {
            match self.next(&mut wait, request.as_deref())? {
                Token::Header(header, _) if header.kind == zmodem::ZRINIT => {
                    self.wide = header.data[3] & zmodem::CANFC32 != 0;
                    self.escape_all = header.data[3] & zmodem::ESCCTL != 0;
                    self.window = header.data[0] as usize | (header.data[1] as usize) << 8;
                    break;
                }
                Token::Header(header, _) if header.kind == zmodem::ZCHALLENGE => {
                    self.wire
                        .send(&hex(Header::new(zmodem::ZACK, header.data)))?;
                }
                _ => {}
            }
        }
        let count = self.source.count();
        for index in 0..count {
            let info = match self.source.open(index) {
                Ok(info) => info,
                Err(e) => {
                    self.files.push(FileResult {
                        name: String::new(),
                        bytes: 0,
                        status: FileStatus::Failed(e.to_string()),
                    });
                    continue;
                }
            };
            let mut offset = 0;
            let outcome = self.file(index, count, &info, &mut offset);
            self.source.close();
            let status = match outcome {
                Ok(Sent::Done) => FileStatus::Done,
                Ok(Sent::Skipped) => FileStatus::Skipped,
                Err(stop) => {
                    self.files.push(FileResult {
                        name: info.name,
                        bytes: offset,
                        status: FileStatus::Failed("傳輸中斷".into()),
                    });
                    return Err(stop);
                }
            };
            self.files.push(FileResult {
                name: info.name,
                bytes: offset,
                status,
            });
        }
        let fin = hex(Header::new(zmodem::ZFIN, [0; 4]));
        self.wire.send(&fin)?;
        let mut wait = Wait { tries: 0, limit: 3 };
        loop {
            match self.next(&mut wait, Some(&fin)) {
                Ok(Token::Header(header, _)) if header.kind == zmodem::ZFIN => break,
                Ok(_) => {}
                // Every file is already acknowledged: a silent peer is not a failure.
                Err(Stop::Timeout | Stop::Closed) => return Ok(()),
                Err(stop) => return Err(stop),
            }
        }
        let _ = self.wire.send(b"OO");
        self.wire.settle(Duration::from_millis(200));
        Ok(())
    }

    fn file_packet(&self, index: usize, count: usize, info: &FileInfo) -> Vec<u8> {
        let size = info.size.unwrap_or(0);
        let mut detail = info.name.clone().into_bytes();
        detail.push(0);
        detail.extend_from_slice(
            format!(
                "{size} {:o} 100644 0 {} {size}",
                info.modified.unwrap_or(0),
                count - index
            )
            .as_bytes(),
        );
        detail.push(0);
        let mut packet = self.binary(Header::new(zmodem::ZFILE, [0, 0, 0, 1]));
        encode_data(
            &detail,
            zmodem::ZCRCW,
            self.wide,
            self.escape_all,
            &mut packet,
        );
        packet
    }

    fn checksum(&mut self) -> u32 {
        let mut crc = !0;
        let mut position = 0;
        let mut block = [0u8; 8192];
        loop {
            match self.source.read(position, &mut block) {
                Ok(0) | Err(_) => return !crc,
                Ok(count) => {
                    crc = zmodem::crc32_add(crc, &block[..count]);
                    position += count as u64;
                }
            }
        }
    }

    fn progress(&mut self, index: usize, count: usize, info: &FileInfo, bytes: u64, force: bool) {
        if force || self.reported.elapsed() >= Duration::from_millis(100) {
            self.reported = Instant::now();
            self.wire.link().progress(&Progress {
                index,
                count,
                name: info.name.clone(),
                bytes,
                total: info.size,
            });
        }
    }

    fn file(
        &mut self,
        index: usize,
        count: usize,
        info: &FileInfo,
        offset: &mut u64,
    ) -> Result<Sent, Stop> {
        let size = info.size.unwrap_or(u64::MAX);
        let packet = self.file_packet(index, count, info);
        self.wire.send(&packet)?;
        let mut wait = self.wait();
        loop {
            if let Token::Header(header, _) = self.next(&mut wait, Some(&packet))? {
                match header.kind {
                    zmodem::ZRPOS => {
                        *offset = u64::from(header.offset()).min(size);
                        break;
                    }
                    zmodem::ZSKIP => return Ok(Sent::Skipped),
                    zmodem::ZNAK => self.wire.send(&packet)?,
                    zmodem::ZCRC => {
                        let crc = self.checksum();
                        self.wire
                            .send(&hex(Header::with_offset(zmodem::ZCRC, crc)))?;
                    }
                    _ => {}
                }
            }
        }
        self.progress(index, count, info, *offset, true);
        let mut block = [0u8; BLOCK];
        loop {
            // Step 4: stream the data from `offset`.
            let mut header_due = true;
            loop {
                let read = match self.source.read(*offset, &mut block) {
                    Ok(read) => read,
                    Err(e) => {
                        // Stop::Cancelled makes the caller send the abort sequence.
                        self.failure = Some(format!("讀取檔案失敗：{e}"));
                        return Err(Stop::Cancelled);
                    }
                };
                let mut frame = vec![];
                if header_due {
                    frame = self.binary(Header::with_offset(zmodem::ZDATA, *offset as u32));
                    header_due = false;
                }
                let last = read == 0 || *offset + read as u64 >= size || read < BLOCK;
                let end = if read == 0 {
                    zmodem::ZCRCE
                } else if self.window != 0 {
                    zmodem::ZCRCW
                } else if last {
                    zmodem::ZCRCE
                } else {
                    zmodem::ZCRCG
                };
                encode_data(&block[..read], end, self.wide, self.escape_all, &mut frame);
                self.wire.send(&frame)?;
                let mut moved = false;
                if end == zmodem::ZCRCW {
                    // A window-limited receiver acknowledges every block.
                    let mut wait = self.wait();
                    loop {
                        if let Token::Header(header, _) = self.next(&mut wait, Some(&frame))? {
                            match header.kind {
                                zmodem::ZACK => break,
                                zmodem::ZRPOS => {
                                    *offset = u64::from(header.offset()).min(size);
                                    moved = true;
                                    break;
                                }
                                zmodem::ZSKIP => return Ok(Sent::Skipped),
                                _ => {}
                            }
                        }
                    }
                    header_due = true;
                }
                if !moved {
                    *offset += read as u64;
                }
                self.progress(index, count, info, *offset, false);
                while let Some(token) = self.wire.poll()? {
                    if let Token::Header(header, _) = token {
                        match header.kind {
                            zmodem::ZRPOS => {
                                *offset = u64::from(header.offset()).min(size);
                                moved = true;
                            }
                            zmodem::ZSKIP => return Ok(Sent::Skipped),
                            zmodem::ZCAN | zmodem::ZABORT => return Err(Stop::RemoteCancelled),
                            _ => {}
                        }
                    }
                }
                if moved {
                    header_due = true;
                } else if last {
                    break;
                }
            }
            // Step 5: end of file.
            self.progress(index, count, info, *offset, true);
            let eof = self.binary(Header::with_offset(zmodem::ZEOF, *offset as u32));
            self.wire.send(&eof)?;
            let mut wait = self.wait();
            loop {
                if let Token::Header(header, _) = self.next(&mut wait, Some(&eof))? {
                    match header.kind {
                        zmodem::ZRINIT => return Ok(Sent::Done),
                        zmodem::ZSKIP => return Ok(Sent::Skipped),
                        zmodem::ZRPOS => {
                            *offset = u64::from(header.offset()).min(size);
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
