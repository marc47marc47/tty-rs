//! Interoperability with the real lrzsz `sz`/`rz` programs.
//! Ignored by default: run on a machine that has lrzsz installed with
//! `cargo test --locked --features webview --test zmodem_lrzsz -- --ignored --nocapture`.
//! Where lrzsz is not on PATH, set `TTY_RS_LRZSZ_SZ` and `TTY_RS_LRZSZ_RZ` to the
//! command lines that start them (see `lrzsz` below).
//! Passing the engine-to-engine tests is not a substitute for this.
use serial_assistant_rust::{
    zmodem_files::{DiskSink, DiskSource},
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Ending, FileStatus, Link, Progress, Timing},
};
use std::{path::PathBuf, thread, time::Duration};

#[path = "support/child.rs"]
mod child;
use child::ChildLink;

/// Starts lrzsz's `sz` or `rz`. `TTY_RS_LRZSZ_SZ` / `TTY_RS_LRZSZ_RZ` may hold a
/// whole command line for machines where lrzsz is not on PATH, for example
/// `wsl.exe -d DISTRO -e /path/to/sz` on Windows.
fn lrzsz(name: &str, arguments: &[&str], directory: &std::path::Path) -> Traced<ChildLink> {
    let (program, mut words) = command_line(name);
    words.extend(arguments.iter().map(|argument| argument.to_string()));
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    Traced::new(ChildLink::spawn(&program, &words, directory))
}

/// Program and leading arguments that start lrzsz's `name`.
fn command_line(name: &str) -> (String, Vec<String>) {
    let line = std::env::var(format!("TTY_RS_LRZSZ_{}", name.to_uppercase()))
        .unwrap_or_else(|_| name.to_owned());
    let mut words = line.split_whitespace().map(str::to_owned);
    let program = words
        .next()
        .unwrap_or_else(|| panic!("empty command for {name}"));
    (program, words.collect())
}

/// Runs two programs with each one's output as the other's input, like a serial
/// line, and returns their exit codes once both have ended.
fn pair(
    mut first: std::process::Command,
    mut second: std::process::Command,
) -> (Option<i32>, Option<i32>) {
    use std::process::Stdio;
    let mut first = first
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot start the first program: {e}"));
    let mut second = second
        .stdin(Stdio::from(first.stdout.take().unwrap()))
        .stdout(Stdio::from(first.stdin.take().unwrap()))
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("cannot start the second program: {e}"));
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut in_time = true;
    while first.try_wait().unwrap().is_none() || second.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            in_time = false;
            let _ = first.kill();
            let _ = second.kill();
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let codes = (first.wait().unwrap().code(), second.wait().unwrap().code());
    assert!(in_time, "the programs did not finish");
    codes
}

fn lrzsz_command(
    name: &str,
    arguments: &[&str],
    directory: &std::path::Path,
) -> std::process::Command {
    let (program, words) = command_line(name);
    let mut command = std::process::Command::new(program);
    command.args(words).args(arguments).current_dir(directory);
    command
}

fn builtin_command(arguments: &[&str], directory: &std::path::Path) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_rzsz"));
    command.args(arguments).current_dir(directory);
    command
}

/// With `TTY_RS_LRZSZ_TRACE=1` every read and write is printed with its time,
/// which shows where a slow or failing exchange with lrzsz is waiting.
struct Traced<L: Link> {
    inner: L,
    started: std::time::Instant,
    enabled: bool,
}
impl<L: Link> Traced<L> {
    fn new(inner: L) -> Self {
        Self {
            inner,
            started: std::time::Instant::now(),
            enabled: std::env::var_os("TTY_RS_LRZSZ_TRACE").is_some(),
        }
    }
    fn show(&self, direction: &str, data: &[u8]) {
        if self.enabled && !data.is_empty() {
            let head: String = data
                .iter()
                .take(28)
                .map(|byte| match byte {
                    0x20..=0x7e => (*byte as char).to_string(),
                    other => format!("<{other:02x}>"),
                })
                .collect();
            eprintln!(
                "[{:>6} ms] {direction} {:>5} B  {head}",
                self.started.elapsed().as_millis(),
                data.len()
            );
        }
    }
}
impl<L: Link> Link for Traced<L> {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
        let count = self.inner.read(buf, timeout)?;
        self.show("<-", &buf[..count]);
        Ok(count)
    }
    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.show("->", data);
        self.inner.write(data)
    }
    fn cancelled(&self) -> bool {
        self.inner.cancelled()
    }
    fn progress(&mut self, progress: &Progress) {
        self.inner.progress(progress);
    }
}

