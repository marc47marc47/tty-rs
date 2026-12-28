use crate::{settings::Settings, transport::Transport};
use serial_assistant_rust::{
    zmodem_detect::Detector,
    zmodem_transfer::{Direction, Ending, FileResult, Progress},
};
use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub enum Command {
    Write(Vec<u8>),
    TerminalReply(Vec<u8>),
    File(PathBuf, u64),
    StopFile,
    Signals(bool, bool),
    /// Answers to `Event::TransferOffer`.
    Upload(Vec<PathBuf>),
    Download(PathBuf),
}
pub enum Event {
    Opened,
    Waiting,
    Received(Vec<u8>),
    Sent(Vec<u8>),
    WriteDone,
    FileDone(u64),
    Error(String),
    /// The remote side started `rz` (Upload) or `sz` (Download).
    TransferOffer(Direction),
    TransferProgress(Progress),
    /// Transfer bytes are only counted here: they are not `Received`/`Sent` events.
    TransferDone {
        ending: Ending,
        files: Vec<FileResult>,
        wire_in: u64,
        wire_out: u64,
    },
}

pub struct Worker {
    pub commands: SyncSender<Command>,
    pub events: Receiver<Event>,
    /// rz/sz starts are detected only while this is set (interactive terminal mode).
    pub zmodem: Arc<AtomicBool>,
    /// Set by the UI to decline an offer or stop a running transfer.
    pub cancel_transfer: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(settings: Settings) -> Self {
        let (commands, receiver) = mpsc::sync_channel(16);
        let (sender, events) = mpsc::sync_channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let zmodem = Arc::new(AtomicBool::new(false));
        let cancel_transfer = Arc::new(AtomicBool::new(false));
        let flags = (zmodem.clone(), cancel_transfer.clone());
        let thread = thread::spawn(move || {
            if let Err(error) = run(settings, receiver, &sender, &flag, &flags.0, &flags.1) {
                emit(&sender, Event::Error(error), &flag);
            }
        });
        Self {
            commands,
            events,
            zmodem,
            cancel_transfer,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Bounded queues apply backpressure without discarding received bytes. Shutdown
// remains possible while the UI is blocked by a native file dialog.
pub(crate) fn emit(sender: &SyncSender<Event>, mut event: Event, stop: &AtomicBool) -> bool {
    while !stop.load(Ordering::Relaxed) {
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Full(value)) => {
                event = value;
                thread::sleep(Duration::from_millis(2));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
    false
}

fn transmit(
    port: &mut Transport,
    data: &[u8],
    events: &SyncSender<Event>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut delivered = true;
    write_all(port, data, stop, &mut |written| {
        for chunk in written.chunks(8192) {
            if delivered && !emit(events, Event::Sent(chunk.to_vec()), stop) {
                delivered = false;
            }
        }
        delivered
    })
}

/// Writes everything, retrying while the device is busy. `on_written` sees each
/// accepted piece and returns false to stop early (the UI went away).
pub(crate) fn write_all(
    port: &mut Transport,
    data: &[u8],
    stop: &AtomicBool,
    on_written: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(), String> {
    let mut at = 0;
    let mut progress = Instant::now();
    while at < data.len() && !stop.load(Ordering::Relaxed) {
        let end = if port.datagram() {
            data.len()
        } else {
            (at + 8192).min(data.len())
        };
        let count = match port.write(&data[at..end]) {
            Ok(count) => count,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    && progress.elapsed() < Duration::from_millis(350) =>
            {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if count == 0 {
            return Err("寫入逾時：請檢查流量控制與連線。".into());
        }
        if !on_written(&data[at..at + count]) {
            return Ok(());
        }
        at += count;
        progress = Instant::now();
    }
    Ok(())
}

fn run(
    settings: Settings,
    commands: Receiver<Command>,
    events: &SyncSender<Event>,
    stop: &AtomicBool,
    zmodem: &AtomicBool,
    cancel_transfer: &AtomicBool,
) -> Result<(), String> {
    let mut port = Transport::open(&settings)?;
    let mut detector = Detector::default();
    // When half of a possible rz/sz header started being withheld from the views.
    let mut held: Option<Instant> = None;
    let mut ready = port.ready();
    if !emit(
        events,
        if ready { Event::Opened } else { Event::Waiting },
        stop,
    ) {
        return Ok(());
    }
    let mut file: Option<(File, u64)> = None;
    let mut incoming = [0u8; 65536];
    let mut outgoing = [0u8; 256];
    let chunk = (settings.baud.parse::<usize>().unwrap_or(115200) / 70).clamp(1, 256);
    while !stop.load(Ordering::Relaxed) {
        if let Ok(command) = commands.try_recv() {
            match command {
                Command::Write(bytes) => {
                    transmit(&mut port, &bytes, events, stop)?;
                    if !emit(events, Event::WriteDone, stop) {
                        break;
                    }
                }
                Command::TerminalReply(bytes) => transmit(&mut port, &bytes, events, stop)?,
                Command::File(path, generation) => {
                    file = Some((File::open(path).map_err(|e| e.to_string())?, generation));
                }
                Command::StopFile => file = None,
                Command::Signals(dtr, rts) => port.signals(dtr, rts).map_err(|e| e.to_string())?,
                // Answers are only meaningful while an offer is open.
                Command::Upload(_) | Command::Download(_) => {}
            }
        }
        let count = port.read(&mut incoming).map_err(|e| e.to_string())?;
        if port.ready() != ready {
            ready = port.ready();
            if !ready {
                file = None;
            }
            if !emit(
                events,
                if ready { Event::Opened } else { Event::Waiting },
                stop,
            ) {
                break;
            }
        }
        let mut hit = None;
        let mut data = vec![];
        if zmodem.load(Ordering::Relaxed) && !port.datagram() {
            if count > 0 {
                let scan = detector.feed(&incoming[..count]);
                data = scan.passthrough;
                hit = scan.hit;
            }
            if !detector.pending() {
                held = None;
            } else if held.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(50) {
                // No header followed: it was ordinary data after all.
                data.extend(detector.flush());
                held = None;
            }
        } else {
            data = detector.flush();
            data.extend_from_slice(&incoming[..count]);
            held = None;
        }
        for chunk in data.chunks(8192) {
            if !emit(events, Event::Received(chunk.to_vec()), stop) {
                return Ok(());
            }
        }
        if let Some(hit) = hit {
            file = None;
            crate::worker_transfer::run(&mut port, hit, &commands, events, stop, cancel_transfer)?;
        }
        // Also surfaces line errors and unplugged devices while idle.
        let empty = port.output_empty().map_err(|e| e.to_string())?;
        if empty && let Some((source, generation)) = &mut file {
            let count = source
                .read(&mut outgoing[..chunk])
                .map_err(|e| e.to_string())?;
            if count == 0 {
                let completed = *generation;
                file = None;
                if !emit(events, Event::FileDone(completed), stop) {
                    break;
                }
            } else {
                transmit(&mut port, &outgoing[..count], events, stop)?;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
