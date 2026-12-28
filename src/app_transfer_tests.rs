//! rz/sz over the serial/TCP worker. The test end of a TCP connection plays rz or sz.
use super::*;
use crate::{
    ssh_fixture::zmodem_support::{Files, MemorySink, MemorySource, Store},
    transfer_ui::TransferState,
};
use serial_assistant_rust::{
    zmodem,
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Direction, Ending, Link, Outcome, Progress, Request, Timing},
};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    thread,
};

const ZRINIT: &[u8] = b"**\x18B0100000023be50\r\x8a\x11";

struct TcpLink(TcpStream);
impl Link for TcpLink {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        self.0
            .set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        match self.0.read(buf) {
            Ok(0) => Err(io::ErrorKind::BrokenPipe.into()),
            Ok(count) => Ok(count),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(0)
            }
            Err(e) => Err(e),
        }
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.0.write_all(data)
    }
    fn cancelled(&self) -> bool {
        false
    }
    fn progress(&mut self, _: &Progress) {}
}

fn pump(app: &mut App, condition: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition(app) {
        app.poll();
        app.workspace.poll();
        assert!(Instant::now() < deadline, "app timeout: {:?}", app.error);
        thread::sleep(Duration::from_millis(2));
    }
}

/// An app connected as TCP client to the returned peer, with the interactive terminal on.
fn connected() -> (App, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    app.settings.mode = "TCP Client".into();
    app.settings.remote_address = listener.local_addr().unwrap().to_string();
    app.workspace.raw_terminal_enabled = true;
    app.toggle_port();
    let (peer, _) = listener.accept().unwrap();
    pump(&mut app, |app| app.connected);
    (app, peer)
}

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/raw-zmodem-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn offered(app: &App) -> Option<Direction> {
    match app.transfer {
        Some(TransferState::Offered(direction)) => Some(direction),
        _ => None,
    }
}

/// Plays `rz`: announces itself like lrzsz, receives, then prints a prompt marker.
fn remote_rz(peer: &TcpStream, store: Store) -> thread::JoinHandle<Outcome> {
    let mut link = TcpLink(peer.try_clone().unwrap());
    thread::spawn(move || {
        link.write(b"rz waiting to receive.\r\n").unwrap();
        let outcome = receive_files(
            &mut link,
            &mut MemorySink::new(store),
            &[],
            Timing::default(),
        );
        link.write(b"DONE-RZ\r\n").unwrap();
        outcome
    })
}

/// Plays `sz` for the given files.
fn remote_sz(peer: &TcpStream, files: Files) -> thread::JoinHandle<Outcome> {
    let mut link = TcpLink(peer.try_clone().unwrap());
    thread::spawn(move || {
        let outcome = send_files(
            &mut link,
            &mut MemorySource::new(files),
            &[],
            true,
            Timing::default(),
        );
        link.write(b"DONE-SZ\r\n").unwrap();
        outcome
    })
}

/// Reads from the peer until `wanted` holds for everything read, or 5 seconds pass.
fn read_until(peer: &mut TcpStream, wanted: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    peer.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = vec![];
    let mut chunk = [0u8; 4096];
    while !wanted(&seen) && Instant::now() < deadline {
        if let Ok(count) = peer.read(&mut chunk) {
            seen.extend_from_slice(&chunk[..count]);
        }
    }
    seen
}

const MARKER: &str = "UNIQUE-TRANSFER-MARKER-PAYLOAD";

fn payload() -> Vec<u8> {
    let mut data = MARKER.as_bytes().to_vec();
    data.extend((0..200_000u32).map(|i| (i * 7 % 256) as u8));
    data.extend_from_slice(MARKER.as_bytes());
    data
}

