//! rz/sz through the real SSH worker against a real OpenSSH server, a real PTY
//! and GNU lrzsz. Run only by an isolated loopback fixture (test/openssh-interop.sh),
//! never against user hosts.
use serial_assistant_rust::{
    session::{Command, Event, Identity, Kind, Manager, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
    ssh_client::{self, Connection, Notice, Profile, TransferNotice},
    terminal::Terminal,
    zmodem_transfer::{Direction, Ending, FileResult, FileStatus},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

fn variable(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("Missing fixture variable {key}"))
}

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!("openssh-lrzsz-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// Deterministic bytes covering every value, including those ZMODEM escapes.
fn content(length: usize, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    (0..length)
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
    /// Everything the terminal was given.
    terminal: Vec<u8>,
    offers: Vec<Direction>,
    progress: usize,
    finished: Vec<(Ending, Vec<FileResult>)>,
    counted: (u64, u64),
    exit: Option<u32>,
}
impl Seen {
    fn shows(&self, text: &str) -> bool {
        self.terminal
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    }
    /// Like `shows`, but only looks at the newest output. Waiting loops use this:
    /// searching everything again after every chunk is quadratic in the output size.
    fn tail_shows(&self, text: &str) -> bool {
        let tail = &self.terminal[self.terminal.len().saturating_sub(16 * 1024)..];
        tail.windows(text.len())
            .any(|window| window == text.as_bytes())
    }
}

struct Client {
    manager: Manager,
    id: Identity,
    conn: Connection,
    seen: Seen,
    /// The same screen model the app draws; its query replies go back to the server.
    terminal: Terminal,
    /// Number of readiness probes typed so far.
    probes: u32,
}
impl Client {
    async fn connect() -> Self {
        let host = variable("TTY_RS_OPENSSH_HOST");
        assert_eq!(host, "127.0.0.1", "fixture must be loopback");
        let profile = Profile {
            name: "OpenSSH lrzsz interop".into(),
            host,
            port: variable("TTY_RS_OPENSSH_PORT").parse().unwrap(),
            user: variable("TTY_RS_OPENSSH_USER"),
            key_path: variable("TTY_RS_OPENSSH_KEY"),
        };
        let mut manager = Manager::default();
        let id = manager.create(Kind::Ssh).unwrap();
        let id = manager.connect(id.session).unwrap();
        let conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            profile,
            id,
            manager.get(id.session).unwrap().cancellation(),
            PathBuf::from(variable("TTY_RS_OPENSSH_KNOWN_HOSTS")),
        );
        let mut client = Self {
            manager,
            id,
            conn,
            seen: Seen::default(),
            terminal: Terminal::default(),
            probes: 0,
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
                    // The fixture key has no passphrase.
                    Answer::Credentials(Secret::new(String::new()))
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
                        self.seen.terminal.extend_from_slice(data);
                        for reply in self.terminal.process(data).unwrap() {
                            let _ = self.conn.commands.try_send(Command::TerminalInput(reply));
                        }
                    }
                    Event::Counted { received, sent } => {
                        self.seen.counted.0 += received;
                        self.seen.counted.1 += sent;
                    }
                    Event::Exit(code) => self.seen.exit = Some(*code),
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
    /// Processes notices until `done` holds; fails after 60 seconds.
    async fn until(&mut self, what: &str, done: impl Fn(&Seen) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while !done(&self.seen) {
            let notice = tokio::time::timeout_at(deadline, self.conn.events.recv())
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "timed out waiting for {what}; terminal tail: {:?}",
                        String::from_utf8_lossy(
                            &self.seen.terminal[self.seen.terminal.len().saturating_sub(400)..]
                        )
                    )
                })
                .expect("worker ended");
            self.handle(notice);
        }
    }
    /// Keeps handling notices for `time`, as the app does every frame. A plain
    /// sleep would hold back the terminal's replies to the program's queries.
    async fn pump(&mut self, time: Duration) {
        let deadline = tokio::time::Instant::now() + time;
        while let Ok(notice) = tokio::time::timeout_at(deadline, self.conn.events.recv()).await {
            self.handle(notice.expect("worker ended"));
        }
    }
    async fn send(&self, command: Command) {
        self.conn.commands.send(command).await.unwrap();
    }
    async fn type_line(&self, text: &str) {
        self.send(Command::TerminalInput(text.as_bytes().to_vec()))
            .await;
    }
    /// Waits until the shell reads what is typed. rz, sz and full-screen programs
    /// discard pending terminal input when they exit, and that can be a moment
    /// after the transfer was reported as finished: a command typed in between
    /// is lost. A probe that is lost costs nothing and is typed again.
    async fn ready(&mut self) {
        for _ in 0..60 {
            self.probes += 1;
            // Ctrl-U drops what is left of an earlier probe; the quotes keep the
            // echo of the typed line from looking like its output.
            self.type_line(&format!("\x15echo SY\"\"NC-{}\r", self.probes))
                .await;
            let expected = format!("SYNC-{}\r", self.probes);
            let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
            while !self.seen.tail_shows(&expected) {
                match tokio::time::timeout_at(deadline, self.conn.events.recv()).await {
                    Ok(notice) => self.handle(notice.expect("worker ended")),
                    Err(_) => break,
                }
            }
            if self.seen.tail_shows(&expected) {
                return;
            }
        }
        panic!(
            "the shell never answered; terminal tail: {:?}",
            String::from_utf8_lossy(
                &self.seen.terminal[self.seen.terminal.len().saturating_sub(400)..]
            )
        );
    }
    /// Runs a shell command that prints `label-<a+b>`; the typed line itself only
    /// contains the unevaluated arithmetic, so the echo cannot satisfy the wait.
    async fn shell(&mut self, command: &str, label: &str, a: u32, b: u32) {
        self.ready().await;
        let separator = if command.is_empty() { "" } else { "; " };
        self.type_line(&format!("{command}{separator}echo {label}-$(({a}+{b}))\r"))
            .await;
        let expected = format!("{label}-{}", a + b);
        self.until(label, |seen| seen.tail_shows(&expected)).await;
    }
    async fn offer(&mut self, command: &str, count: usize, direction: Direction) {
        self.type_line(command).await;
        self.until("transfer offer", |seen| seen.offers.len() == count)
            .await;
        assert_eq!(self.seen.offers[count - 1], direction);
    }
    async fn finished(&mut self, count: usize) -> (Ending, Vec<FileResult>) {
        self.until("transfer result", |seen| seen.finished.len() == count)
            .await;
        self.seen.finished[count - 1].clone()
    }
}

