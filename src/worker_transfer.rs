//! rz/sz on the serial/TCP worker thread: offer, answer and the blocking transfer.
use crate::{
    transport::Transport,
    worker::{Command, Event, emit, write_all},
};
use serial_assistant_rust::{
    zmodem,
    zmodem_detect::Hit,
    zmodem_files::{DiskSink, DiskSource},
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Direction, Ending, Link, Progress, Request, Timing},
};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

/// How long an unanswered offer is kept before it is declined.
const OFFER_WAIT: Duration = Duration::from_secs(60);

struct PortLink<'a> {
    port: &'a mut Transport,
    events: &'a SyncSender<Event>,
    stop: &'a AtomicBool,
    cancel: &'a AtomicBool,
}
impl Link for PortLink<'_> {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        let started = Instant::now();
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let count = self.port.read(buf)?;
            if count > 0 {
                return Ok(count);
            }
            if !self.port.ready() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if started.elapsed() >= timeout {
                return Ok(0);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        // Transfer bytes are counted at the end, never reported as sent frames.
        write_all(self.port, data, self.stop, &mut |_| true).map_err(io::Error::other)
    }
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Acquire)
    }
    fn progress(&mut self, progress: &Progress) {
        // Advisory: a busy UI simply misses a report.
        let _ = self
            .events
            .try_send(Event::TransferProgress(progress.clone()));
    }
}

fn done(events: &SyncSender<Event>, stop: &AtomicBool, ending: Ending) {
    emit(
        events,
        Event::TransferDone {
            ending,
            files: vec![],
            wire_in: 0,
            wire_out: 0,
        },
        stop,
    );
}

/// Handles one detected rz/sz start: asks the UI, then runs the transfer on this thread.
pub fn run(
    port: &mut Transport,
    hit: Hit,
    commands: &Receiver<Command>,
    events: &SyncSender<Event>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    cancel.store(false, Ordering::Release);
    if !emit(events, Event::TransferOffer(hit.direction), stop) {
        return Ok(());
    }
    let deadline = Instant::now() + OFFER_WAIT;
    let mut scratch = [0u8; 4096];
    let request = loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            break None;
        }
        match commands.try_recv() {
            Ok(Command::Upload(paths)) if hit.direction == Direction::Upload => {
                break Some(Request::Upload(paths));
            }
            Ok(Command::Download(directory)) if hit.direction == Direction::Download => {
                break Some(Request::Download(directory));
            }
            // An answer that does not match what the remote side asked for.
            Ok(Command::Upload(_) | Command::Download(_)) => break None,
            // Nothing may be written into the protocol stream; report it as finished unsent.
            Ok(Command::Write(_)) => {
                emit(events, Event::WriteDone, stop);
            }
            Ok(Command::File(_, generation)) => {
                emit(events, Event::FileDone(generation), stop);
            }
            Ok(Command::Signals(dtr, rts)) => port.signals(dtr, rts).map_err(|e| e.to_string())?,
            Ok(Command::TerminalReply(_) | Command::StopFile) | Err(_) => {}
        }
        // The remote program repeats its header while it waits; the first one is kept.
        port.read(&mut scratch).map_err(|e| e.to_string())?;
        if !port.ready() {
            done(events, stop, Ending::Cancelled);
            return Ok(());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let Some(request) = request else {
        write_all(port, &zmodem::ABORT, stop, &mut |_| true)?;
        done(events, stop, Ending::Cancelled);
        return Ok(());
    };
    let mut link = PortLink {
        port,
        events,
        stop,
        cancel,
    };
    let outcome = match request {
        Request::Upload(paths) => send_files(
            &mut link,
            &mut DiskSource::new(paths),
            &hit.rest,
            false,
            Timing::default(),
        ),
        Request::Download(directory) => receive_files(
            &mut link,
            &mut DiskSink::new(directory),
            &hit.rest,
            Timing::default(),
        ),
    };
    emit(
        events,
        Event::TransferDone {
            ending: outcome.ending,
            files: outcome.files,
            wire_in: outcome.wire_in,
            wire_out: outcome.wire_out,
        },
        stop,
    );
    for chunk in outcome.leftover.chunks(8192) {
        if !emit(events, Event::Received(chunk.to_vec()), stop) {
            break;
        }
    }
    Ok(())
}
