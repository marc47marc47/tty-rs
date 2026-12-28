//! Disk side of a ZMODEM transfer. Remote file names are never trusted: a
//! download can only create new files directly inside the chosen directory.
use crate::zmodem_transfer::{FileInfo, Sink, Source};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Reduces a remote name to a single safe file name.
pub fn sanitize(name: &str) -> String {
    let name = name.replace('\\', "/");
    let last = name.rsplit('/').next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .collect();
    let trimmed = cleaned.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return "download".into();
    }
    let stem = trimmed.split('.').next().unwrap_or_default();
    let mut safe = if RESERVED.contains(&stem.to_uppercase().as_str()) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };
    if safe.chars().count() > 200 {
        safe = safe.chars().take(200).collect();
    }
    safe
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// A path in `dir` that neither exists nor is being written (`.part`).
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let free = |candidate: &Path| !candidate.exists() && !part_of(candidate).exists();
    let plain = dir.join(name);
    if free(&plain) {
        return plain;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (1..=9999)
        .map(|number| dir.join(format!("{stem} ({number}){extension}")))
        .find(|candidate| free(candidate))
        .unwrap_or_else(|| dir.join(format!("{stem} (10000){extension}")))
}

pub struct DiskSource {
    paths: Vec<PathBuf>,
    file: Option<File>,
}
impl DiskSource {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        Self { paths, file: None }
    }
}
impl Source for DiskSource {
    fn count(&self) -> usize {
        self.paths.len()
    }
    fn open(&mut self, index: usize) -> io::Result<FileInfo> {
        self.file = None;
        let path = self
            .paths
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "沒有這個檔案"))?;
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "不是一般檔案"));
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.file = Some(File::open(path)?);
        Ok(FileInfo {
            name,
            size: Some(metadata.len()),
            modified: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|age| age.as_secs()),
        })
    }
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "檔案尚未開啟"))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut filled = 0;
        while filled < buf.len() {
            match file.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(filled)
    }
    fn close(&mut self) {
        self.file = None;
    }
}

struct Open {
    file: File,
    part: PathBuf,
    target: PathBuf,
}