fn statuses(files: &[FileResult]) -> Vec<(&str, &FileStatus)> {
    files
        .iter()
        .map(|file| (file.name.as_str(), &file.status))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the isolated OpenSSH fixture with lrzsz (test/openssh-interop.sh)"]
async fn openssh_lrzsz_upload_download_skip_and_cancel_over_a_real_pty() {
    let remote = variable("TTY_RS_LRZSZ_REMOTE_DIR");
    // Where rz/sz live on the server when they are not on its PATH.
    let path = std::env::var("TTY_RS_LRZSZ_REMOTE_BIN")
        .map(|bin| format!("export PATH={bin}:$PATH; "))
        .unwrap_or_default();
    let local = scratch("source");
    let files = [
        ("small.bin", content(700, 3)),
        ("large.bin", content(1024 * 1024, 7)),
    ];
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, bytes)| {
            let path = local.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        })
        .collect();

    let mut client = Client::connect().await;
    client
        // The fixture's own folder: start without files of an earlier run.
        .shell(
            &format!("{path}cd {remote} && rm -f small.bin large.bin big.bin"),
            "READY",
            20,
            1,
        )
        .await;

    // 1. Upload two files to GNU rz.
    client.offer("rz\r", 1, Direction::Upload).await;
    client.send(Command::Upload(paths.clone())).await;
    let (ending, results) = client.finished(1).await;
    assert_eq!(ending, Ending::Completed);
    assert_eq!(
        statuses(&results),
        [
            ("small.bin", &FileStatus::Done),
            ("large.bin", &FileStatus::Done)
        ]
    );
    client.shell("", "UPLOADED", 1, 1).await;

    // 2. Download them again with GNU sz: what comes back must equal what was sent.
    let back = scratch("back");
    client
        .offer("sz small.bin large.bin\r", 2, Direction::Download)
        .await;
    client.send(Command::Download(back.clone())).await;
    let (ending, results) = client.finished(2).await;
    assert_eq!(ending, Ending::Completed);
    assert_eq!(results.len(), 2);
    for (name, bytes) in &files {
        assert!(
            &std::fs::read(back.join(name)).unwrap() == bytes,
            "{name} changed on the round trip"
        );
    }
    assert_eq!(
        std::fs::read_dir(&back).unwrap().count(),
        2,
        "no partial files"
    );
    client.shell("", "DOWNLOADED", 2, 2).await;

    // Downloading a name that exists locally keeps both files.
    client.offer("sz small.bin\r", 3, Direction::Download).await;
    client.send(Command::Download(back.clone())).await;
    let (ending, _) = client.finished(3).await;
    assert_eq!(ending, Ending::Completed);
    for name in ["small.bin", "small (1).bin"] {
        assert!(
            std::fs::read(back.join(name)).unwrap() == files[0].1,
            "{name}"
        );
    }
    client.shell("", "RENAMED", 2, 3).await;

    // 3. rz keeps a file it already has: that is reported as skipped, not as uploaded.
    client.offer("rz\r", 4, Direction::Upload).await;
    client.send(Command::Upload(vec![paths[0].clone()])).await;
    let (ending, results) = client.finished(4).await;
    assert_eq!(ending, Ending::Completed);
    assert_eq!(statuses(&results), [("small.bin", &FileStatus::Skipped)]);
    client.shell("", "SKIPPED", 3, 3).await;

    // 4. Declining an offer gives the shell back.
    client.offer("rz\r", 5, Direction::Upload).await;
    client.send(Command::CancelTransfer).await;
    let (ending, _) = client.finished(5).await;
    assert_eq!(ending, Ending::Cancelled);
    client.shell("", "DECLINED", 4, 4).await;

    // 5. Cancelling a running download of a 120 MB file stops it and leaves no partial file.
    client
        .shell("head -c 120000000 /dev/urandom > big.bin", "BIG", 5, 5)
        .await;
    let partial = scratch("partial");
    client.offer("sz big.bin\r", 6, Direction::Download).await;
    let before = client.seen.progress;
    let shown = client.seen.terminal.len();
    client.send(Command::Download(partial.clone())).await;
    client
        .until("download progress", |seen| seen.progress > before + 2)
        .await;
    let started = Instant::now();
    client.send(Command::CancelTransfer).await;
    let (ending, _) = client.finished(6).await;
    assert_eq!(ending, Ending::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        std::fs::read_dir(&partial).unwrap().count(),
        0,
        "the partial file is removed"
    );
    client.shell("", "CANCELLED", 6, 6).await;
    // sz had megabytes on the way when it was stopped: none of that is terminal
    // output. Only the shell's prompt and the command typed above may appear.
    let after = &client.seen.terminal[shown..];
    assert!(
        after.len() < 64 * 1024 && !after.contains(&0x18),
        "{} bytes reached the terminal after the cancel",
        after.len()
    );

    // Protocol headers never reached the terminal, and transfer bytes were counted.
    let text = String::from_utf8_lossy(&client.seen.terminal).into_owned();
    for header in ["B0100000023be50", "B00000000000000", "B0900000000a87c"] {
        assert!(!text.contains(header), "{header} reached the terminal");
    }
    assert!(client.seen.counted.0 > 1024 * 1024 && client.seen.counted.1 > 1024 * 1024);
    // The SSH worker logs nothing about the files it moved.
    let log = serial_assistant_rust::layout::logs(1000).unwrap();
    for name in ["small.bin", "large.bin", "big.bin"] {
        assert!(!log.contains(name), "{name} is in the log");
    }

    client.type_line("exit 23\r").await;
    client.until("exit", |seen| seen.exit.is_some()).await;
    assert_eq!(client.seen.exit, Some(23));
    for directory in [local, back, partial] {
        let _ = std::fs::remove_dir_all(directory);
    }
}

