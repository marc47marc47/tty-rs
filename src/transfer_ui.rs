//! File-transfer (rz/sz) state shown in the UI, shared by SSH and serial terminals.
use eframe::egui;
use serial_assistant_rust::zmodem_transfer::{
    Direction, Ending, FileResult, FileStatus, Progress, Request,
};
use std::time::Instant;

pub enum TransferState {
    /// The remote program waits for the user to pick files or a folder.
    Offered(Direction),
    Active {
        direction: Direction,
        progress: Option<Progress>,
        /// Start of the file in `progress`, for the speed display.
        started: Instant,
    },
}
impl TransferState {
    pub fn direction(&self) -> Direction {
        match self {
            Self::Offered(direction) | Self::Active { direction, .. } => *direction,
        }
    }
    /// Stores a progress report; the speed clock restarts with each new file.
    pub fn update(&mut self, report: Progress) {
        if let Self::Active {
            progress, started, ..
        } = self
        {
            if progress
                .as_ref()
                .is_none_or(|current| current.index != report.index)
            {
                *started = Instant::now();
            }
            *progress = Some(report);
        }
    }
    /// Direction, bytes and total for diagnostics. Never the file name.
    pub fn snapshot(&self) -> serde_json::Value {
        let (bytes, total) = match self {
            Self::Active {
                progress: Some(progress),
                ..
            } => (progress.bytes, progress.total),
            _ => (0, None),
        };
        serde_json::json!({
            "direction": format!("{:?}", self.direction()),
            "bytes": bytes,
            "total": total,
        })
    }
}

/// Short machine-readable outcome, safe for logs and diagnostics.
pub fn result_code(ending: &Ending) -> &'static str {
    match ending {
        Ending::Completed => "Completed",
        Ending::Cancelled => "Cancelled",
        Ending::RemoteCancelled => "RemoteCancelled",
        Ending::Failed(_) => "Failed",
    }
}

/// What is remembered of the last transfer on a connection for diagnostics:
/// counts and the outcome, never file names or failure texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub direction: Direction,
    pub result: &'static str,
    pub done: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes: u64,
    /// Local time in RFC 3339.
    pub at: String,
}
impl Finished {
    pub fn new(direction: Direction, ending: &Ending, files: &[FileResult]) -> Self {
        let count = |wanted: fn(&FileStatus) -> bool| {
            files.iter().filter(|file| wanted(&file.status)).count()
        };
        Self {
            direction,
            result: result_code(ending),
            done: count(|status| matches!(status, FileStatus::Done)),
            skipped: count(|status| matches!(status, FileStatus::Skipped)),
            failed: count(|status| matches!(status, FileStatus::Failed(_))),
            bytes: files.iter().map(|file| file.bytes).sum(),
            at: chrono::Local::now().to_rfc3339(),
        }
    }
    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "direction": format!("{:?}", self.direction),
            "result": self.result,
            "done": self.done,
            "skipped": self.skipped,
            "failed": self.failed,
            "bytes": self.bytes,
            "at": self.at,
        })
    }
}

fn verb(direction: Direction) -> &'static str {
    match direction {
        Direction::Upload => "上傳",
        Direction::Download => "下載",
    }
}

/// Binary units; bytes are exact, larger units keep one decimal.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// One line telling the user how a transfer ended.
pub fn summary(ending: &Ending, files: &[FileResult], direction: Direction) -> String {
    match ending {
        Ending::Cancelled => "傳輸已取消".into(),
        Ending::RemoteCancelled => "遠端取消了傳輸".into(),
        Ending::Failed(message) => format!("傳輸失敗：{message}"),
        Ending::Completed => {
            let count = |wanted: fn(&FileStatus) -> bool| {
                files.iter().filter(|file| wanted(&file.status)).count()
            };
            let done = count(|status| matches!(status, FileStatus::Done));
            let skipped = count(|status| matches!(status, FileStatus::Skipped));
            let failed = count(|status| matches!(status, FileStatus::Failed(_)));
            let verb = verb(direction);
            if skipped == 0 && failed == 0 {
                return format!("已{verb} {done} 個檔案");
            }
            let mut parts = vec![];
            if done > 0 {
                parts.push(format!("已{verb} {done} 個"));
            }
            if skipped > 0 {
                parts.push(format!("略過 {skipped} 個"));
            }
            if failed > 0 {
                parts.push(format!("失敗 {failed} 個"));
            }
            parts.join("，")
        }
    }
}

/// Opens the native dialog for an offer: files to upload, or the folder to
/// download into (starting at the folder used last time). `None` when cancelled.
pub fn ask(direction: Direction, last_dir: &str) -> Option<Request> {
    match direction {
        Direction::Upload => rfd::FileDialog::new()
            .set_title("選擇要上傳的檔案（rz）")
            .pick_files()
            .filter(|files| !files.is_empty())
            .map(Request::Upload),
        Direction::Download => {
            let mut dialog = rfd::FileDialog::new().set_title("選擇下載存放的資料夾（sz）");
            if !last_dir.is_empty() && std::path::Path::new(last_dir).is_dir() {
                dialog = dialog.set_directory(last_dir);
            }
            dialog.pick_folder().map(Request::Download)
        }
    }
}

