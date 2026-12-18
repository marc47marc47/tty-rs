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

pub fn log(message: &str) {
    let _ = fs::create_dir_all(root().join("logs"));
    let now = Local::now();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(
        root()
            .join("logs")
            .join(format!("tty-rs_{}.log", now.format("%Y%m%d"))),
    ) {
        let _ = writeln!(
            file,
            "{} {}",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            message.replace(['\r', '\n'], " ")
        );
    }
}

pub fn logs(lines: usize) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let path = root()
        .join("logs")
        .join(format!("tty-rs_{}.log", Local::now().format("%Y%m%d")));
    if !path.exists() {
        return Ok(String::new());
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(256_000)))
        .map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let rows: Vec<_> = text.lines().collect();
    Ok(rows[rows.len().saturating_sub(lines.min(1000))..].join("\n"))
}
