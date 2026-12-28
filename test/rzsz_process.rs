//! The built-in `rz`/`sz` programs as real processes on real pipes.
//! Both ends still use this crate's engine: this proves the programs, their
//! standard-input/output line and their exit codes, not compatibility with
//! GNU lrzsz (see test/zmodem_lrzsz.rs for that).
use serial_assistant_rust::{
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Ending, FileStatus, Timing},
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[path = "support/child.rs"]
mod child;
#[path = "support/zmodem.rs"]
mod support;
use child::ChildLink;
use support::{Files, MemorySink, MemorySource, Store};

const RZSZ: &str = env!("CARGO_BIN_EXE_rzsz");
const APP: &str = env!("CARGO_BIN_EXE_serial-assistant-rust");

fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!("rzsz-{name}-{}", std::process::id()));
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

fn samples() -> Files {
    vec![
        ("empty.bin".into(), vec![]),
        ("small.txt".into(), b"hello\r\n".to_vec()),
        ("large.bin".into(), content(2 * 1024 * 1024, 17)),
    ]
}

fn write_all(directory: &Path, files: &Files) -> Vec<String> {
    files
        .iter()
        .map(|(name, bytes)| {
            std::fs::write(directory.join(name), bytes).unwrap();
            name.clone()
        })
        .collect()
}