pub struct DiskSink {
    dir: PathBuf,
    current: Option<Open>,
    saved: Vec<PathBuf>,
}
impl DiskSink {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            current: None,
            saved: vec![],
        }
    }
    pub fn saved(&self) -> &[PathBuf] {
        &self.saved
    }
}
impl Sink for DiskSink {
    fn create(&mut self, info: &FileInfo) -> io::Result<()> {
        self.discard();
        let target = unique_path(&self.dir, &sanitize(&info.name));
        let part = part_of(&target);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        self.current = Some(Open { file, part, target });
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        match &mut self.current {
            Some(open) => open.file.write_all(data),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "檔案尚未建立")),
        }
    }
    fn finish(&mut self) -> io::Result<()> {
        let Some(mut open) = self.current.take() else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "檔案尚未建立"));
        };
        let result = open.file.flush().and_then(|()| {
            drop(open.file);
            // Never replace a file that appeared while this one was arriving.
            if open.target.exists() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "目的檔已存在"));
            }
            fs::rename(&open.part, &open.target)
        });
        match result {
            Ok(()) => {
                self.saved.push(open.target);
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&open.part);
                Err(e)
            }
        }
    }
    fn discard(&mut self) {
        if let Some(open) = self.current.take() {
            drop(open.file);
            let _ = fs::remove_file(&open.part);
        }
    }
}
impl Drop for DiskSink {
    fn drop(&mut self) {
        self.discard();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            static ID: AtomicUsize = AtomicUsize::new(0);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tmp")
                .join(format!(
                    "zmodem-files-{name}-{}-{}",
                    std::process::id(),
                    ID.fetch_add(1, Ordering::Relaxed)
                ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn info(name: &str) -> FileInfo {
        FileInfo {
            name: name.into(),
            size: None,
            modified: None,
        }
    }

    #[test]
    fn files_sanitize_table() {
        for (input, expected) in [
            ("../../etc/passwd", "passwd"),
            ("C:\\Users\\x\\a.txt", "a.txt"),
            ("C:evil.txt", "Cevil.txt"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("..", "download"),
            ("", "download"),
            ("a<b>|?.txt", "ab.txt"),
            ("name. . ", "name"),
            ("dir/", "download"),
            ("a\tb\u{7f}.bin", "ab.bin"),
            ("lpt9.tar.gz", "_lpt9.tar.gz"),
            ("console.log", "console.log"),
            ("繁體 檔名.txt", "繁體 檔名.txt"),
        ] {
            assert_eq!(sanitize(input), expected, "input {input:?}");
        }
        let long = sanitize(&"長".repeat(300));
        assert_eq!(long.chars().count(), 200);
        assert!(!sanitize("/abs/olute").contains('/'));
    }

    #[test]
    fn files_unique_path_never_overwrites() {
        let dir = Scratch::new("unique");
        assert_eq!(unique_path(&dir.0, "a.txt"), dir.0.join("a.txt"));
        fs::write(dir.0.join("a.txt"), b"1").unwrap();
        fs::write(dir.0.join("a (1).txt"), b"2").unwrap();
        assert_eq!(unique_path(&dir.0, "a.txt"), dir.0.join("a (2).txt"));
        fs::write(dir.0.join("b.part"), b"3").unwrap();
        assert_eq!(unique_path(&dir.0, "b"), dir.0.join("b (1)"));
        fs::write(dir.0.join(".profile"), b"4").unwrap();
        assert_eq!(unique_path(&dir.0, ".profile"), dir.0.join(".profile (1)"));
        fs::write(dir.0.join("c.tar.gz"), b"5").unwrap();
        assert_eq!(unique_path(&dir.0, "c.tar.gz"), dir.0.join("c.tar (1).gz"));
    }

    #[test]
    fn files_sink_part_then_rename_and_discard() {
        let dir = Scratch::new("sink");
        let mut sink = DiskSink::new(dir.0.clone());
        assert!(sink.write(b"early").is_err());
        sink.create(&info("a.txt")).unwrap();
        sink.write(b"hello ").unwrap();
        sink.write(b"world").unwrap();
        assert_eq!(dir.names(), ["a.txt.part"]);
        sink.finish().unwrap();
        assert_eq!(dir.names(), ["a.txt"]);
        assert_eq!(fs::read(dir.0.join("a.txt")).unwrap(), b"hello world");
        assert_eq!(sink.saved(), [dir.0.join("a.txt")]);
        // A second file with the same name never replaces the first.
        sink.create(&info("a.txt")).unwrap();
        sink.write(b"second").unwrap();
        sink.finish().unwrap();
        assert_eq!(dir.names(), ["a (1).txt", "a.txt"]);
        assert_eq!(fs::read(dir.0.join("a.txt")).unwrap(), b"hello world");
        sink.create(&info("b.bin")).unwrap();
        sink.write(b"partial").unwrap();
        sink.discard();
        assert_eq!(dir.names(), ["a (1).txt", "a.txt"]);
        sink.create(&info("c.bin")).unwrap();
        drop(sink);
        assert_eq!(dir.names(), ["a (1).txt", "a.txt"]);
        let empty = Scratch::new("sink-empty");
        let mut sink = DiskSink::new(empty.0.clone());
        sink.create(&info("gone")).unwrap();
        drop(sink);
        assert!(empty.names().is_empty());
    }

    #[test]
    fn files_sink_stays_inside_dir() {
        let outer = Scratch::new("inside");
        let dir = outer.0.join("target");
        fs::create_dir_all(&dir).unwrap();
        let absolute = outer.0.join("escape-absolute.txt");
        let mut sink = DiskSink::new(dir.clone());
        for name in [
            "../x",
            "..\\..\\y",
            absolute.to_str().unwrap(),
            "C:\\x",
            "/etc/passwd",
            "sub/dir/z",
        ] {
            sink.create(&info(name)).unwrap();
            sink.write(b"data").unwrap();
            sink.finish().unwrap();
        }
        assert_eq!(sink.saved().len(), 6);
        for path in sink.saved() {
            assert_eq!(path.parent(), Some(dir.as_path()), "{path:?}");
            assert!(path.is_file());
        }
        let outside: Vec<_> = fs::read_dir(&outer.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(outside, ["target"]);
    }

    #[test]
    fn files_source_reads_by_offset() {
        let dir = Scratch::new("source");
        let content: Vec<u8> = (0..5000u32).map(|n| (n % 251) as u8).collect();
        fs::write(dir.0.join("data.bin"), &content).unwrap();
        let mut source = DiskSource::new(vec![
            dir.0.join("data.bin"),
            dir.0.join("missing.bin"),
            dir.0.clone(),
        ]);
        assert_eq!(source.count(), 3);
        let mut buf = [0u8; 1024];
        assert!(source.read(0, &mut buf).is_err());
        let info = source.open(0).unwrap();
        assert_eq!(info.name, "data.bin");
        assert_eq!(info.size, Some(5000));
        assert!(info.modified.is_some());
        assert_eq!(source.read(0, &mut buf).unwrap(), 1024);
        assert_eq!(buf[..], content[..1024]);
        assert_eq!(source.read(4096, &mut buf).unwrap(), 904);
        assert_eq!(buf[..904], content[4096..]);
        assert_eq!(source.read(1000, &mut buf).unwrap(), 1024);
        assert_eq!(buf[..], content[1000..2024]);
        assert_eq!(source.read(5000, &mut buf).unwrap(), 0);
        assert!(source.open(1).is_err());
        assert!(source.open(2).is_err());
        assert!(source.open(3).is_err());
        source.close();
        assert!(source.read(0, &mut buf).is_err());
    }
}
