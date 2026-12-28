//! File-transfer state of SSH tabs: worker notices in, user answers out.
use crate::{
    transfer_ui::{self, Finished, TransferState},
    workspace::{Tab, Workspace},
};
use serial_assistant_rust::{
    session::{Command, Identity},
    ssh_client::TransferNotice,
    zmodem_transfer::{Ending, FileResult, Request},
};
use std::time::Instant;

/// Applies a notice from the SSH worker to its tab.
pub fn notice(tab: &mut Tab, notice: TransferNotice) {
    match notice {
        TransferNotice::Offer(direction) => {
            tab.transfer = Some(TransferState::Offered(direction));
            tab.notice = None;
        }
        TransferNotice::Progress(progress) => {
            if let Some(state) = &mut tab.transfer {
                state.update(progress);
            }
        }
        TransferNotice::Finished { ending, files } => {
            // An offer the worker declined by itself never had UI state.
            let Some(state) = tab.transfer.take() else {
                return;
            };
            let direction = state.direction();
            tab.notice = Some(transfer_ui::summary(&ending, &files, direction));
            tab.last_transfer = Some(Finished::new(direction, &ending, &files));
            record(tab.identity, &format!("{direction:?}"), &ending, &files);
        }
    }
}

/// Logs counts and the outcome only: no file names, paths or failure texts.
pub fn record(identity: Identity, direction: &str, ending: &Ending, files: &[FileResult]) {
    let result = transfer_ui::result_code(ending);
    serial_assistant_rust::layout::log(&format!(
        "Transfer session={} generation={} direction={direction} files={} bytes={} result={result}",
        identity.session.value(),
        identity.generation,
        files.len(),
        files.iter().map(|file| file.bytes).sum::<u64>(),
    ));
}

impl Workspace {
    /// Sends the user's answer to an offered transfer and marks it active.
    pub fn answer_transfer(&mut self, id: Identity, request: Request) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.identity == id) else {
            return;
        };
        let Some(TransferState::Offered(direction)) = tab.transfer else {
            return;
        };
        let command = match request {
            Request::Upload(paths) => Command::Upload(paths),
            Request::Download(directory) => Command::Download(directory),
        };
        let valid = self
            .manager
            .get(id.session)
            .is_some_and(|session| session.validate_command(&command).is_ok());
        let sent = valid
            && tab
                .connection
                .as_ref()
                .is_some_and(|conn| conn.commands.try_send(command).is_ok());
        if sent {
            tab.transfer = Some(TransferState::Active {
                direction,
                progress: None,
                started: Instant::now(),
            });
        } else {
            tab.error = Some("無法開始檔案傳輸（一次最多 64 個檔案）。".into());
            self.cancel_transfer(id);
        }
    }
    /// Declines an offer or stops a running transfer; the worker confirms with a notice.
    pub fn cancel_transfer(&mut self, id: Identity) {
        if let Some(tab) = self.tabs.iter().find(|t| t.identity == id)
            && tab.transfer.is_some()
            && let Some(conn) = &tab.connection
        {
            let _ = conn.commands.try_send(Command::CancelTransfer);
        }
    }
}
