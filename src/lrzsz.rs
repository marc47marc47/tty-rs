//! Built-in `rz` and `sz`: the far-end programs of a ZMODEM transfer, speaking
//! over standard input and output the way lrzsz does. They use the same engine
//! as the terminal side, so a host without lrzsz can still exchange files.
use crate::{
    zmodem_files::{DiskSink, DiskSource},
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Ending, FileStatus, Link, Outcome, Progress, Timing},
};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel},
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// Receives files into a directory.
    Rz,
    /// Sends the named files.
    Sz,
}
impl Program {
    fn name(self) -> &'static str {
        match self {
            Self::Rz => "rz",
            Self::Sz => "sz",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Help,
    Receive { directory: PathBuf },
    Send { files: Vec<PathBuf> },
}

pub const USAGE: &str = "\
用法：
  rz [--directory 資料夾]      接收檔案（預設存到目前資料夾）
  sz 檔案 [檔案…]              傳送檔案
以 ZMODEM 經由標準輸入與輸出傳輸，請在支援 rz/sz 的終端連線中執行。
同名檔案不會被覆寫，會改存成「檔名 (1)」。為相容 lrzsz，接受並忽略
-b -e -q -v -E -p -Z -8 與對應的長選項；不支援 -y（覆寫）。";

/// Options of lrzsz that change nothing here: transfers are always binary,
/// existing files are always kept, and the engine picks the escaping itself.
const IGNORED_LONG: [&str; 9] = [
    "--binary",
    "--escape",
    "--quiet",
    "--verbose",
    "--rename",
    "--protect",
    "--zmodem",
    "--try-8k",
    "--8k",
];
const IGNORED_SHORT: &str = "beqvEpZ8";

/// Parses the arguments that follow the program name.
pub fn parse(program: Program, arguments: &[String]) -> Result<Invocation, String> {
    let mut directory = PathBuf::from(".");
    let mut files = vec![];
    let mut options = true;
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].as_str();
        index += 1;
        if !options || !argument.starts_with('-') || argument == "-" {
            files.push(PathBuf::from(argument));
            continue;
        }
        match argument {
            "--" => options = false,
            "-h" | "--help" => return Ok(Invocation::Help),
            "-y" | "--overwrite" => {
                return Err("不支援覆寫（-y）：同名檔案會自動改名保存。".into());
            }
            "--directory" if program == Program::Rz => {
                directory = arguments
                    .get(index)
                    .map(PathBuf::from)
                    .ok_or("--directory 需要一個資料夾。")?;
                index += 1;
            }
            long if long.starts_with("--") => {
                if !IGNORED_LONG.contains(&long) {
                    return Err(format!("不認得的選項：{long}"));
                }
            }
            short => {
                if let Some(unknown) = short[1..].chars().find(|c| !IGNORED_SHORT.contains(*c)) {
                    return Err(format!("不認得的選項：-{unknown}"));
                }
            }
        }
    }
    match program {
        Program::Rz if !files.is_empty() => {
            Err("rz 不接受檔名：檔名由傳送端提供。要傳送檔案請用 sz。".into())
        }
        Program::Rz => Ok(Invocation::Receive { directory }),
        Program::Sz if files.is_empty() => Err("sz 需要至少一個檔案。".into()),
        Program::Sz => Ok(Invocation::Send { files }),
    }
}

