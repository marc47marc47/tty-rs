use serial_assistant_rust::{
    session::{Command, Envelope, Event, Identity, Kind, Manager, State},
    session_prompt::{Answer, Ticket},
    ssh_client::{self, Connection, Notice, Profile, Wake},
    terminal::Terminal,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

/// Per-connection work done by one poll: notices, received bytes, and `poll_time`.
pub const POLL_NOTICES: usize = 64;
pub const POLL_BYTES: usize = 256 * 1024;

pub struct Pending {
    pub ticket: Ticket,
    pub text: String,
    pub reply: oneshot::Sender<Answer>,
    pub secret: Zeroizing<String>,
}
pub struct Tab {
    pub identity: Identity,
    pub profile: Profile,
    pub terminal: Terminal,
    pub connection: Option<Connection>,
    pub pending: Option<Pending>,
    pub error: Option<String>,
    /// A ZMODEM transfer offered by or running with the remote side.
    pub transfer: Option<crate::transfer_ui::TransferState>,
    /// Outcome of the last transfer, shown in the status line.
    pub notice: Option<String>,
    /// The same outcome as counts, for diagnostics.
    pub last_transfer: Option<crate::transfer_ui::Finished>,
}
pub struct Workspace {
    pub saved: Vec<Profile>,
    pub manager: Manager,
    pub tabs: Vec<Tab>,
    pub selected: Option<Identity>,
    pub draft: Profile,
    pub error: Option<String>,
    pub raw: Identity,
    pub raw_terminal: Terminal,
    pub raw_terminal_enabled: bool,
    pub(crate) known_hosts: PathBuf,
    /// Repaint request invoked by SSH workers; absent in headless use.
    pub wake: Option<Wake>,
    /// The "new SSH connection" window is shown.
    pub form_open: bool,
    /// Time budget per connection and poll; a field so tests are machine independent.
    pub poll_time: Duration,
    runtime: Option<tokio::runtime::Runtime>,
}
impl Default for Workspace {
    fn default() -> Self {
        let mut manager = Manager::default();
        let raw = manager.create(Kind::Serial).unwrap();
        let (draft, error) = match load_profile() {
            Ok(p) => (p, None),
            Err(e) => (Profile::default(), Some(e)),
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let (runtime, error) = match runtime {
            Ok(r) => (Some(r), error),
            Err(e) => (None, Some(format!("SSH 執行環境：{e}"))),
        };
        Self {
            saved: load_profiles().map(|b| b.profiles).unwrap_or_default(),
            manager,
            tabs: vec![],
            selected: None,
            draft,
            error,
            raw,
            raw_terminal: Terminal::default(),
            raw_terminal_enabled: false,
            known_hosts: serial_assistant_rust::layout::root().join("etc/ssh_known_hosts"),
            wake: None,
            form_open: true,
            poll_time: Duration::from_millis(4),
            runtime,
        }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        for tab in &mut self.tabs {
            let _ = self.manager.close(tab.identity.session);
            tab.pending = None;
            tab.connection = None;
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}
impl Workspace {
    /// Offline SSH tab with marked synthetic content, for the --check-ui renderer check.
    pub fn fixture_tab(&mut self) {
        let Ok(identity) = self.manager.create(Kind::Ssh) else {
            return;
        };
        let mut terminal = Terminal::default();
        let _ = terminal.process(b"\x1b[2J\x1b[H\x1b[32mRENDER FIXTURE - NO CONNECTION\x1b[0m\r\n");
        self.tabs.push(Tab {
            identity,
            profile: Profile {
                user: "demo".into(),
                host: "fixture".into(),
                ..Default::default()
            },
            terminal,
            connection: None,
            pending: None,
            error: None,
            // A synthetic transfer makes the progress line part of the check.
            transfer: Some(crate::transfer_ui::TransferState::Active {
                direction: serial_assistant_rust::zmodem_transfer::Direction::Upload,
                progress: Some(serial_assistant_rust::zmodem_transfer::Progress {
                    index: 1,
                    count: 3,
                    name: "fixture-file.bin".into(),
                    bytes: 1_992_294,
                    total: Some(4_404_019),
                }),
                started: Instant::now()
                    .checked_sub(Duration::from_millis(1600))
                    .unwrap_or_else(Instant::now),
            }),
            notice: None,
            last_transfer: None,
        });
        self.selected = Some(identity);
        self.form_open = false;
    }
    pub fn reconnect(&mut self, id: Identity) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.identity == id) else {
            return;
        };
        let Some(runtime) = &self.runtime else {
            self.error = Some("SSH 執行環境未啟動".into());
            return;
        };
        match self.manager.connect(id.session) {
            Ok(identity) => {
                tab.connection = None;
                tab.pending = None;
                tab.error = None;
                tab.transfer = None;
                tab.notice = None;
                tab.terminal = Terminal::default();
                tab.identity = identity;
                tab.connection = Some(ssh_client::start_with(
                    runtime.handle(),
                    tab.profile.clone(),
                    identity,
                    self.manager.get(identity.session).unwrap().cancellation(),
                    self.known_hosts.clone(),
                    wake(&self.wake),
                ));
                self.selected = Some(identity);
            }
            Err(e) => self.error = Some(format!("無法重新連線：{e:?}")),
        }
    }
    pub fn connect(&mut self) {
        if let Err(e) = self.draft.validate() {
            self.error = Some(e);
            return;
        }
        let Some(runtime) = &self.runtime else {
            self.error = Some("SSH 執行環境未啟動".into());
            return;
        };
        let id = match self
            .manager
            .create(Kind::Ssh)
            .and_then(|id| self.manager.connect(id.session))
        {
            Ok(id) => id,
            Err(e) => {
                self.error = Some(format!("無法建立工作階段：{e:?}"));
                return;
            }
        };
        let connection = ssh_client::start_with(
            runtime.handle(),
            self.draft.clone(),
            id,
            self.manager.get(id.session).unwrap().cancellation(),
            self.known_hosts.clone(),
            wake(&self.wake),
        );
        self.tabs.push(Tab {
            identity: id,
            profile: self.draft.clone(),
            terminal: Terminal::default(),
            connection: Some(connection),
            pending: None,
            error: None,
            transfer: None,
            notice: None,
            last_transfer: None,
        });
        self.selected = Some(id);
    }
    /// Returns true when a connection used its whole budget and more may be queued.
    pub fn poll(&mut self) -> bool {
        let mut more = false;
        let limit = self.poll_time;
        for tab in &mut self.tabs {
            let started = Instant::now();
            let mut notices = 0usize;
            let mut bytes = 0usize;
            loop {
                // Always handle one notice so a zero time budget still progresses.
                if notices > 0
                    && (notices >= POLL_NOTICES
                        || bytes >= POLL_BYTES
                        || started.elapsed() >= limit)
                {
                    more = true;
                    break;
                }
                notices += 1;
                let Some(conn) = &mut tab.connection else {
                    break;
                };
                let notice =
                    match conn.events.try_recv() {
                        Ok(n) => n,
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(_) => {
                            let outcome = conn.completion();
                            if !matches!(outcome, Some(Ok(()))) {
                                let message = outcome
                                    .and_then(Result::err)
                                    .unwrap_or_else(|| "SSH 工作意外結束".into());
                                tab.error = Some(message);
                                let _ = self.manager.apply(Envelope {
                                    identity: tab.identity,
                                    event: Event::State(State::Failed),
                                });
                            } else if self.manager.get(tab.identity.session).is_some_and(|s| {
                                s.state != State::Closed && s.state != State::Failed
                            }) {
                                let _ = self.manager.apply(Envelope {
                                    identity: tab.identity,
                                    event: Event::State(State::Closed),
                                });
                            }
                            tab.connection = None;
                            tab.pending = None;
                            tab.transfer = None;
                            break;
                        }
                    };
                match notice {
                    Notice::Event(event) => {
                        if event.identity != tab.identity {
                            continue;
                        }
                        let closed = matches!(event.event, Event::State(State::Closed));
                        let lifecycle = matches!(event.event, Event::State(_) | Event::Exit(_));
                        if closed
                            && self
                                .manager
                                .get(tab.identity.session)
                                .is_some_and(|s| s.state == State::Closed)
                        {
                            tab.pending = None;
                            continue;
                        }
                        match self.manager.apply(event) {
                            Ok(Some(data)) => match tab.terminal.process(&data) {
                                Ok(replies) => {
                                    bytes += data.len();
                                    if !replies.is_empty()
                                        && let Err(e) = send(
                                            tab,
                                            &self.manager,
                                            replies.into_iter().flatten().collect(),
                                        )
                                    {
                                        tab.error = Some(e);
                                    }
                                }
                                Err(e) => tab.error = Some(e.into()),
                            },
                            Ok(None) => {
                                if lifecycle {
                                    record(&self.manager, tab.identity);
                                }
                            }
                            Err(e) => tab.error = Some(format!("工作階段事件：{e:?}")),
                        }
                        if closed {
                            tab.pending = None;
                            tab.transfer = None;
                        }
                    }
                    Notice::Prompt {
                        identity,
                        kind,
                        text,
                        reply,
                    } => {
                        if identity != tab.identity {
                            continue;
                        }
                        match self.manager.issue_prompt(identity, kind, Instant::now()) {
                            Ok(ticket) => {
                                tab.pending = Some(Pending {
                                    ticket,
                                    text,
                                    reply,
                                    secret: Zeroizing::new(String::new()),
                                })
                            }
                            Err(e) => tab.error = Some(format!("登入提示契約：{e:?}")),
                        }
                    }
                    Notice::Error { identity, message } => {
                        if identity != tab.identity {
                            continue;
                        }
                        let _ = self.manager.apply(Envelope {
                            identity,
                            event: Event::State(State::Failed),
                        });
                        record(&self.manager, identity);
                        tab.error = Some(message);
                        tab.pending = None;
                        tab.transfer = None;
                        tab.connection = None;
                        break;
                    }
                    Notice::Transfer { identity, notice } => {
                        if identity != tab.identity {
                            continue;
                        }
                        crate::workspace_transfer::notice(tab, notice);
                    }
                }
            }
        }
        more
    }
    pub fn answer(&mut self, id: Identity, answer: Answer) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.identity == id) else {
            return;
        };
        let Some(pending) = tab.pending.take() else {
            return;
        };
        match self
            .manager
            .answer_prompt(pending.ticket, answer, Instant::now())
        {
            Ok(answer) => {
                if pending.reply.send(answer).is_err() {
                    tab.error = Some("登入提示已過期".into());
                }
            }
            Err(e) => tab.error = Some(format!("登入提示已取消或過期：{e:?}")),
        }
    }
    pub fn cancel(&mut self, id: Identity) {
        let _ = self.manager.close(id.session);
        record(&self.manager, id);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.identity == id) {
            tab.pending = None;
        }
    }
    pub fn remove(&mut self, id: Identity) {
        if self.manager.remove(id.session).is_ok() {
            self.tabs.retain(|t| t.identity != id);
            if self.selected == Some(id) {
                self.selected = self.tabs.last().map(|t| t.identity);
            }
        }
    }
    pub fn send_selected(&mut self, data: Vec<u8>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| Some(t.identity) == self.selected)
            && let Err(e) = send(tab, &self.manager, data)
        {
            tab.error = Some(e);
        }
    }
    pub fn raw_begin(&mut self, kind: Kind) {
        self.raw_close();
        if self
            .manager
            .get(self.raw.session)
            .is_some_and(|s| s.kind != kind)
        {
            let _ = self.manager.remove(self.raw.session);
            self.raw = self.manager.create(kind).expect("raw slot reserved");
        }
        if let Ok(id) = self.manager.connect(self.raw.session) {
            self.raw = id;
            self.raw_terminal = Terminal::default();
        }
    }
    pub fn raw_state(&mut self, state: State) {
        let _ = self.manager.apply(Envelope {
            identity: self.raw,
            event: Event::State(state),
        });
    }
    pub fn raw_close(&mut self) {
        let _ = self.manager.close(self.raw.session);
        if self
            .manager
            .get(self.raw.session)
            .is_some_and(|s| s.state == State::Closing)
        {
            self.raw_state(State::Closed);
        }
    }
    pub fn raw_data(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        let mut replies = vec![];
        for chunk in data.chunks(8192) {
            if let Ok(Some(data)) = self.manager.apply(Envelope {
                identity: self.raw,
                event: Event::Received(chunk.to_vec()),
            }) {
                let result = self.raw_terminal.process(&data).unwrap_or_default();
                if self.raw_terminal_enabled {
                    replies.extend(result);
                }
            }
        }
        replies
    }
    pub fn snapshots(&self, raw_error: Option<&str>) -> serde_json::Value {
        serde_json::Value::Array(self.manager.iter().map(|s|{
            let tab=self.tabs.iter().find(|t|t.identity==s.identity);
            let terminal=tab.map(|t|&t.terminal).unwrap_or(&self.raw_terminal);
            let (rows,columns)=terminal.screen().size();
            let error=if s.identity==self.raw {raw_error}else{tab.and_then(|t|t.error.as_deref())};
            let transfer=tab.and_then(|t|t.transfer.as_ref()).map(|t|t.snapshot());
            let last_transfer=tab.and_then(|t|t.last_transfer.as_ref()).map(|t|t.snapshot());
            serde_json::json!({"id":s.identity.session.value(),"generation":s.identity.generation,"kind":format!("{:?}",s.kind),"state":format!("{:?}",s.state),"received":s.received,"transmitted":s.sent,"exit_code":s.exit_code,"rows":rows.get(),"columns":columns.get(),"error":error,"transfer":transfer,"last_transfer":last_transfer})
        }).collect())
    }
    pub fn save(&mut self) -> Result<(), String> {
        save_profile(&self.draft)?;
        self.saved = load_profiles()?.profiles;
        Ok(())
    }
}