/// A file larger than 100 MB, down with GNU sz and up again with GNU rz; the
/// server itself compares the two copies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the isolated OpenSSH fixture with lrzsz (test/openssh-interop.sh)"]
async fn openssh_lrzsz_large_file_round_trip() {
    const SIZE: u64 = 120_000_000;
    let remote = variable("TTY_RS_LRZSZ_REMOTE_DIR");
    let path = std::env::var("TTY_RS_LRZSZ_REMOTE_BIN")
        .map(|bin| format!("export PATH={bin}:$PATH; "))
        .unwrap_or_default();
    let local = scratch("large");
    let mut client = Client::connect().await;
    client
        .shell(
            &format!(
                "{path}cd {remote} && rm -f huge.bin huge-copy.bin && head -c {SIZE} /dev/urandom > huge.bin"
            ),
            "READY",
            20,
            1,
        )
        .await;

    let started = Instant::now();
    client.offer("sz huge.bin\r", 1, Direction::Download).await;
    client.send(Command::Download(local.clone())).await;
    let (ending, results) = client.finished(1).await;
    assert_eq!(ending, Ending::Completed);
    assert_eq!(results[0].bytes, SIZE);
    assert_eq!(
        std::fs::metadata(local.join("huge.bin")).unwrap().len(),
        SIZE
    );
    let down = started.elapsed();
    client.shell("", "DOWN", 1, 1).await;

    // Under another name, so rz stores it next to the original.
    std::fs::rename(local.join("huge.bin"), local.join("huge-copy.bin")).unwrap();
    let started = Instant::now();
    client.offer("rz\r", 2, Direction::Upload).await;
    client
        .send(Command::Upload(vec![local.join("huge-copy.bin")]))
        .await;
    let (ending, results) = client.finished(2).await;
    assert_eq!(ending, Ending::Completed);
    assert_eq!(statuses(&results), [("huge-copy.bin", &FileStatus::Done)]);
    let up = started.elapsed();
    let rate = |time: Duration| SIZE as f64 / time.as_secs_f64() / 1_048_576.0;
    println!(
        "large file: {SIZE} bytes down in {down:?} ({:.1} MiB/s), up in {up:?} ({:.1} MiB/s)",
        rate(down),
        rate(up)
    );
    client
        .shell(
            "cmp huge.bin huge-copy.bin && echo IDENTICAL; rm -f huge.bin huge-copy.bin",
            "COMPARED",
            3,
            3,
        )
        .await;
    assert!(
        client.seen.tail_shows("IDENTICAL\r"),
        "the server found a difference between the two copies"
    );
    client.type_line("exit 0\r").await;
    client.until("exit", |seen| seen.exit.is_some()).await;
    let _ = std::fs::remove_dir_all(local);
}

