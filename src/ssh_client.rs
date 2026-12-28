//! SSH client integration. Authentication material never enters diagnostic events.
use crate::{
    session::{Cancellation, Command, Envelope, Event, Identity, State},
    session_prompt::{Answer, PromptKind, Trust},
    ssh_transfer::Running,
    zmodem,
    zmodem_detect::{Detector, Hit},
    zmodem_transfer::{Direction, Ending, FileResult, Progress, Request},
};
use russh::{ChannelMsg, client, keys::PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_path: String,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "SSH".into(),
            host: String::new(),
            port: 22,
            user: String::new(),
            key_path: String::new(),
        }
    }
}
impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty()
            || self.host.len() > 253
            || self.user.len() > 128
            || self.name.len() > 256
            || self.key_path.len() > 4096
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | ','))
            || self.port == 0
            || self.user.is_empty()
        {
            return Err("請輸入有效的 SSH 主機、埠與使用者。".into());
        }
        Ok(())
    }
}

pub enum Notice {
    Event(Envelope),
    Prompt {
        identity: Identity,
        kind: PromptKind,
        text: String,
        reply: oneshot::Sender<Answer>,
    },
    Error {
        identity: Identity,
        message: String,
    },
    Transfer {
        identity: Identity,
        notice: TransferNotice,
    },
}

/// ZMODEM file transfer progress; file names stay out of logs and diagnostics.
pub enum TransferNotice {
    /// The remote side started `rz` (Upload) or `sz` (Download) and waits for an answer.
    Offer(Direction),
    Progress(Progress),
    Finished {
        ending: Ending,
        files: Vec<FileResult>,
    },
}

/// Called after every notice so the UI can repaint without polling.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct Outbox {
    events: mpsc::Sender<Notice>,
    wake: Wake,
}
impl Outbox {
    async fn send(&self, notice: Notice) -> Result<(), ()> {
        self.events.send(notice).await.map_err(|_| ())?;
        (self.wake)();
        Ok(())
    }
}