fn wake(wake: &Option<Wake>) -> Wake {
    wake.clone().unwrap_or_else(|| std::sync::Arc::new(|| {}))
}

fn record(manager: &Manager, id: Identity) {
    if let Some(session) = manager.get(id.session) {
        serial_assistant_rust::layout::log(&format!(
            "SSH pid={} session={} generation={} state={:?} rx={} tx={} exit={:?}",
            std::process::id(),
            id.session.value(),
            id.generation,
            session.state,
            session.received,
            session.sent,
            session.exit_code
        ));
    }
}

fn send(tab: &mut Tab, manager: &Manager, data: Vec<u8>) -> Result<(), String> {
    if data.len() > 64 * 1024 + 12 {
        return Err("輸入超過上限".into());
    }
    let conn = tab.connection.as_ref().ok_or("SSH 已斷線")?;
    let state = manager.get(tab.identity.session).ok_or("工作階段已關閉")?;
    for chunk in data.chunks(8192) {
        state
            .validate_command(&Command::TerminalInput(chunk.to_vec()))
            .map_err(|e| format!("無法發送：{e:?}"))?;
    }
    let count = data.len().div_ceil(8192);
    if count == 0 {
        return Ok(());
    }
    let permits = conn
        .commands
        .try_reserve_many(count)
        .map_err(|_| "發送佇列已滿，未送出此筆輸入")?;
    for (permit, chunk) in permits.zip(data.chunks(8192)) {
        permit.send(Command::TerminalInput(chunk.to_vec()));
    }
    Ok(())
}

fn profile_path() -> PathBuf {
    serial_assistant_rust::layout::root().join("etc/sessions.json")
}
pub fn load_profiles() -> Result<serial_assistant_rust::profiles::Book, String> {
    serial_assistant_rust::profiles::Book::load(&profile_path())
}
fn load_profile() -> Result<Profile, String> {
    Ok(load_profiles()?
        .profiles
        .first()
        .cloned()
        .unwrap_or_default())
}
fn save_profile(profile: &Profile) -> Result<(), String> {
    let mut book = load_profiles()?;
    book.upsert(profile.clone())?;
    book.save(&profile_path())
}