/// Typing latency, bulk output and full-screen programs on a real PTY. Measured
/// numbers are printed (run with --nocapture) so a run leaves evidence behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the isolated OpenSSH fixture (test/openssh-interop.sh)"]
async fn openssh_terminal_echo_bulk_output_and_full_screen_programs() {
    let remote = variable("TTY_RS_LRZSZ_REMOTE_DIR");
    let mut client = Client::connect().await;
    client.shell(&format!("cd {remote}"), "READY", 20, 1).await;

    // 1. Echo round trip of single keystrokes.
    let mut delays = vec![];
    for _ in 0..40 {
        let before = client.seen.terminal.len();
        let typed = Instant::now();
        client.type_line("x").await;
        client
            .until("echo", |seen| seen.terminal.len() > before)
            .await;
        delays.push(typed.elapsed());
    }
    delays.sort();
    let (median, slowest) = (delays[delays.len() / 2], delays[delays.len() - 1]);
    println!("echo round trip: median {median:?}, slowest {slowest:?}");
    assert!(median < Duration::from_millis(50), "median echo {median:?}");
    // Discard the typed characters: Ctrl-U clears the line.
    client.type_line("\x15").await;

    // 2. About 5 MB of text arrives completely and the shell answers right after.
    let before = client.seen.terminal.len();
    let started = Instant::now();
    client
        .shell(
            "head -c 5000000 /dev/zero | tr '\\0' a | fold -w 100",
            "FLOOD",
            7,
            7,
        )
        .await;
    let (bytes, elapsed) = (client.seen.terminal.len() - before, started.elapsed());
    let rate = bytes as f64 / elapsed.as_secs_f64() / 1_048_576.0;
    println!("bulk output: {bytes} bytes in {elapsed:?} ({rate:.1} MiB/s)");
    assert!(bytes > 5_000_000, "only {bytes} bytes arrived");
    assert!(rate > 1.0, "{rate:.2} MiB/s");
    let typed = Instant::now();
    client.shell("", "AFTER", 8, 8).await;
    assert!(typed.elapsed() < Duration::from_secs(1));

    // 3. Window size reaches the PTY.
    client
        .send(Command::Resize {
            rows: 30,
            columns: 100,
        })
        .await;
    client.terminal.resize(30, 100).unwrap();
    client.shell("stty size", "SIZE", 9, 9).await;
    assert!(client.seen.shows("30 100"), "PTY size was not applied");

    // 4. A full-screen editor: alternate screen, cursor keys, insert, save and quit.
    client
        .shell("command -v vi >/dev/null && echo HAVE-VI", "PROBE", 10, 10)
        .await;
    if client.seen.shows("HAVE-VI\r") {
        client.type_line("rm -f note.txt; vi note.txt\r").await;
        client
            .until("editor screen", |seen| seen.shows("note.txt"))
            .await;
        client.pump(Duration::from_millis(400)).await;
        client.type_line("ifirst line\x1bosecond\x1b").await;
        client.pump(Duration::from_millis(200)).await;
        // Up, to the end of the line, append: the arrow key uses the mode vi selected.
        let up = client.terminal.key(
            serial_assistant_rust::terminal::Key::Up,
            false,
            false,
            false,
        );
        client.send(Command::TerminalInput(up)).await;
        client.type_line("A edited\x1b").await;
        client.pump(Duration::from_millis(200)).await;
        client.type_line(":wq\r").await;
        client.pump(Duration::from_millis(300)).await;
        client.shell("cat note.txt", "EDITED", 11, 11).await;
        assert!(
            client.seen.shows("first line edited\r\nsecond\r\n"),
            "the editor did not save what was typed"
        );
        assert!(!client.terminal.screen().alternate_screen());
        println!("full-screen editor: vi edited and saved a file");
    } else {
        println!("full-screen editor: vi is not installed on the fixture; not checked");
    }

    // 5. An interactive program that redraws the screen, then quits on a key.
    client
        .shell(
            "command -v top >/dev/null && echo HAVE-TOP",
            "PROBE2",
            12,
            12,
        )
        .await;
    if client.seen.shows("HAVE-TOP\r") {
        client.type_line("top\r").await;
        client
            .until("top screen", |seen| seen.shows("load average"))
            .await;
        client.pump(Duration::from_millis(300)).await;
        assert!(client.terminal.screen().contents().contains("load average"));
        client.type_line("q").await;
        // top discards pending input while it restores the terminal.
        client.pump(Duration::from_millis(400)).await;
        client.shell("", "QUIT", 13, 13).await;
        println!("interactive program: top drew its screen and quit on q");
    } else {
        println!("interactive program: top is not installed on the fixture; not checked");
    }

    client.type_line("exit 0\r").await;
    client.until("exit", |seen| seen.exit.is_some()).await;
    assert_eq!(client.seen.exit, Some(0));
}
