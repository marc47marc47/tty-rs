//! Shared ZMODEM transfer types and the transport/file abstractions used by
//! the blocking send and receive engines. No UI, sockets or file system here.
use crate::zmodem::{Encoding, Parser, Token};
use std::time::{Duration, Instant};

/// From the local user's point of view: `Upload` means the remote runs `rz`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug)]
pub enum Request {
    Upload(Vec<std::path::PathBuf>),
    Download(std::path::PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Zero based.
    pub index: usize,
    /// Zero means unknown (downloads).
    pub count: usize,
    pub name: String,
    pub bytes: u64,
    pub total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Done,
    Skipped,
    Failed(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileResult {
    pub name: String,
    pub bytes: u64,
    pub status: FileStatus,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    Completed,
    Cancelled,
    RemoteCancelled,
    Failed(String),
}

#[derive(Debug)]
pub struct Outcome {
    pub ending: Ending,
    pub files: Vec<FileResult>,
    /// Bytes that arrived after the transfer ended and belong to the terminal.
    pub leftover: Vec<u8>,
    /// Bytes the engine consumed: includes `initial`, excludes `leftover`
    /// (the leftover is counted again later as ordinary received data).
    pub wire_in: u64,
    pub wire_out: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub frame: Duration,
    pub retries: u32,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            frame: Duration::from_secs(10),
            retries: 5,
        }
    }
}

pub trait Link {
    /// Waits at most `timeout`. `Ok(0)` means timed out; `Err` means the link
    /// is gone. Must not block when `timeout` is zero.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize>;
    /// Returns once everything is written (back-pressure happens here).
    fn write(&mut self, data: &[u8]) -> std::io::Result<()>;
    fn cancelled(&self) -> bool;
    fn progress(&mut self, progress: &Progress);
}
pub trait Source {
    fn count(&self) -> usize;
    fn open(&mut self, index: usize) -> std::io::Result<FileInfo>;
    /// Must fill `buf` unless the end of the file is reached.
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize>;
    fn close(&mut self);
}
pub trait Sink {
    fn create(&mut self, info: &FileInfo) -> std::io::Result<()>;
    fn write(&mut self, data: &[u8]) -> std::io::Result<()>;
    fn finish(&mut self) -> std::io::Result<()>;
    fn discard(&mut self);
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Timeout,
    Cancelled,
    RemoteCancelled,
    Closed,
}

/// How long the line must stay silent after an abort before the terminal gets it back.
pub(crate) const ABORT_QUIET: Duration = Duration::from_millis(700);
/// Upper bound for discarding a peer that keeps sending after an abort.
pub(crate) const ABORT_LIMIT: Duration = Duration::from_secs(10);

/// Token-level view of a `Link`: buffers input, counts traffic and hands the
/// unconsumed tail back when the transfer ends.
pub(crate) struct Wire<'a> {
    link: &'a mut dyn Link,
    parser: Parser,
    buffer: Vec<u8>,
    start: usize,
    received: u64,
    sent: u64,
    after_hex: bool,
}
impl<'a> Wire<'a> {
    /// `initial` is placed in the input buffer first.
    pub(crate) fn new(link: &'a mut dyn Link, initial: &[u8]) -> Self {
        Self {
            link,
            parser: Parser::default(),
            buffer: initial.to_vec(),
            start: 0,
            received: initial.len() as u64,
            sent: 0,
            after_hex: false,
        }
    }

    fn parse(&mut self) -> Result<Option<Token>, Stop> {
        let (used, token) = self.parser.step(&self.buffer[self.start..]);
        self.start += used;
        if self.start == self.buffer.len() {
            self.buffer.clear();
            self.start = 0;
        }
        match token {
            Some(Token::Cancel) => Err(Stop::RemoteCancelled),
            Some(token) => {
                self.after_hex = matches!(token, Token::Header(_, Encoding::Hex));
                Ok(Some(token))
            }
            None => Ok(None),
        }
    }

    fn fill(&mut self, timeout: Duration) -> Result<usize, Stop> {
        let mut chunk = [0u8; 8192];
        let count = self
            .link
            .read(&mut chunk, timeout)
            .map_err(|_| Stop::Closed)?;
        self.buffer.extend_from_slice(&chunk[..count]);
        self.received += count as u64;
        Ok(count)
    }

