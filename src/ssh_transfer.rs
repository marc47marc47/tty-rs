//! Bridges an SSH channel task to the blocking ZMODEM engine.
//! File and protocol work runs on a blocking thread; bytes cross bounded queues.
use crate::{
    zmodem_files::{DiskSink, DiskSource},
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Link, Outcome, Progress, Request, Timing},
};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

pub struct Running {
    /// Bytes received from the remote side, for the engine.
    pub to_engine: mpsc::Sender<Vec<u8>>,
    /// Bytes the engine wants written to the remote side.
    pub from_engine: mpsc::Receiver<Vec<u8>>,
    pub cancel: Arc<AtomicBool>,
    pub task: tokio::task::JoinHandle<Outcome>,
}

struct Bridge {
    input: mpsc::Receiver<Vec<u8>>,
    output: mpsc::Sender<Vec<u8>>,
    buffer: VecDeque<u8>,
    cancel: Arc<AtomicBool>,
    handle: tokio::runtime::Handle,
    progress: Box<dyn Fn(Progress) + Send>,
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "SSH 連線已結束")
}

impl Link for Bridge {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.buffer.is_empty() {
            let chunk = if timeout.is_zero() {
                match self.input.try_recv() {
                    Ok(chunk) => chunk,
                    Err(mpsc::error::TryRecvError::Empty) => return Ok(0),
                    Err(mpsc::error::TryRecvError::Disconnected) => return Err(closed()),
                }
            } else {
                let input = &mut self.input;
                match self
                    .handle
                    .block_on(async { tokio::time::timeout(timeout, input.recv()).await })
                {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => return Err(closed()),
                    Err(_) => return Ok(0),
                }
            };
            self.buffer.extend(chunk);
        }
        let count = buf.len().min(self.buffer.len());
        for (slot, byte) in buf.iter_mut().zip(self.buffer.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.output
            .blocking_send(data.to_vec())
            .map_err(|_| closed())
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    fn progress(&mut self, progress: &Progress) {
        (self.progress)(progress.clone());
    }
}

/// Starts the engine for an answered offer. Must be called inside a tokio runtime.
/// `progress` runs on the engine thread and must not block.
pub fn spawn(
    request: Request,
    initial: Vec<u8>,
    progress: Box<dyn Fn(Progress) + Send>,
) -> Running {
    let (to_engine, input) = mpsc::channel(256);
    let (output, from_engine) = mpsc::channel(16);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut bridge = Bridge {
        input,
        output,
        buffer: VecDeque::new(),
        cancel: cancel.clone(),
        handle: tokio::runtime::Handle::current(),
        progress,
    };
    let task = tokio::task::spawn_blocking(move || {
        let mut outcome = match request {
            Request::Upload(paths) => send_files(
                &mut bridge,
                &mut DiskSource::new(paths),
                &initial,
                false,
                Timing::default(),
            ),
            Request::Download(directory) => receive_files(
                &mut bridge,
                &mut DiskSink::new(directory),
                &initial,
                Timing::default(),
            ),
        };
        // Whatever arrived after the engine stopped reading belongs to the terminal.
        // Closing first makes later sends fail instead of vanishing.
        bridge.input.close();
        outcome.leftover.extend(bridge.buffer.drain(..));
        while let Ok(chunk) = bridge.input.try_recv() {
            outcome.leftover.extend(chunk);
        }
        outcome
    });
    Running {
        to_engine,
        from_engine,
        cancel,
        task,
    }
}