pub struct Connection {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Notice>,
    cancel: Cancellation,
    completion: Arc<Mutex<Option<Result<(), String>>>>,
}
impl Connection {
    pub fn completion(&self) -> Option<Result<(), String>> {
        self.completion
            .lock()
            .ok()
            .and_then(|result| result.clone())
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Handler {
    profile: Profile,
    identity: Identity,
    events: Outbox,
    waiting: Arc<AtomicBool>,
    known_hosts: PathBuf,
}
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Certificate authorities are a separately scoped feature, not plain keys.
        if server_key.certificate().is_some() {
            return Ok(false);
        }
        let key = server_key.public_key();
        match crate::ssh_trust::known(
            &self.profile.host,
            self.profile.port,
            &key,
            &self.known_hosts,
        ) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(_) => return Ok(false),
        }
        emit(
            &self.events,
            self.identity,
            Event::State(State::AwaitingHostTrust),
        )
        .await?;
        self.waiting.store(true, Ordering::Release);
        let text = format!(
            "{}:{}\n{}",
            self.profile.host,
            self.profile.port,
            key.fingerprint(russh::keys::HashAlg::Sha256)
        );
        let result = prompt(&self.events, self.identity, PromptKind::HostTrust, text).await;
        self.waiting.store(false, Ordering::Release);
        match result {
            Ok(Answer::Trust(Trust::Once)) => Ok(true),
            Ok(Answer::Trust(Trust::Remember)) => {
                crate::ssh_trust::remember(
                    &self.profile.host,
                    self.profile.port,
                    &key,
                    &self.known_hosts,
                )?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

async fn emit(events: &Outbox, identity: Identity, event: Event) -> Result<(), russh::Error> {
    events
        .send(Notice::Event(Envelope { identity, event }))
        .await
        .map_err(|_| russh::Error::Disconnect)
}
async fn prompt(
    events: &Outbox,
    identity: Identity,
    kind: PromptKind,
    text: String,
) -> Result<Answer, String> {
    let (reply, receiver) = oneshot::channel();
    events
        .send(Notice::Prompt {
            identity,
            kind,
            text,
            reply,
        })
        .await
        .map_err(|_| "登入提示已取消")?;
    tokio::time::timeout(Duration::from_secs(120), receiver)
        .await
        .map_err(|_| "登入提示逾時")?
        .map_err(|_| "登入提示已取消".into())
}
async fn cancelled(token: Cancellation) {
    while !token.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn start(
    runtime: &tokio::runtime::Handle,
    profile: Profile,
    identity: Identity,
    cancel: Cancellation,
    known_hosts: PathBuf,
) -> Connection {
    start_with(
        runtime,
        profile,
        identity,
        cancel,
        known_hosts,
        Arc::new(|| {}),
    )
}

/// Like [`start`], and calls `wake` after every notice that was delivered.
pub fn start_with(
    runtime: &tokio::runtime::Handle,
    profile: Profile,
    identity: Identity,
    cancel: Cancellation,
    known_hosts: PathBuf,
    wake: Wake,
) -> Connection {
    let (commands, receiver) = mpsc::channel(64);
    let (events, event_receiver) = mpsc::channel(128);
    let events = Outbox { events, wake };
    let token = cancel.clone();
    let completion = Arc::new(Mutex::new(None));
    let finished = completion.clone();
    runtime.spawn(async move {
        let result = tokio::select! { biased;
            _=cancelled(token)=>Ok(()),
            result=run(profile,identity,&events,receiver,known_hosts)=>result,
        };
        if let Ok(mut state) = finished.lock() {
            *state = Some(result.clone());
        }
        let notification = async {
            match result {
                Err(message) => {
                    let _ = events.send(Notice::Error { identity, message }).await;
                }
                Ok(()) => {
                    let _ = emit(&events, identity, Event::State(State::Closed)).await;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_millis(500), notification).await;
    });
    Connection {
        commands,
        events: event_receiver,
        cancel,
        completion,
    }
}

async fn run(
    profile: Profile,
    identity: Identity,
    events: &Outbox,
    mut commands: mpsc::Receiver<Command>,
    known_hosts: PathBuf,
) -> Result<(), String> {
    profile.validate()?;
    let waiting = Arc::new(AtomicBool::new(false));
    let handler = Handler {
        profile: profile.clone(),
        identity,
        events: events.clone(),
        waiting: waiting.clone(),
        known_hosts,
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let connecting = client::connect(config, (profile.host.as_str(), profile.port), handler);
    tokio::pin!(connecting);
    let mut active = Duration::ZERO;
    let mut interval = tokio::time::interval(Duration::from_millis(100));
    let mut session = loop {
        tokio::select! {
            result=&mut connecting=>break result.map_err(|_|"SSH 連線、握手或主機識別驗證失敗。")?,
        _=interval.tick()=>{
            if !waiting.load(Ordering::Acquire) { active+=Duration::from_millis(100); }
            if active>=Duration::from_secs(15) { return Err("SSH 連線／握手逾時。".into()); }
        }
        }
    };
    emit(events, identity, Event::State(State::Authenticating))
        .await
        .map_err(|_| "連線已取消")?;
    let description = if profile.key_path.is_empty() {
        "密碼"
    } else {
        "私鑰 passphrase（未加密請留空）"
    };
    let answer = prompt(
        events,
        identity,
        PromptKind::Credentials,
        format!("{}@{}\n{description}", profile.user, profile.host),
    )
    .await?;
    let Answer::Credentials(secret) = answer else {
        return Err("登入已取消。".into());
    };
    let authenticated = if profile.key_path.is_empty() {
        let result = tokio::time::timeout(
            Duration::from_secs(15),
            session.authenticate_password(&profile.user, secret.expose()),
        )
        .await
        .map_err(|_| "SSH 驗證逾時")?
        .map_err(|_| "SSH 密碼驗證失敗")?
        .success();
        drop(secret);
        result
    } else {
        let key_path = profile.key_path.clone();
        let loading = tokio::task::spawn_blocking(move || {
            let metadata = std::fs::metadata(&key_path).map_err(|_| ())?;
            if !metadata.is_file() || metadata.len() > 1024 * 1024 {
                return Err(());
            }
            russh::keys::load_secret_key(
                &key_path,
                if secret.expose().is_empty() {
                    None
                } else {
                    Some(secret.expose())
                },
            )
            .map_err(|_| ())
        });
        let key = tokio::time::timeout(Duration::from_secs(15), loading)
            .await
            .map_err(|_| "金鑰讀取逾時")?
            .map_err(|_| "金鑰讀取工作失敗")?
            .map_err(|_| "無法讀取私鑰，或 passphrase 不正確")?;
        let hash = tokio::time::timeout(Duration::from_secs(15), session.best_supported_rsa_hash())
            .await
            .map_err(|_| "伺服器驗證能力查詢逾時")?
            .map_err(|_| "無法取得伺服器驗證能力")?
            .flatten();
        tokio::time::timeout(
            Duration::from_secs(15),
            session.authenticate_publickey(
                &profile.user,
                russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            ),
        )
        .await
        .map_err(|_| "SSH 驗證逾時")?
        .map_err(|_| "SSH 金鑰驗證失敗")?
        .success()
    };
    if !authenticated {
        return Err("SSH 驗證被拒絕，或伺服器要求未支援的驗證方式。".into());
    }
    emit(events, identity, Event::State(State::OpeningPty))
        .await
        .map_err(|_| "連線已取消")?;
    let mut channel = tokio::time::timeout(Duration::from_secs(15), session.channel_open_session())
        .await
        .map_err(|_| "SSH channel 逾時")?
        .map_err(|_| "SSH channel 開啟失敗")?;
    channel
        .request_pty(true, "xterm-256color", 80, 24, 0, 0, &[])
        .await
        .map_err(|_| "PTY 請求失敗")?;
    let mut early_data = vec![];
    expect_success(&mut channel, &mut early_data).await?;
    channel
        .request_shell(true)
        .await
        .map_err(|_| "Shell 請求失敗")?;
    expect_success(&mut channel, &mut early_data).await?;
    emit(events, identity, Event::State(State::Ready))
        .await
        .map_err(|_| "連線已取消")?;
    for data in early_data {
        emit(events, identity, Event::Received(data))
            .await
            .map_err(|_| "連線已取消")?;
    }
    let exit = interact(&mut channel, events, identity, &mut commands).await?;
    if let Some(code) = exit {
        emit(events, identity, Event::Exit(code))
            .await
            .map_err(|_| "連線已取消")?;
    }
    let _ = session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    Ok(())
}

/// How long an unanswered offer is kept before it is declined.
const OFFER_WAIT: Duration = Duration::from_secs(60);
/// How long half of a possible ZMODEM header is withheld from the terminal.
const HOLD: Duration = Duration::from_millis(50);

enum Mode {
    Terminal,
    Offered {
        hit: Hit,
        deadline: tokio::time::Instant,
    },
    Transferring {
        running: Running,
        /// One received chunk waiting for room in the engine queue.
        pending: Option<Vec<u8>>,
        /// The engine closed its output queue.
        drained: bool,
    },
}

fn sized(columns: u16, rows: u16) -> bool {
    (1..=300).contains(&columns) && (1..=200).contains(&rows)
}
async fn resize(
    channel: &russh::Channel<client::Msg>,
    columns: u16,
    rows: u16,
) -> Result<(), String> {
    channel
        .window_change(columns.into(), rows.into(), 0, 0)
        .await
        .map_err(|_| "SSH 尺寸更新失敗".into())
}
async fn write(channel: &russh::Channel<client::Msg>, data: &[u8]) -> Result<(), String> {
    channel.data(data).await.map_err(|_| "SSH 寫入失敗".into())
}
async fn received(events: &Outbox, identity: Identity, data: &[u8]) -> Result<(), String> {
    for chunk in data.chunks(8192) {
        emit(events, identity, Event::Received(chunk.to_vec()))
            .await
            .map_err(|_| "連線已取消")?;
    }
    Ok(())
}
async fn transfer(
    events: &Outbox,
    identity: Identity,
    notice: TransferNotice,
) -> Result<(), String> {
    events
        .send(Notice::Transfer { identity, notice })
        .await
        .map_err(|_| "連線已取消".into())
}
/// Tells the remote program to give up and reports the offer as cancelled.
async fn decline(
    channel: &russh::Channel<client::Msg>,
    events: &Outbox,
    identity: Identity,
) -> Result<(), String> {
    write(channel, &zmodem::ABORT).await?;
    transfer(
        events,
        identity,
        TransferNotice::Finished {
            ending: Ending::Cancelled,
            files: vec![],
        },
    )
    .await
}
fn begin(request: Request, initial: Vec<u8>, events: &Outbox, identity: Identity) -> Mode {
    let outbox = events.clone();
    let running = crate::ssh_transfer::spawn(
        request,
        initial,
        // Progress is advisory: a full queue drops it instead of stalling the engine.
        Box::new(move |progress| {
            let notice = Notice::Transfer {
                identity,
                notice: TransferNotice::Progress(progress),
            };
            if outbox.events.try_send(notice).is_ok() {
                (outbox.wake)();
            }
        }),
    );
    Mode::Transferring {
        running,
        pending: None,
        drained: false,
    }
}

const UNSUPPORTED: &str = "SSH 不接受原始訊框或串口訊號操作。";

/// Terminal traffic, ZMODEM offers and transfers of an open shell channel.
/// Returns the remote exit status, if one was reported.
async fn interact(
    channel: &mut russh::Channel<client::Msg>,
    events: &Outbox,
    identity: Identity,
    commands: &mut mpsc::Receiver<Command>,
) -> Result<Option<u32>, String> {
    let mut detector = Detector::default();
    let mut mode = Mode::Terminal;
    let mut exit = None;
    loop {
        let mut next = None;
        match &mut mode {
            Mode::Terminal => tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::TerminalInput(data)) if data.len() <= 8192 => {
                        write(channel, &data).await?;
                        emit(events, identity, Event::Sent(data.len())).await.map_err(|_| "連線已取消")?;
                    }
                    Some(Command::Resize { columns, rows }) if sized(columns, rows) => {
                        resize(channel, columns, rows).await?;
                    }
                    // Transfer answers only mean something while a transfer is offered.
                    Some(Command::Upload(_) | Command::Download(_) | Command::CancelTransfer) => {}
                    None => break,
                    _ => return Err(UNSUPPORTED.into()),
                },
                message = channel.wait() => match message {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        let scan = detector.feed(&data);
                        received(events, identity, &scan.passthrough).await?;
                        if let Some(hit) = scan.hit {
                            transfer(events, identity, TransferNotice::Offer(hit.direction)).await?;
                            next = Some(Mode::Offered {
                                hit,
                                deadline: tokio::time::Instant::now() + OFFER_WAIT,
                            });
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                    Some(ChannelMsg::Close) | None => break,
                    _ => {}
                },
                _ = tokio::time::sleep(HOLD), if detector.pending() => {
                    let held = detector.flush();
                    received(events, identity, &held).await?;
                }
            },
            Mode::Offered { hit, deadline } => tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Upload(paths)) if hit.direction == Direction::Upload => {
                        next = Some(begin(Request::Upload(paths), std::mem::take(&mut hit.rest), events, identity));
                    }
                    Some(Command::Download(directory)) if hit.direction == Direction::Download => {
                        next = Some(begin(Request::Download(directory), std::mem::take(&mut hit.rest), events, identity));
                    }
                    // A cancel, or an answer that does not match what the remote side asked for.
                    Some(Command::Upload(_) | Command::Download(_) | Command::CancelTransfer) => {
                        decline(channel, events, identity).await?;
                        next = Some(Mode::Terminal);
                    }
                    Some(Command::Resize { columns, rows }) if sized(columns, rows) => {
                        resize(channel, columns, rows).await?;
                    }
                    Some(Command::TerminalInput(_)) => {}
                    None => break,
                    _ => return Err(UNSUPPORTED.into()),
                },
                message = channel.wait() => match message {
                    // The remote program repeats its header while it waits; the first one is kept.
                    Some(ChannelMsg::Data { .. }) | Some(ChannelMsg::ExtendedData { .. }) => {}
                    Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                    Some(ChannelMsg::Close) | None => break,
                    _ => {}
                },
                _ = tokio::time::sleep_until(*deadline) => {
                    decline(channel, events, identity).await?;
                    next = Some(Mode::Terminal);
                }
            },
            Mode::Transferring {
                running,
                pending,
                drained,
            } => tokio::select! {
                outcome = &mut running.task => {
                    let mut outcome = outcome.map_err(|_| "檔案傳輸工作意外結束")?;
                    // The engine's last words (ZFIN, OO or the abort sequence) may still be queued.
                    while let Ok(bytes) = running.from_engine.try_recv() {
                        write(channel, &bytes).await?;
                    }
                    if let Some(bytes) = pending.take() {
                        outcome.leftover.extend(bytes);
                    }
                    emit(events, identity, Event::Counted { received: outcome.wire_in, sent: outcome.wire_out })
                        .await
                        .map_err(|_| "連線已取消")?;
                    transfer(events, identity, TransferNotice::Finished { ending: outcome.ending, files: outcome.files }).await?;
                    received(events, identity, &outcome.leftover).await?;
                    next = Some(Mode::Terminal);
                }
                // Reserving instead of sending keeps the other branches served while
                // the engine queue is full; a plain send here could deadlock both ways.
                permit = running.to_engine.reserve(), if pending.is_some() => match permit {
                    Ok(permit) => {
                        if let Some(bytes) = pending.take() {
                            permit.send(bytes);
                        }
                    }
                    // The engine has finished; the task branch returns the bytes to the terminal.
                    Err(_) => tokio::task::yield_now().await,
                },
                message = channel.wait(), if pending.is_none() => match message {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        *pending = Some(data.to_vec());
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                    Some(ChannelMsg::Close) | None => {
                        running.cancel.store(true, Ordering::Release);
                        break;
                    }
                    _ => {}
                },
                bytes = running.from_engine.recv(), if !*drained => match bytes {
                    Some(mut bytes) => {
                        // Join what is ready so many small frames share one SSH packet.
                        while bytes.len() < 32 * 1024
                            && let Ok(more) = running.from_engine.try_recv()
                        {
                            bytes.extend(more);
                        }
                        write(channel, &bytes).await?;
                    }
                    None => *drained = true,
                },
                command = commands.recv() => match command {
                    Some(Command::CancelTransfer) => running.cancel.store(true, Ordering::Release),
                    Some(Command::Resize { columns, rows }) if sized(columns, rows) => {
                        resize(channel, columns, rows).await?;
                    }
                    // Keystrokes would corrupt the protocol stream.
                    Some(Command::TerminalInput(_) | Command::Upload(_) | Command::Download(_)) => {}
                    None => {
                        running.cancel.store(true, Ordering::Release);
                        break;
                    }
                    _ => return Err(UNSUPPORTED.into()),
                },
            },
        }
        if let Some(mode_next) = next {
            mode = mode_next;
        }
    }
    Ok(exit)
}

async fn expect_success(
    channel: &mut russh::Channel<client::Msg>,
    early: &mut Vec<Vec<u8>>,
) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut total: usize = early.iter().map(Vec::len).sum();
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(()),
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    total += data.len();
                    if total > 1024 * 1024 {
                        return Err("PTY啟動輸出超過1MiB".into());
                    }
                    for chunk in data.chunks(8192) {
                        early.push(chunk.to_vec());
                    }
                }
                Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::Eof) | None => {
                    return Err("伺服器拒絕 PTY／shell 請求。".into());
                }
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "PTY／shell 請求逾時")?
}