    /// Next token, waiting at most `timeout`. Local cancellation is checked
    /// first and at least every 100 ms while waiting.
    pub(crate) fn next(&mut self, timeout: Duration) -> Result<Token, Stop> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.link.cancelled() {
                return Err(Stop::Cancelled);
            }
            if let Some(token) = self.parse()? {
                return Ok(token);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Stop::Timeout);
            }
            self.fill((deadline - now).min(Duration::from_millis(100)))?;
        }
    }

    /// Non-blocking variant: `Ok(None)` when no complete token is available.
    pub(crate) fn poll(&mut self) -> Result<Option<Token>, Stop> {
        if self.link.cancelled() {
            return Err(Stop::Cancelled);
        }
        if let Some(token) = self.parse()? {
            return Ok(Some(token));
        }
        if self.fill(Duration::ZERO)? == 0 {
            return Ok(None);
        }
        self.parse()
    }

    pub(crate) fn send(&mut self, data: &[u8]) -> Result<(), Stop> {
        self.link.write(data).map_err(|_| Stop::Closed)?;
        self.sent += data.len() as u64;
        Ok(())
    }

    /// The next unparsed byte, waiting for it until `deadline`; `None` when
    /// nothing arrives in time.
    fn peek(&mut self, deadline: Instant) -> Option<u8> {
        loop {
            if let Some(&byte) = self.buffer.get(self.start) {
                return Some(byte);
            }
            let now = Instant::now();
            if now >= deadline || self.link.cancelled() {
                return None;
            }
            self.buffer.clear();
            self.start = 0;
            if self
                .fill((deadline - now).min(Duration::from_millis(100)))
                .is_err()
            {
                return None;
            }
        }
    }

    /// Drops the CR, LF/0x8A and optional XON that follow a hex header, so
    /// they never reach the terminal as stray bytes.
    fn skip_trailer(&mut self, deadline: Instant) {
        if !std::mem::take(&mut self.after_hex) {
            return;
        }
        if self.peek(deadline) != Some(0x0D) {
            return;
        }
        self.start += 1;
        if !matches!(self.peek(deadline), Some(0x0A | 0x8A)) {
            return;
        }
        self.start += 1;
        // The XON is optional: only take it when it is already here.
        if self.buffer.get(self.start) == Some(&0x11) {
            self.start += 1;
        }
    }

    /// Waits at most `timeout` and removes up to two `b'O'` from the head of
    /// the unparsed input; stops at any other byte without consuming it.
    pub(crate) fn skip_oo(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        self.skip_trailer(deadline);
        for _ in 0..2 {
            if self.peek(deadline) != Some(b'O') {
                return;
            }
            self.start += 1;
        }
    }

    /// Removes the tail of a hex header without waiting for the "OO".
    pub(crate) fn settle(&mut self, timeout: Duration) {
        self.skip_trailer(Instant::now() + timeout);
    }

    /// Drops what is left of an abort sequence (CAN and BS bytes).
    pub(crate) fn skip_abort(&mut self) {
        while matches!(self.buffer.get(self.start), Some(0x18 | 0x08)) {
            self.start += 1;
        }
    }

    /// After this side aborted: the peer was still streaming, so what follows is
    /// the rest of that stream and not terminal output. Reads until the line has
    /// been silent for `quiet` (or `limit` has passed) and drops the frames.
    /// What came after the last complete frame is kept as leftover when it can
    /// be the peer's ordinary output (a shell prompt): it holds no ZDLE, which
    /// every piece of a cut-off frame of any length almost certainly does.
    /// Local cancellation is ignored here: it is the reason this runs.
    pub(crate) fn drain(&mut self, quiet: Duration, limit: Duration) {
        let mut tail = vec![];
        let pending = self.buffer.split_off(self.start);
        self.buffer.clear();
        self.start = 0;
        self.sift(&pending, &mut tail);
        let deadline = Instant::now() + limit;
        let mut last = Instant::now();
        let mut chunk = [0u8; 8192];
        while Instant::now() < deadline && last.elapsed() < quiet {
            match self.link.read(&mut chunk, Duration::from_millis(50)) {
                Ok(0) => {}
                Ok(count) => {
                    self.received += count as u64;
                    last = Instant::now();
                    self.sift(&chunk[..count], &mut tail);
                }
                Err(_) => break,
            }
        }
        // The peer's own abort sequence may lead what it printed afterwards.
        let text = tail
            .iter()
            .position(|byte| !matches!(byte, 0x18 | 0x08))
            .map_or(&[][..], |first| &tail[first..]);
        if !text.contains(&crate::zmodem::ZDLE) {
            self.buffer = text.to_vec();
        }
    }

    /// Runs `data` through the parser and keeps in `tail` only the bytes that
    /// follow the last frame it completed.
    fn sift(&mut self, data: &[u8], tail: &mut Vec<u8>) {
        let mut at = 0;
        while at < data.len() {
            let (used, token) = self.parser.step(&data[at..]);
            match token {
                Some(_) => tail.clear(),
                None => tail.extend_from_slice(&data[at..at + used]),
            }
            at += used;
        }
    }

    pub(crate) fn link(&mut self) -> &mut dyn Link {
        &mut *self.link
    }

    /// Returns (leftover, wire_in, wire_out).
    pub(crate) fn finish(self) -> (Vec<u8>, u64, u64) {
        let leftover = self.buffer[self.start..].to_vec();
        let consumed = self.received - leftover.len() as u64;
        (leftover, consumed, self.sent)
    }
}