#[test]
fn raw_zmodem_upload_over_tcp() {
    let (mut app, peer) = connected();
    let directory = scratch("upload");
    let path = directory.join("upload.bin");
    std::fs::write(&path, payload()).unwrap();
    let store = Store::default();
    let remote = remote_rz(&peer, store.clone());
    pump(&mut app, |app| offered(app) == Some(Direction::Upload));
    app.answer_transfer(Request::Upload(vec![path]));
    assert!(matches!(app.transfer, Some(TransferState::Active { .. })));
    pump(&mut app, |app| app.transfer.is_none());
    let outcome = remote.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(
        *store.lock().unwrap(),
        [("upload.bin".to_owned(), payload())]
    );
    assert_eq!(app.status, "已上傳 1 個檔案");
    pump(&mut app, |app| app.output.contains("DONE-RZ"));
    // The serial/TCP session reports the transfer through the diagnostics snapshot.
    let sessions = app.sessions_snapshot();
    let raw = &sessions[0];
    assert_eq!(raw["id"], app.workspace.raw.session.value());
    assert_eq!(raw["transfer"], serde_json::Value::Null);
    assert_eq!(raw["last_transfer"]["direction"], "Upload");
    assert_eq!(raw["last_transfer"]["result"], "Completed");
    assert_eq!(raw["last_transfer"]["done"], 1);
    assert_eq!(raw["last_transfer"]["bytes"], payload().len());
    assert!(!sessions.to_string().contains("upload.bin"));
    app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn raw_zmodem_download_over_tcp() {
    let (mut app, peer) = connected();
    let directory = scratch("download");
    let files: Files = vec![
        ("one.txt".into(), b"first file\r\n".to_vec()),
        ("two.bin".into(), payload()),
    ];
    let remote = remote_sz(&peer, files.clone());
    pump(&mut app, |app| offered(app) == Some(Direction::Download));
    app.answer_transfer(Request::Download(directory.clone()));
    pump(&mut app, |app| app.transfer.is_none());
    assert_eq!(remote.join().unwrap().ending, Ending::Completed);
    assert_eq!(app.status, "已下載 2 個檔案");
    for (name, content) in &files {
        assert_eq!(&std::fs::read(directory.join(name)).unwrap(), content);
    }
    assert_eq!(
        std::fs::read_dir(&directory).unwrap().count(),
        2,
        "no partial files"
    );
    pump(&mut app, |app| app.output.contains("DONE-SZ"));
    // The `rz\r` that sz prints in front of its header is not shown either.
    assert_eq!(app.output, "DONE-SZ\r\n");
    app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn raw_zmodem_bytes_stay_out_of_views() {
    let (mut app, peer) = connected();
    // Outside preview mode received and sent frames are also written to the log.
    app.preview = false;
    app.trace_enabled = true;
    let directory = scratch("views");
    let path = directory.join("views.bin");
    std::fs::write(&path, payload()).unwrap();
    let remote = remote_rz(&peer, Store::default());
    pump(&mut app, |app| offered(app) == Some(Direction::Upload));
    app.answer_transfer(Request::Upload(vec![path]));
    pump(&mut app, |app| app.transfer.is_none());
    let outcome = remote.join().unwrap();
    pump(&mut app, |app| app.output.contains("DONE-RZ"));
    // Only the two text lines are terminal data; everything else was the transfer.
    let text = (b"rz waiting to receive.\r\n".len() + b"DONE-RZ\r\n".len()) as u64;
    assert_eq!(app.output, "rz waiting to receive.\r\nDONE-RZ\r\n");
    assert_eq!(app.wave.history.end, text);
    assert_eq!(app.received, text + outcome.wire_out);
    assert_eq!(app.transmitted, outcome.wire_in);
    let session = app
        .workspace
        .manager
        .get(app.workspace.raw.session)
        .unwrap();
    assert_eq!(
        (session.received, session.sent),
        (app.received, app.transmitted)
    );
    let marker_hex = crate::codec::hex(&MARKER.as_bytes()[..16]);
    let log = serial_assistant_rust::layout::logs(1000).unwrap();
    for text in [&app.output, &app.trace, &log] {
        assert!(!text.contains(MARKER));
        assert!(!text.contains(&marker_hex));
        assert!(!text.contains("views.bin"));
    }
    assert!(log.contains("direction=Upload files=1"));
    app.preview = true;
    app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn raw_zmodem_disabled_without_terminal_mode() {
    let (mut app, mut peer) = connected();
    app.workspace.raw_terminal_enabled = false;
    // Let the worker see the cleared flag before data arrives.
    app.poll();
    thread::sleep(Duration::from_millis(30));
    peer.write_all(ZRINIT).unwrap();
    pump(&mut app, |app| app.received == ZRINIT.len() as u64);
    assert!(app.transfer.is_none());
    assert!(app.output.contains("B0100000023be50"));
    app.disconnect();
}

#[test]
fn raw_zmodem_rejected_while_sending() {
    let (mut app, mut peer) = connected();
    app.file_sending = true;
    peer.write_all(ZRINIT).unwrap();
    pump(&mut app, |app| app.error.is_some());
    assert!(app.transfer.is_none());
    assert_eq!(app.error.as_deref(), Some("正在發送，已拒絕檔案傳輸。"));
    let seen = read_until(&mut peer, |seen| seen.ends_with(&zmodem::ABORT));
    assert_eq!(seen, zmodem::ABORT, "the remote program is told to give up");
    // The refusal is not reported as a finished transfer.
    for _ in 0..20 {
        app.poll();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.status, "TCP Client 已連線");
    app.file_sending = false;
    app.disconnect();
}

/// Starts an upload towards a peer that never answers the ZFILE header.
fn stalled_upload(name: &str) -> (App, TcpStream, PathBuf) {
    let (mut app, mut peer) = connected();
    let directory = scratch(name);
    let path = directory.join("stalled.bin");
    std::fs::write(&path, payload()).unwrap();
    peer.write_all(ZRINIT).unwrap();
    pump(&mut app, |app| offered(app) == Some(Direction::Upload));
    app.answer_transfer(Request::Upload(vec![path]));
    assert!(matches!(app.transfer, Some(TransferState::Active { .. })));
    assert_eq!(
        app.sessions_snapshot()[0]["transfer"]["direction"],
        "Upload"
    );
    (app, peer, directory)
}

#[test]
fn raw_zmodem_blocks_send_during_transfer() {
    let (mut app, _peer, directory) = stalled_upload("blocks");
    assert!(!app.send("x", false));
    assert_eq!(
        app.error.as_deref(),
        Some("檔案傳輸中，請先等待完成或取消。")
    );
    app.error = None;
    app.start_schedule(false);
    assert!(app.schedule.is_none() && app.error.is_some());
    app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn raw_zmodem_cancel() {
    let (mut app, mut peer, directory) = stalled_upload("cancel");
    let started = Instant::now();
    app.cancel_transfer();
    pump(&mut app, |app| app.transfer.is_none());
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(app.status, "傳輸已取消");
    assert_eq!(
        app.sessions_snapshot()[0]["last_transfer"]["result"],
        "Cancelled"
    );
    let seen = read_until(&mut peer, |seen| seen.ends_with(&zmodem::ABORT));
    assert!(seen.ends_with(&zmodem::ABORT));
    // The connection is usable again.
    assert!(app.send("after", false));
    let echoed = read_until(&mut peer, |seen| seen.ends_with(b"after"));
    assert!(echoed.ends_with(b"after"));
    app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}

/// The cancel button of the status line, pressed with the pointer, stops a transfer.
#[test]
fn raw_zmodem_cancel_button_in_the_status_bar() {
    let (app, mut peer, directory) = stalled_upload("button");
    let mut screen = crate::ui_tests::Screen::with(app, egui::Context::default());
    assert!(screen.mentions("上傳"), "the progress line is shown");
    screen.click("取消", 0);
    pump(&mut screen.app, |app| app.transfer.is_none());
    assert_eq!(screen.app.status, "傳輸已取消");
    assert!(screen.shows("傳輸已取消") && !screen.shows("取消"));
    let seen = read_until(&mut peer, |seen| seen.ends_with(&zmodem::ABORT));
    assert!(seen.ends_with(&zmodem::ABORT));
    screen.app.disconnect();
    let _ = std::fs::remove_dir_all(directory);
}