/// Draws the progress line. Returns true when the user pressed the cancel button.
pub fn status(ui: &mut egui::Ui, state: &TransferState) -> bool {
    match state {
        TransferState::Offered(Direction::Upload) => {
            ui.label("等待選擇檔案…");
        }
        TransferState::Offered(Direction::Download) => {
            ui.label("等待選擇資料夾…");
        }
        TransferState::Active {
            direction,
            progress: None,
            ..
        } => {
            ui.label(format!("{}準備中…", verb(*direction)));
        }
        TransferState::Active {
            direction,
            progress: Some(progress),
            started,
        } => {
            let position = if progress.count > 0 {
                format!(" {}/{}", progress.index + 1, progress.count)
            } else {
                String::new()
            };
            ui.label(format!("{}{position}  {}", verb(*direction), progress.name));
            match progress.total.filter(|total| *total > 0) {
                Some(total) => {
                    let fraction = (progress.bytes as f32 / total as f32).clamp(0.0, 1.0);
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(180.0)
                            .desired_height(8.0),
                    );
                    ui.label(format!(
                        "{:.0}%  {} / {}",
                        fraction * 100.0,
                        human(progress.bytes),
                        human(total)
                    ));
                }
                None => {
                    ui.label(human(progress.bytes));
                }
            }
            let seconds = started.elapsed().as_secs_f64();
            if seconds >= 0.5 {
                ui.label(format!(
                    "{}/s",
                    human((progress.bytes as f64 / seconds) as u64)
                ));
            }
        }
    }
    ui.button("取消").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(status: FileStatus) -> FileResult {
        FileResult {
            name: "private-name.bin".into(),
            bytes: 1,
            status,
        }
    }
    #[test]
    fn transfer_finished_snapshot_has_counts_only() {
        let files = [
            file(FileStatus::Done),
            file(FileStatus::Done),
            file(FileStatus::Skipped),
            file(FileStatus::Failed("C:/secret/path refused".into())),
        ];
        let finished = Finished::new(
            Direction::Download,
            &Ending::Failed("C:/secret/path".into()),
            &files,
        );
        let value = finished.snapshot();
        assert_eq!(value["direction"], "Download");
        assert_eq!(value["result"], "Failed");
        assert_eq!(
            (
                &value["done"],
                &value["skipped"],
                &value["failed"],
                &value["bytes"]
            ),
            (
                &serde_json::json!(2),
                &serde_json::json!(1),
                &serde_json::json!(1),
                &serde_json::json!(4)
            )
        );
        assert!(value["at"].as_str().is_some_and(|at| at.contains('T')));
        let text = value.to_string();
        assert!(!text.contains("private-name") && !text.contains("secret"));
    }
    #[test]
    fn transfer_human_table() {
        for (bytes, text) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KB"),
            (1536, "1.5 KB"),
            (1_048_576, "1.0 MB"),
            (1_073_741_824, "1.0 GB"),
            (5 * 1_099_511_627_776, "5120.0 GB"),
        ] {
            assert_eq!(human(bytes), text);
        }
    }
    #[test]
    fn transfer_summary_table() {
        use Direction::{Download, Upload};
        let done = || file(FileStatus::Done);
        let skipped = || file(FileStatus::Skipped);
        let failed = || file(FileStatus::Failed("x".into()));
        let completed = Ending::Completed;
        assert_eq!(
            summary(&completed, &[done(), done()], Upload),
            "已上傳 2 個檔案"
        );
        assert_eq!(summary(&completed, &[done()], Download), "已下載 1 個檔案");
        assert_eq!(
            summary(&completed, &[done(), skipped(), failed()], Upload),
            "已上傳 1 個，略過 1 個，失敗 1 個"
        );
        assert_eq!(
            summary(&completed, &[done(), failed()], Download),
            "已下載 1 個，失敗 1 個"
        );
        assert_eq!(summary(&completed, &[skipped()], Upload), "略過 1 個");
        assert_eq!(summary(&Ending::Cancelled, &[], Upload), "傳輸已取消");
        assert_eq!(
            summary(&Ending::RemoteCancelled, &[], Download),
            "遠端取消了傳輸"
        );
        assert_eq!(
            summary(&Ending::Failed("逾時".into()), &[done()], Upload),
            "傳輸失敗：逾時"
        );
        // File names never appear in the summary.
        for text in [
            summary(&completed, &[done(), skipped(), failed()], Upload),
            summary(&Ending::Failed("逾時".into()), &[done()], Upload),
        ] {
            assert!(!text.contains("private-name"));
        }
    }
}
