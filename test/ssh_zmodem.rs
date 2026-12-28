//! rz/sz through the real SSH worker against the loopback fixture server.
//! Both ends use this crate's engine; independent interoperability is test/zmodem_lrzsz.rs.
use serial_assistant_rust::{
    session::{Command, Event, Identity, Kind, Manager, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
    ssh_client::{self, Connection, Notice, Profile, TransferNotice},
    terminal::Terminal,
    zmodem_transfer::{Direction, Ending, FileResult, FileStatus},
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

// This file uses only the default server mode of the shared fixture.
#[allow(dead_code)]
#[path = "support/ssh.rs"]
mod ssh_fixture;
use ssh_fixture::{PASSWORD, Server, fixture};

/// A fresh directory below tmp/ for one test.
fn scratch(name: &str) -> PathBuf {
    static ID: AtomicUsize = AtomicUsize::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!(
            "ssh-zmodem-{name}-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// Deterministic bytes that cover every value, including the ones ZMODEM escapes.
fn content(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|index| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if index < 256 {
                index as u8
            } else {
                (state >> 8) as u8
            }
        })
        .collect()
}

#[derive(Default)]
struct Seen {
    ready: bool,
    /// Everything the terminal would be given.
    terminal: Vec<u8>,
    received: u64,
    sent: u64,
    counted: (u64, u64),
    offers: Vec<Direction>,
    progress: usize,
    finished: Vec<(Ending, Vec<FileResult>)>,
}
impl Seen {
    fn shows(&self, text: &str) -> bool {
        self.terminal
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    }
}

struct Client {
    manager: Manager,
    id: Identity,
    conn: Connection,
    seen: Seen,
    server: Server,
    task: tokio::task::JoinHandle<()>,
}
impl Client {
    async fn connect(name: &str) -> Self {
        let (port, server, task) = fixture().await;
        let mut manager = Manager::default();
        let id = manager.create(Kind::Ssh).unwrap();
        let id = manager.connect(id.session).unwrap();
        let conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            Profile {
                host: "127.0.0.1".into(),
                port,
                user: "tester".into(),
                ..Default::default()
            },
            id,
            manager.get(id.session).unwrap().cancellation(),
            scratch(name).join("known_hosts"),
        );
        let mut client = Self {
            manager,
            id,
            conn,
            seen: Seen::default(),
            server,
            task,
        };
        client.until("login", |seen| seen.ready).await;
        client
    }
    fn handle(&mut self, notice: Notice) {
        match notice {
            Notice::Prompt {
                identity,
                kind,
                reply,
                ..
            } => {
                let ticket = self
                    .manager
                    .issue_prompt(identity, kind, Instant::now())
                    .unwrap();
                let answer = if kind == PromptKind::HostTrust {
                    Answer::Trust(Trust::Once)
                } else {
                    Answer::Credentials(Secret::new(PASSWORD.into()))
                };
                let answer = self
                    .manager
                    .answer_prompt(ticket, answer, Instant::now())
                    .unwrap();
                reply.send(answer).unwrap();
            }
            Notice::Event(envelope) => {
                match &envelope.event {
                    Event::State(State::Ready) => self.seen.ready = true,
                    Event::Received(data) => {
                        self.seen.received += data.len() as u64;
                        self.seen.terminal.extend_from_slice(data);
                    }
                    Event::Sent(count) => self.seen.sent += *count as u64,
                    Event::Counted { received, sent } => {
                        self.seen.counted.0 += received;
                        self.seen.counted.1 += sent;
                    }
                    _ => {}
                }
                self.manager.apply(envelope).unwrap();
            }
            Notice::Transfer { identity, notice } => {
                assert_eq!(identity, self.id);
                match notice {
                    TransferNotice::Offer(direction) => self.seen.offers.push(direction),
                    TransferNotice::Progress(_) => self.seen.progress += 1,
                    TransferNotice::Finished { ending, files } => {
                        self.seen.finished.push((ending, files))
                    }
                }
            }
            Notice::Error { message, .. } => panic!("SSH failed: {message}"),
        }
    }
    /// Processes notices until `done` holds; fails after 20 seconds.
    async fn until(&mut self, what: &str, done: impl Fn(&Seen) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(&self.seen) {
            let notice = tokio::time::timeout_at(deadline, self.conn.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .expect("worker ended");
            self.handle(notice);
        }
    }
    async fn send(&self, command: Command) {
        self.conn.commands.send(command).await.unwrap();
    }
    async fn type_line(&self, text: &str) {
        self.send(Command::TerminalInput(text.as_bytes().to_vec()))
            .await;
    }
    async fn close(mut self) {
        self.manager.close(self.id.session).unwrap();
        drop(self.conn);
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

fn names(files: &[FileResult]) -> Vec<(&str, u64, &FileStatus)> {
    files
        .iter()
        .map(|file| (file.name.as_str(), file.bytes, &file.status))
        .collect()
}

/// Uploads two files through `rz` and waits until the shell is back.
async fn upload(name: &str) -> (Client, Vec<(String, Vec<u8>)>) {
    let directory = scratch(name);
    let files = vec![
        ("small.bin".to_owned(), content(700, 3)),
        ("large.bin".to_owned(), content(300 * 1024, 7)),
    ];
    let paths: Vec<_> = files
        .iter()
        .map(|(file, bytes)| {
            let path = directory.join(file);
            std::fs::write(&path, bytes).unwrap();
            path
        })
        .collect();
    let mut client = Client::connect(name).await;
    client.type_line("rz\r").await;
    client
        .until("upload offer", |seen| !seen.offers.is_empty())
        .await;
    assert_eq!(client.seen.offers, [Direction::Upload]);
    client.send(Command::Upload(paths)).await;
    client
        .until("upload result", |seen| !seen.finished.is_empty())
        .await;
    client
        .until("shell prompt", |seen| seen.shows("DONE-RZ"))
        .await;
    let _ = std::fs::remove_dir_all(directory);
    (client, files)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_upload() {
    let (client, files) = upload("upload").await;
    let (ending, results) = &client.seen.finished[0];
    assert_eq!(*ending, Ending::Completed);
    assert_eq!(
        names(results),
        [
            ("small.bin", 700, &FileStatus::Done),
            ("large.bin", 300 * 1024, &FileStatus::Done)
        ]
    );
    assert_eq!(*client.server.zmodem.received.lock().unwrap(), files);
    assert!(client.seen.progress > 0, "progress was reported");
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_download() {
    let directory = scratch("download");
    let files = vec![
        ("first.txt".to_owned(), b"hello\r\n".to_vec()),
        ("second.bin".to_owned(), content(200 * 1024, 11)),
    ];
    let mut client = Client::connect("download").await;
    *client.server.zmodem.offered.lock().unwrap() = files.clone();
    client.type_line("sz\r").await;
    client
        .until("download offer", |seen| !seen.offers.is_empty())
        .await;
    assert_eq!(client.seen.offers, [Direction::Download]);
    client.send(Command::Download(directory.clone())).await;
    client
        .until("download result", |seen| !seen.finished.is_empty())
        .await;
    assert_eq!(client.seen.finished[0].0, Ending::Completed);
    client
        .until("shell prompt", |seen| seen.shows("DONE-SZ"))
        .await;
    let mut stored: Vec<_> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    stored.sort();
    assert_eq!(
        stored,
        ["first.txt", "second.bin"],
        "no partial files remain"
    );
    for (name, bytes) in &files {
        assert_eq!(&std::fs::read(directory.join(name)).unwrap(), bytes);
    }
    client.close().await;
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_terminal_is_clean() {
    let (client, _) = upload("clean").await;
    assert!(
        !client.seen.terminal.contains(&0x18),
        "no ZDLE or CAN byte reaches the terminal"
    );
    let mut terminal = Terminal::default();
    for chunk in client.seen.terminal.chunks(8192) {
        terminal.process(chunk).unwrap();
    }
    let screen = terminal.screen().contents();
    assert!(screen.contains("rz waiting to receive."), "{screen}");
    assert!(screen.contains("DONE-RZ"), "{screen}");
    for header in ["**", "B01", "B00", "B09", "B08"] {
        assert!(!screen.contains(header), "{header} leaked into: {screen}");
    }
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_counts_once() {
    let (client, files) = upload("counts").await;
    let payload: u64 = files.iter().map(|(_, bytes)| bytes.len() as u64).sum();
    let session = client.manager.get(client.id.session).unwrap();
    // Terminal traffic and transfer traffic are separate, and each is counted once.
    assert_eq!(
        session.received,
        client.seen.received + client.seen.counted.0
    );
    assert_eq!(session.sent, client.seen.sent + client.seen.counted.1);
    assert_eq!(
        client.seen.sent, 3,
        "only the typed `rz` line is terminal input"
    );
    assert!(client.seen.counted.0 > 0);
    assert!(
        client.seen.counted.1 >= payload && client.seen.counted.1 < payload * 11 / 10 + 4096,
        "{} wire bytes for {payload} file bytes",
        client.seen.counted.1
    );
    client.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_cancel_offer_and_transfer() {
    // Declining the offer returns the shell.
    let mut client = Client::connect("cancel-offer").await;
    client.type_line("rz\r").await;
    client.until("offer", |seen| !seen.offers.is_empty()).await;
    client.send(Command::CancelTransfer).await;
    client
        .until("decline", |seen| !seen.finished.is_empty())
        .await;
    assert_eq!(client.seen.finished[0], (Ending::Cancelled, vec![]));
    client
        .until("shell prompt", |seen| seen.shows("DONE-RZ"))
        .await;
    client.type_line("still-alive").await;
    client.until("echo", |seen| seen.shows("still-alive")).await;
    assert!(client.server.zmodem.received.lock().unwrap().is_empty());
    client.close().await;

    // Cancelling a running download stops quickly and leaves nothing behind.
    let directory = scratch("cancel-transfer");
    let mut client = Client::connect("cancel-transfer").await;
    *client.server.zmodem.offered.lock().unwrap() =
        vec![("huge.bin".to_owned(), content(24 * 1024 * 1024, 5))];
    client.type_line("sz\r").await;
    client.until("offer", |seen| !seen.offers.is_empty()).await;
    client.send(Command::Download(directory.clone())).await;
    client.until("progress", |seen| seen.progress > 0).await;
    let started = Instant::now();
    client.send(Command::CancelTransfer).await;
    client
        .until("cancel", |seen| !seen.finished.is_empty())
        .await;
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(client.seen.finished[0].0, Ending::Cancelled);
    client
        .until("shell prompt", |seen| seen.shows("DONE-SZ"))
        .await;
    assert_eq!(
        std::fs::read_dir(&directory).unwrap().count(),
        0,
        "the partial file is removed"
    );
    client.type_line("still-alive").await;
    client.until("echo", |seen| seen.shows("still-alive")).await;
    client.close().await;
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_zmodem_ignores_input_during_transfer() {
    let directory = scratch("input");
    let file = ("data.bin".to_owned(), content(2 * 1024 * 1024, 9));
    let mut client = Client::connect("input").await;
    *client.server.zmodem.offered.lock().unwrap() = vec![file.clone()];
    client.type_line("sz\r").await;
    client.until("offer", |seen| !seen.offers.is_empty()).await;
    // Typed while the offer is open and while the transfer runs: all dropped.
    client.type_line("typed-during-offer").await;
    client.send(Command::Download(directory.clone())).await;
    for _ in 0..20 {
        client.type_line("typed-during-transfer\r").await;
    }
    client
        .until("result", |seen| !seen.finished.is_empty())
        .await;
    assert_eq!(client.seen.finished[0].0, Ending::Completed);
    client
        .until("shell prompt", |seen| seen.shows("DONE-SZ"))
        .await;
    assert_eq!(std::fs::read(directory.join(&file.0)).unwrap(), file.1);
    assert!(!client.seen.shows("typed-during"));
    assert_eq!(
        client.seen.sent, 3,
        "only the `sz` line was written as input"
    );
    client.close().await;
    let _ = std::fs::remove_dir_all(directory);
}
