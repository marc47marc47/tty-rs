#![allow(dead_code)]
//! Test doubles for the ZMODEM engines: an in-memory link pair with optional
//! fault injection, and in-memory file sources and sinks.
use serial_assistant_rust::zmodem_transfer::{FileInfo, Link, Progress, Sink, Source};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel},
    },
    time::Duration,
};

pub type Output = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;
/// Named files held in memory: (name, content).
pub type Files = Vec<(String, Vec<u8>)>;
/// Where a `MemorySink` puts finished files; shared with the test.
pub type Store = Arc<Mutex<Files>>;

/// A `Link` fed by a channel; `output` decides where written bytes go.
pub struct QueueLink {
    pub input: Receiver<Vec<u8>>,
    pub output: Output,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<Mutex<Vec<Progress>>>,
    buffer: VecDeque<u8>,
}
impl QueueLink {
    pub fn new(input: Receiver<Vec<u8>>, output: Output) -> Self {
        Self {
            input,
            output,
            cancel: Arc::default(),
            progress: Arc::default(),
            buffer: VecDeque::new(),
        }
    }
    /// Reads until `total` bytes arrived or `timeout` passed without data.
    pub fn take(&mut self, total: usize, timeout: Duration) -> Vec<u8> {
        let mut seen = vec![];
        let mut chunk = [0u8; 4096];
        while seen.len() < total {
            let wanted = (total - seen.len()).min(chunk.len());
            match self.read(&mut chunk[..wanted], timeout) {
                Ok(0) | Err(_) => break,
                Ok(count) => seen.extend_from_slice(&chunk[..count]),
            }
        }
        seen
    }
    /// Reads everything until the peer hangs up or stays silent for `quiet`.
    pub fn drain(&mut self, quiet: Duration) -> Vec<u8> {
        self.take(usize::MAX, quiet)
    }
}
impl Link for QueueLink {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.buffer.is_empty() {
            let received = if timeout.is_zero() {
                match self.input.try_recv() {
                    Ok(data) => Some(data),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
            } else {
                match self.input.recv_timeout(timeout) {
                    Ok(data) => Some(data),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
            };
            match received {
                Some(data) => self.buffer.extend(data),
                None => return Ok(0),
            }
        }
        let count = buf.len().min(self.buffer.len());
        for (target, byte) in buf.iter_mut().zip(self.buffer.drain(..count)) {
            *target = byte;
        }
        Ok(count)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        (self.output)(data)
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    fn progress(&mut self, progress: &Progress) {
        self.progress.lock().unwrap().push(progress.clone());
    }
}

fn sender(queue: SyncSender<Vec<u8>>) -> Output {
    Box::new(move |data| {
        queue
            .send(data.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    })
}

/// Two connected links. The queues are bounded so a fast writer feels
/// back-pressure like on a real connection.
pub fn pipe() -> (QueueLink, QueueLink) {
    pipe_with(|data| vec![data])
}

/// Like `pipe`, but every write from the first link to the second passes
/// through `fault`, which may split, alter or drop the bytes.
pub fn pipe_with(
    mut fault: impl FnMut(Vec<u8>) -> Vec<Vec<u8>> + Send + 'static,
) -> (QueueLink, QueueLink) {
    let (to_second, second_input) = sync_channel(256);
    let (to_first, first_input) = sync_channel(256);
    let faulty: Output = Box::new(move |data| {
        for piece in fault(data.to_vec()) {
            if !piece.is_empty() {
                to_second
                    .send(piece)
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            }
        }
        Ok(())
    });
    (
        QueueLink::new(first_input, faulty),
        QueueLink::new(second_input, sender(to_first)),
    )
}

pub struct MemorySource {
    pub files: Files,
    current: Option<usize>,
}
impl MemorySource {
    pub fn new(files: Files) -> Self {
        Self {
            files,
            current: None,
        }
    }
}
impl Source for MemorySource {
    fn count(&self) -> usize {
        self.files.len()
    }
    fn open(&mut self, index: usize) -> io::Result<FileInfo> {
        let (name, content) = self
            .files
            .get(index)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.current = Some(index);
        Ok(FileInfo {
            name: name.clone(),
            size: Some(content.len() as u64),
            modified: None,
        })
    }
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let index = self
            .current
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let content = &self.files[index].1;
        let start = (offset as usize).min(content.len());
        let count = buf.len().min(content.len() - start);
        buf[..count].copy_from_slice(&content[start..start + count]);
        Ok(count)
    }
    fn close(&mut self) {
        self.current = None;
    }
}

#[derive(Default)]
pub struct MemorySink {
    pub files: Store,
    pub fail_create: bool,
    /// Number of `create` calls, successful or not.
    pub created: Arc<AtomicUsize>,
    /// The file being received, not yet finished.
    pub current: Option<(String, Vec<u8>)>,
}
impl MemorySink {
    pub fn new(files: Store) -> Self {
        Self {
            files,
            ..Default::default()
        }
    }
}
impl Sink for MemorySink {
    fn create(&mut self, info: &FileInfo) -> io::Result<()> {
        self.created.fetch_add(1, Ordering::Relaxed);
        if self.fail_create {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.current = Some((info.name.clone(), vec![]));
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        match &mut self.current {
            Some((_, content)) => {
                content.extend_from_slice(data);
                Ok(())
            }
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }
    fn finish(&mut self) -> io::Result<()> {
        let file = self
            .current
            .take()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        self.files.lock().unwrap().push(file);
        Ok(())
    }
    fn discard(&mut self) {
        self.current = None;
    }
}