/// Standard input and output as the line. A thread reads stdin so that reads can time out.
struct StdioLink {
    input: Receiver<Vec<u8>>,
    buffer: VecDeque<u8>,
}
impl StdioLink {
    fn new() -> Self {
        let (sender, input) = channel();
        thread::spawn(move || {
            let mut stdin = io::stdin().lock();
            let mut chunk = [0u8; 8192];
            loop {
                match stdin.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => {
                        if sender.send(chunk[..count].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            input,
            buffer: VecDeque::new(),
        }
    }
}
impl Link for StdioLink {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.buffer.is_empty() {
            let chunk = if timeout.is_zero() {
                match self.input.try_recv() {
                    Ok(chunk) => chunk,
                    Err(TryRecvError::Empty) => return Ok(0),
                    Err(TryRecvError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
                }
            } else {
                match self.input.recv_timeout(timeout) {
                    Ok(chunk) => chunk,
                    Err(RecvTimeoutError::Timeout) => return Ok(0),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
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
        let mut stdout = io::stdout().lock();
        stdout.write_all(data)?;
        stdout.flush()
    }
    fn cancelled(&self) -> bool {
        false
    }
    fn progress(&mut self, _: &Progress) {}
}

/// Puts a terminal on stdin into raw, 8-bit, no-echo mode for the transfer and
/// restores it afterwards. Pipes and files need nothing.
struct RawTerminal {
    #[cfg_attr(not(unix), allow(dead_code))]
    saved: Option<String>,
}
impl RawTerminal {
    #[cfg(unix)]
    fn enter() -> Self {
        use std::process::{Command, Stdio};
        if !io::stdin().is_terminal() {
            return Self { saved: None };
        }
        let saved = Command::new("stty")
            .arg("-g")
            .stdin(Stdio::inherit())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|state| !state.is_empty());
        if saved.is_some() {
            let _ = Command::new("stty")
                .args(["raw", "-echo", "cs8", "-parenb"])
                .stdin(Stdio::inherit())
                .status();
        }
        Self { saved }
    }
    #[cfg(not(unix))]
    fn enter() -> Self {
        if io::stdin().is_terminal() {
            eprintln!(
                "注意：這個平台的主控台無法切換成原始模式，請經由管線使用，或在 Unix 終端執行。"
            );
        }
        Self { saved: None }
    }
}
impl Drop for RawTerminal {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(saved) = self.saved.take() {
            let _ = std::process::Command::new("stty")
                .arg(saved)
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    }
}

/// Exit code and the lines to print for a finished transfer.
fn report(program: Program, outcome: &Outcome) -> (i32, Vec<String>) {
    let mut lines = vec![];
    let mut code = 0;
    match &outcome.ending {
        Ending::Completed => {}
        Ending::Cancelled | Ending::RemoteCancelled => {
            lines.push("傳輸已取消".into());
            code = 1;
        }
        Ending::Failed(message) => {
            lines.push(format!("傳輸失敗：{message}"));
            code = 1;
        }
    }
    for file in &outcome.files {
        match &file.status {
            FileStatus::Done => {}
            FileStatus::Skipped => lines.push(format!("已略過：{}", file.name)),
            FileStatus::Failed(message) => {
                lines.push(format!("失敗：{} {message}", file.name));
                code = 1;
            }
        }
    }
    let lines = lines
        .into_iter()
        .map(|line| format!("{}: {line}", program.name()))
        .collect();
    (code, lines)
}

/// Program name in `logs/rzsz_YYYYMMDD.log`.
pub const LOG_PROGRAM: &str = "rzsz";

/// Writes to the daily log of an installation. A copy that was put somewhere
/// else (say /usr/local/bin) has no logs folder and must not create one.
fn record(message: &str) {
    if crate::layout::root().join("logs").is_dir() {
        crate::layout::log_to(
            LOG_PROGRAM,
            &format!("pid={} {message}", std::process::id()),
        );
    }
}

/// Runs one invocation over the process's standard input and output.
pub fn run(program: Program, invocation: Invocation) -> i32 {
    let outcome = match invocation {
        Invocation::Help => {
            println!("{USAGE}");
            return 0;
        }
        Invocation::Receive { directory } => {
            if !directory.is_dir() {
                eprintln!("rz: 資料夾不存在：{}", directory.display());
                return 2;
            }
            record("rz start");
            // Explicit CR LF: the terminal is about to stop translating line ends.
            eprint!("rz waiting to receive.\r\n");
            let _terminal = RawTerminal::enter();
            receive_files(
                &mut StdioLink::new(),
                &mut DiskSink::new(directory),
                &[],
                Timing::default(),
            )
        }
        Invocation::Send { files } => {
            if let Some(missing) = files.iter().find(|file| !file.is_file()) {
                eprintln!("sz: 找不到檔案：{}", missing.display());
                return 2;
            }
            record(&format!("sz start files={}", files.len()));
            let _terminal = RawTerminal::enter();
            send_files(
                &mut StdioLink::new(),
                &mut DiskSource::new(files),
                &[],
                true,
                Timing::default(),
            )
        }
    };
    let (code, lines) = report(program, &outcome);
    for line in lines {
        eprint!("{line}\r\n");
    }
    // Counts only: file names and paths stay out of the log.
    let count = |wanted: fn(&FileStatus) -> bool| {
        outcome
            .files
            .iter()
            .filter(|file| wanted(&file.status))
            .count()
    };
    record(&format!(
        "{} end result={} done={} skipped={} failed={} bytes={} exit={code}",
        program.name(),
        match outcome.ending {
            Ending::Completed => "Completed",
            Ending::Cancelled => "Cancelled",
            Ending::RemoteCancelled => "RemoteCancelled",
            Ending::Failed(_) => "Failed",
        },
        count(|status| matches!(status, FileStatus::Done)),
        count(|status| matches!(status, FileStatus::Skipped)),
        count(|status| matches!(status, FileStatus::Failed(_))),
        outcome.files.iter().map(|file| file.bytes).sum::<u64>(),
    ));
    code
}

fn start(program: Program, arguments: &[String]) -> i32 {
    match parse(program, arguments) {
        Ok(invocation) => run(program, invocation),
        Err(message) => {
            eprintln!("{}: {message}", program.name());
            eprintln!("{USAGE}");
            2
        }
    }
}

fn named(name: &str) -> Option<Program> {
    match name {
        "rz" => Some(Program::Rz),
        "sz" => Some(Program::Sz),
        _ => None,
    }
}

/// Entry of the `rzsz` executable: `rzsz rz …`, `rzsz sz …`, or the same file
/// copied or linked under the name `rz` or `sz`. `arguments[0]` is the program path.
pub fn main(arguments: &[String]) -> i32 {
    let own = arguments
        .first()
        .map(std::path::Path::new)
        .and_then(|path| path.file_stem())
        .map(|stem| stem.to_string_lossy().to_lowercase());
    if let Some(program) = own.as_deref().and_then(named) {
        return start(program, &arguments[1..]);
    }
    match arguments.get(1).map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            0
        }
        Some(word) => match named(word) {
            Some(program) => start(program, &arguments[2..]),
            None => {
                eprintln!("rzsz: 第一個參數必須是 rz 或 sz。");
                eprintln!("{USAGE}");
                2
            }
        },
        None => {
            eprintln!("{USAGE}");
            2
        }
    }
}

/// For the desktop program: `--rz […]` or `--sz 檔案…` as its first argument.
/// Returns the exit code, or `None` when neither was asked for.
pub fn from_app_arguments(arguments: &[String]) -> Option<i32> {
    let program = match arguments.get(1).map(String::as_str) {
        Some("--rz") => Program::Rz,
        Some("--sz") => Program::Sz,
        _ => return None,
    };
    Some(start(program, &arguments[2..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zmodem_transfer::FileResult;
    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }
    #[test]
    fn lrzsz_parse_table() {
        let receive = |directory: &str| {
            Ok(Invocation::Receive {
                directory: directory.into(),
            })
        };
        let send = |files: &[&str]| {
            Ok(Invocation::Send {
                files: files.iter().map(PathBuf::from).collect(),
            })
        };
        assert_eq!(parse(Program::Rz, &words("")), receive("."));
        assert_eq!(
            parse(Program::Rz, &words("-b -e --quiet -bE")),
            receive(".")
        );
        assert_eq!(
            parse(Program::Rz, &words("--directory out")),
            receive("out")
        );
        assert_eq!(
            parse(Program::Sz, &words("a.txt b.bin")),
            send(&["a.txt", "b.bin"])
        );
        assert_eq!(parse(Program::Sz, &words("-b --binary a")), send(&["a"]));
        // After `--` a leading dash is part of a file name.
        assert_eq!(parse(Program::Sz, &words("-- -odd")), send(&["-odd"]));
        assert_eq!(parse(Program::Sz, &words("--help")), Ok(Invocation::Help));
        assert_eq!(parse(Program::Rz, &words("-h")), Ok(Invocation::Help));
        for (program, arguments) in [
            (Program::Rz, "README.md"),
            (Program::Rz, "-y"),
            (Program::Rz, "--directory"),
            (Program::Rz, "-x"),
            (Program::Rz, "--unknown"),
            (Program::Sz, ""),
            (Program::Sz, "--overwrite a"),
            (Program::Sz, "--directory out a"),
            (Program::Sz, "-bx a"),
        ] {
            assert!(
                parse(program, &words(arguments)).is_err(),
                "{program:?} {arguments}"
            );
        }
    }
    #[test]
    fn lrzsz_report_exit_codes() {
        let outcome = |ending, statuses: Vec<FileStatus>| Outcome {
            ending,
            files: statuses
                .into_iter()
                .map(|status| FileResult {
                    name: "f".into(),
                    bytes: 1,
                    status,
                })
                .collect(),
            leftover: vec![],
            wire_in: 0,
            wire_out: 0,
        };
        let code = |ending, statuses| report(Program::Sz, &outcome(ending, statuses)).0;
        assert_eq!(code(Ending::Completed, vec![FileStatus::Done]), 0);
        assert_eq!(code(Ending::Completed, vec![]), 0);
        // A file the receiver already has is reported but is not a failure.
        let (skipped, lines) = report(
            Program::Sz,
            &outcome(Ending::Completed, vec![FileStatus::Skipped]),
        );
        assert_eq!((skipped, lines), (0, vec!["sz: 已略過：f".to_owned()]));
        assert_eq!(
            code(Ending::Completed, vec![FileStatus::Failed("x".into())]),
            1
        );
        assert_eq!(code(Ending::Cancelled, vec![]), 1);
        assert_eq!(code(Ending::RemoteCancelled, vec![]), 1);
        assert_eq!(code(Ending::Failed("逾時".into()), vec![]), 1);
    }
    #[test]
    fn lrzsz_program_selection() {
        let run = |text: &str| main(&words(text));
        // Parse errors only: nothing here reaches the transfer itself.
        assert_eq!(run("rzsz"), 2);
        assert_eq!(run("rzsz other"), 2);
        assert_eq!(run("rzsz --help"), 0);
        assert_eq!(run("rzsz rz stray"), 2);
        assert_eq!(run("rzsz sz"), 2);
        assert_eq!(run("/usr/local/bin/rz stray"), 2);
        assert_eq!(run("C:/tools/SZ.exe"), 2);
        assert_eq!(run("sz --help"), 0);
        assert_eq!(from_app_arguments(&words("app")), None);
        assert_eq!(from_app_arguments(&words("app --mcp")), None);
        assert_eq!(from_app_arguments(&words("app --sz")), Some(2));
        assert_eq!(from_app_arguments(&words("app --rz stray")), Some(2));
    }
}