/// Removes a scratch folder. A child that was just stopped (through wsl.exe in
/// particular) can keep a file open for a moment, so this retries and then gives
/// up quietly: the folder is below tmp/.
fn cleanup(root: &std::path::Path) {
    for _ in 0..30 {
        if std::fs::remove_dir_all(root).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!("zmodem-lrzsz-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}
fn noise(length: usize, mut seed: u64) -> Vec<u8> {
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect()
}
fn samples() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("one.bin", noise(1, 3)),
        ("medium.bin", noise(70_000, 5)),
        ("large.bin", noise(3 * 1024 * 1024, 9)),
    ]
}

#[test]
#[ignore = "needs lrzsz (sz) on PATH"]
fn lrzsz_sz_to_receive_files() {
    let root = scratch("sz");
    let (from, to) = (root.join("from"), root.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    for (name, content) in samples() {
        std::fs::write(from.join(name), &content).unwrap();
        let mut link = lrzsz("sz", &["--binary", name], &from);
        let mut sink = DiskSink::new(to.clone());
        let outcome = receive_files(&mut link, &mut sink, &[], Timing::default());
        assert_eq!(outcome.ending, Ending::Completed, "{name}");
        assert_eq!(outcome.files.len(), 1, "{name}");
        assert_eq!(outcome.files[0].status, FileStatus::Done, "{name}");
        assert_eq!(sink.saved(), [to.join(name)]);
        assert!(std::fs::read(to.join(name)).unwrap() == content, "{name}");
    }
    cleanup(&root);
}

#[test]
#[ignore = "needs lrzsz (rz) on PATH"]
fn lrzsz_send_files_to_rz() {
    let root = scratch("rz");
    let (from, to) = (root.join("from"), root.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let files = samples();
    let mut paths = vec![];
    for (name, content) in &files {
        std::fs::write(from.join(name), content).unwrap();
        paths.push(from.join(name));
    }
    {
        // rz announces itself with ZRINIT; nothing is sent first.
        let mut link = lrzsz("rz", &["--binary"], &to);
        let mut source = DiskSource::new(paths);
        let outcome = send_files(&mut link, &mut source, &[], false, Timing::default());
        assert_eq!(outcome.ending, Ending::Completed);
        assert_eq!(outcome.files.len(), files.len());
        for result in &outcome.files {
            assert_eq!(result.status, FileStatus::Done, "{}", result.name);
        }
        // Give rz a moment to close its files before they are compared.
        thread::sleep(Duration::from_millis(500));
    }
    for (name, content) in &files {
        assert!(&std::fs::read(to.join(name)).unwrap() == content, "{name}");
    }
    cleanup(&root);
}

/// The built-in `rz` program receiving from GNU `sz`, process to process.
#[test]
#[ignore = "needs lrzsz (sz) on PATH"]
fn lrzsz_sz_to_builtin_rz() {
    let root = scratch("sz-builtin");
    let (from, to) = (root.join("from"), root.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let files = samples();
    let mut arguments = vec!["--binary"];
    for (name, content) in &files {
        std::fs::write(from.join(name), content).unwrap();
        arguments.push(name);
    }
    let codes = pair(
        lrzsz_command("sz", &arguments, &from),
        builtin_command(&["rz"], &to),
    );
    assert_eq!(codes, (Some(0), Some(0)), "(GNU sz, built-in rz)");
    for (name, content) in &files {
        assert!(&std::fs::read(to.join(name)).unwrap() == content, "{name}");
    }
    assert_eq!(std::fs::read_dir(&to).unwrap().count(), files.len());
    cleanup(&root);
}

/// The built-in `sz` program sending to GNU `rz`, process to process.
#[test]
#[ignore = "needs lrzsz (rz) on PATH"]
fn builtin_sz_to_lrzsz_rz() {
    let root = scratch("builtin-rz");
    let (from, to) = (root.join("from"), root.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let files = samples();
    let mut arguments = vec!["sz"];
    for (name, content) in &files {
        std::fs::write(from.join(name), content).unwrap();
        arguments.push(name);
    }
    let codes = pair(
        builtin_command(&arguments, &from),
        lrzsz_command("rz", &["--binary"], &to),
    );
    assert_eq!(codes, (Some(0), Some(0)), "(built-in sz, GNU rz)");
    // rz may still be closing its files when it has reported success.
    thread::sleep(Duration::from_millis(300));
    for (name, content) in &files {
        assert!(&std::fs::read(to.join(name)).unwrap() == content, "{name}");
    }
    cleanup(&root);
}