pub(crate) fn ending(stop: Stop) -> Ending {
    match stop {
        Stop::Timeout => Ending::Failed("逾時".into()),
        Stop::Cancelled => Ending::Cancelled,
        Stop::RemoteCancelled => Ending::RemoteCancelled,
        Stop::Closed => Ending::Failed("連線已中斷".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zmodem::{self, Header, encode_header};
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Script {
        input: VecDeque<Vec<u8>>,
        written: Vec<u8>,
        cancel: bool,
        reads: usize,
    }
    impl Link for Script {
        fn read(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            self.reads += 1;
            match self.input.pop_front() {
                Some(data) => {
                    buf[..data.len()].copy_from_slice(&data);
                    Ok(data.len())
                }
                None => {
                    std::thread::sleep(timeout.min(Duration::from_millis(5)));
                    Ok(0)
                }
            }
        }
        fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
            self.written.extend_from_slice(data);
            Ok(())
        }
        fn cancelled(&self) -> bool {
            self.cancel
        }
        fn progress(&mut self, _: &Progress) {}
    }
    fn zrinit() -> Vec<u8> {
        let mut out = vec![];
        encode_header(
            Header::new(zmodem::ZRINIT, [0, 0, 0, 0x23]),
            Encoding::Hex,
            false,
            &mut out,
        );
        out
    }

    #[test]
    fn wire_reads_initial_first() {
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, &zrinit());
        assert_eq!(
            wire.next(Duration::from_secs(1)),
            Ok(Token::Header(
                Header::new(zmodem::ZRINIT, [0, 0, 0, 0x23]),
                Encoding::Hex
            ))
        );
        wire.send(b"abc").unwrap();
        let (leftover, wire_in, wire_out) = wire.finish();
        assert_eq!(leftover, b"\r\x8a\x11");
        assert_eq!((wire_in, wire_out), (18, 3));
        assert_eq!(link.reads, 0);
        assert_eq!(link.written, b"abc");
    }

    #[test]
    fn wire_times_out_and_cancels() {
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, &[]);
        let started = Instant::now();
        assert_eq!(wire.next(Duration::from_millis(50)), Err(Stop::Timeout));
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert_eq!(wire.poll(), Ok(None));
        let mut link = Script {
            cancel: true,
            ..Default::default()
        };
        let mut wire = Wire::new(&mut link, &zrinit());
        assert_eq!(wire.next(Duration::from_secs(1)), Err(Stop::Cancelled));
        assert_eq!(wire.poll(), Err(Stop::Cancelled));
        let mut link = Script::default();
        link.input.push_back(vec![0x18; 5]);
        let mut wire = Wire::new(&mut link, &[]);
        assert_eq!(
            wire.next(Duration::from_secs(1)),
            Err(Stop::RemoteCancelled)
        );
    }

    #[test]
    fn wire_skip_oo_and_leftover() {
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, b"OO$ ");
        wire.skip_oo(Duration::from_millis(20));
        assert_eq!(wire.finish().0, b"$ ");
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, b"Ox");
        wire.skip_oo(Duration::from_millis(20));
        assert_eq!(wire.finish().0, b"x");
        // After a hex header its CR/LF tail is removed before the "OO".
        let mut fin = vec![];
        encode_header(
            Header::new(zmodem::ZFIN, [0; 4]),
            Encoding::Hex,
            false,
            &mut fin,
        );
        fin.extend_from_slice(b"OO\r\n$ ");
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, &fin);
        assert!(wire.next(Duration::from_secs(1)).is_ok());
        wire.skip_oo(Duration::from_millis(20));
        assert_eq!(wire.finish().0, b"\r\n$ ");
        let mut link = Script::default();
        link.input.push_back(b"O".to_vec());
        link.input.push_back(b"Onext".to_vec());
        let mut wire = Wire::new(&mut link, &[]);
        wire.skip_oo(Duration::from_secs(1));
        assert_eq!(wire.finish().0, b"next");
    }

    #[test]
    fn wire_counts_exclude_leftover() {
        let mut link = Script::default();
        let mut tail = zrinit();
        tail.extend_from_slice(b"prompt");
        link.input.push_back(tail.clone());
        let mut wire = Wire::new(&mut link, b"noise");
        assert!(wire.next(Duration::from_secs(1)).is_ok());
        wire.settle(Duration::from_millis(20));
        let (leftover, wire_in, _) = wire.finish();
        assert_eq!(leftover, b"prompt");
        assert_eq!(wire_in, (5 + tail.len() - leftover.len()) as u64);
        let mut link = Script::default();
        let mut wire = Wire::new(&mut link, &[0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 8, 8, b'$']);
        assert_eq!(
            wire.next(Duration::from_secs(1)),
            Err(Stop::RemoteCancelled)
        );
        wire.skip_abort();
        assert_eq!(wire.finish().0, b"$");
    }
}
