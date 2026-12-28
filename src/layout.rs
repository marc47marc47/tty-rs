use chrono::Local;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::OnceLock,
};
static ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn root() -> &'static PathBuf {
    ROOT.get_or_init(|| {
        if let Some(path) = std::env::var_os("TTY_RS_HOME") {
            return PathBuf::from(path);
        }
        let exe = std::env::current_exe().unwrap_or_default();
        if let Some(bundle) = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|s| s == "app"))
        {
            return bundle.parent().unwrap_or(bundle).to_path_buf();
        }
        let parent = exe.parent().unwrap_or(std::path::Path::new("."));
        if parent.file_name().is_some_and(|s| s == "bin") {
            return parent.parent().unwrap_or(parent).to_path_buf();
        }
        if exe
            .ancestors()
            .any(|p| p.file_name().is_some_and(|s| s == "target"))
        {
            return PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        }
        parent.to_path_buf()
    })
}

pub fn ensure() -> std::io::Result<()> {
    for name in ["bin", "etc", "data", "test", "tmp", "logs"] {
        fs::create_dir_all(root().join(name))?;
    }
    Ok(())
}

/// Name of the desktop program in log file names.
pub const PROGRAM: &str = "tty-rs";

pub fn log(message: &str) {
    log_to(PROGRAM, message);
}

/// Appends a line to `logs/<program>_YYYYMMDD.log`.
pub fn log_to(program: &str, message: &str) {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = WRITER.lock() else {
        return;
    };
    let _ = fs::create_dir_all(root().join("logs"));
    let now = Local::now();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(
        root()
            .join("logs")
            .join(format!("{program}_{}.log", now.format("%Y%m%d"))),
    ) {
        let line = format!(
            "{} {}\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            message.replace(['\r', '\n'], " ")
        );
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn logs(lines: usize) -> Result<String, String> {
    logs_of(PROGRAM, lines)
}

/// Tail of today's log of one program of this installation.
pub fn logs_of(program: &str, lines: usize) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    // The name becomes part of a file name: no separators, dots or drive letters.
    if program.is_empty()
        || !program
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("Unknown program".into());
    }
    let path = root()
        .join("logs")
        .join(format!("{program}_{}.log", Local::now().format("%Y%m%d")));
    if !path.exists() {
        return Ok(String::new());
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(256_000)))
        .map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    file.take(256_000)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let rows: Vec<_> = text.lines().collect();
    Ok(rows[rows.len().saturating_sub(lines.min(1000))..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_log_names_follow_program() {
        let marker = format!("layout-test-{}", std::process::id());
        log_to("layout-check", &marker);
        let file = root().join("logs").join(format!(
            "layout-check_{}.log",
            Local::now().format("%Y%m%d")
        ));
        assert!(file.is_file());
        assert!(logs_of("layout-check", 10).unwrap().contains(&marker));
        assert!(
            !logs(1000).unwrap().contains(&marker),
            "logs are per program"
        );
        let _ = fs::remove_file(file);
        assert_eq!(logs_of("layout-check", 10).unwrap(), "");
        for name in ["", "../tty-rs", "a/b", "a\\b", "C:x", "tty-rs.log", "a b"] {
            assert!(logs_of(name, 10).is_err(), "{name:?}");
        }
    }
}