fn read_all(directory: &Path) -> Files {
    let mut files: Files = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn sorted(mut files: Files) -> Files {
    files.sort();
    files
}

fn exit_code(link: &mut ChildLink) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = link.child.try_wait().unwrap() {
            return status.code();
        }
        assert!(Instant::now() < deadline, "the program did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn rzsz_sz_process_sends_to_the_engine() {
    let directory = scratch("sz");
    let names = write_all(&directory, &samples());
    let mut arguments = vec!["sz"];
    arguments.extend(names.iter().map(String::as_str));
    let mut link = ChildLink::spawn(RZSZ, &arguments, &directory);
    let store = Store::default();
    let outcome = receive_files(
        &mut link,
        &mut MemorySink::new(store.clone()),
        &[],
        Timing::default(),
    );
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), samples());
    assert_eq!(exit_code(&mut link), Some(0));
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn rzsz_rz_process_receives_from_the_engine() {
    let directory = scratch("rz");
    let mut link = ChildLink::spawn(RZSZ, &["rz"], &directory);
    let outcome = send_files(
        &mut link,
        &mut MemorySource::new(samples()),
        &[],
        false,
        Timing::default(),
    );
    assert_eq!(outcome.ending, Ending::Completed);
    assert!(
        outcome
            .files
            .iter()
            .all(|file| file.status == FileStatus::Done)
    );
    assert_eq!(exit_code(&mut link), Some(0));
    assert_eq!(read_all(&directory), sorted(samples()), "no partial files");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn rzsz_rz_never_overwrites() {
    let directory = scratch("keep");
    std::fs::write(directory.join("small.txt"), b"already here").unwrap();
    let files: Files = vec![("small.txt".into(), b"new content".to_vec())];
    let mut link = ChildLink::spawn(RZSZ, &["rz"], &directory);
    let outcome = send_files(
        &mut link,
        &mut MemorySource::new(files),
        &[],
        false,
        Timing::default(),
    );
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(exit_code(&mut link), Some(0));
    assert_eq!(
        read_all(&directory),
        [
            ("small (1).txt".to_owned(), b"new content".to_vec()),
            ("small.txt".to_owned(), b"already here".to_vec()),
        ]
    );
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn rzsz_sz_process_to_rz_process() {
    let source = scratch("pair-source");
    let target = scratch("pair-target");
    let names = write_all(&source, &samples());
    // A private installation root, so the programs' log can be checked.
    let home = scratch("pair-home");
    std::fs::create_dir_all(home.join("logs")).unwrap();
    let mut sender = Command::new(RZSZ)
        .arg("sz")
        .args(&names)
        .current_dir(&source)
        .env("TTY_RS_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Each program's output is the other one's input, as on a serial line.
    let mut receiver = Command::new(RZSZ)
        .args(["rz", "--directory"])
        .arg(&target)
        .env("TTY_RS_HOME", &home)
        .stdin(Stdio::from(sender.stdout.take().unwrap()))
        .stdout(Stdio::from(sender.stdin.take().unwrap()))
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut in_time = true;
    while sender.try_wait().unwrap().is_none() || receiver.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            in_time = false;
            let _ = sender.kill();
            let _ = receiver.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let codes = (
        sender.wait().unwrap().code(),
        receiver.wait().unwrap().code(),
    );
    assert!(in_time, "the programs did not finish");
    assert_eq!(codes, (Some(0), Some(0)), "(sz, rz)");
    assert_eq!(read_all(&target), sorted(samples()));
    // Each program logged its start and its result, without any file name.
    let logs = read_all(&home.join("logs"));
    assert_eq!(logs.len(), 1, "one daily log for both programs");
    assert!(logs[0].0.starts_with("rzsz_") && logs[0].0.ends_with(".log"));
    let log = String::from_utf8_lossy(&logs[0].1).into_owned();
    for line in [
        "sz start files=3",
        "rz start",
        "sz end result=Completed done=3 skipped=0 failed=0 bytes=2097159 exit=0",
        "rz end result=Completed done=3 skipped=0 failed=0 bytes=2097159 exit=0",
    ] {
        assert!(log.contains(line), "{line} missing in:\n{log}");
    }
    for (name, _) in samples() {
        assert!(!log.contains(&name), "{name} leaked into the log");
    }
    let _ = std::fs::remove_dir_all(home);
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(target);
}

#[test]
fn rzsz_desktop_program_flags() {
    let directory = scratch("app");
    let files: Files = vec![("from-app.bin".into(), content(100_000, 23))];
    write_all(&directory, &files);
    let mut link = ChildLink::spawn(APP, &["--sz", "from-app.bin"], &directory);
    let store = Store::default();
    let outcome = receive_files(
        &mut link,
        &mut MemorySink::new(store.clone()),
        &[],
        Timing::default(),
    );
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), files);
    assert_eq!(exit_code(&mut link), Some(0));

    let target = scratch("app-rz");
    let mut link = ChildLink::spawn(APP, &["--rz"], &target);
    let outcome = send_files(
        &mut link,
        &mut MemorySource::new(files.clone()),
        &[],
        false,
        Timing::default(),
    );
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(exit_code(&mut link), Some(0));
    assert_eq!(read_all(&target), files);
    let _ = std::fs::remove_dir_all(directory);
    let _ = std::fs::remove_dir_all(target);
}

#[test]
fn rzsz_usage_errors_and_renamed_program() {
    let directory = scratch("usage");
    let run = |program: &Path, arguments: &[&str]| {
        let output = Command::new(program)
            .args(arguments)
            .current_dir(&directory)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let rzsz = Path::new(RZSZ);
    let (code, stdout, _) = run(rzsz, &["--help"]);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("rz [--directory"));
    // What lrzsz answers with "garbage on commandline".
    let (code, _, stderr) = run(rzsz, &["rz", "README.md"]);
    assert_eq!(code, Some(2));
    assert!(stderr.contains("rz 不接受檔名"), "{stderr}");
    assert_eq!(run(rzsz, &["sz"]).0, Some(2));
    assert_eq!(run(rzsz, &["rz", "-y"]).0, Some(2));
    assert_eq!(run(rzsz, &["sz", "missing-file.bin"]).0, Some(2));
    assert_eq!(
        run(rzsz, &["rz", "--directory", "no-such-folder"]).0,
        Some(2)
    );
    assert_eq!(run(rzsz, &[]).0, Some(2));
    // Copied under the classic name it needs no sub-command.
    let renamed = directory.join(format!("sz{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(rzsz, &renamed).unwrap();
    let (code, stdout, _) = run(&renamed, &["--help"]);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("sz 檔案"));
    assert_eq!(run(&renamed, &[]).0, Some(2), "sz without files");
    let _ = std::fs::remove_dir_all(directory);
}
