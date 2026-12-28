//! Transport-independent session ownership. No UI, credentials or network I/O.
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionId(u64);
impl SessionId {
    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub session: SessionId,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Serial,
    TcpClient,
    TcpServer,
    Udp,
    Ssh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Disconnected,
    Connecting,
    Listening,
    AwaitingHostTrust,
    Authenticating,
    OpeningPty,
    Ready,
    Closing,
    Closed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnknownSession,
    StaleGeneration,
    InvalidTransition,
    Limit,
    Overflow,
    FrameTooLarge,
    NotReady,
    Unsupported,
    Backpressure,
}

#[derive(Debug)]
pub enum Event {
    State(State),
    Received(Vec<u8>),
    Sent(usize),
    Exit(u32),
    /// Traffic of a file transfer: counted, never shown or logged.
    Counted {
        received: u64,
        sent: u64,
    },
}
#[derive(Debug)]
pub struct Envelope {
    pub identity: Identity,
    pub event: Event,
}

/// This channel deliberately excludes authentication/host trust responses.
#[derive(Debug)]
pub enum Command {
    TerminalInput(Vec<u8>),
    RawFrame(Vec<u8>),
    Resize {
        columns: u16,
        rows: u16,
    },
    Signals {
        dtr: bool,
        rts: bool,
    },
    /// Answers to a ZMODEM offer. They carry local paths: never format with `{:?}` into logs.
    Upload(Vec<PathBuf>),
    Download(PathBuf),
    CancelTransfer,
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub struct Session {
    pub identity: Identity,
    pub kind: Kind,
    pub state: State,
    pub received: u64,
    pub sent: u64,
    pub exit_code: Option<u32>,
    cancellation: Cancellation,
}

impl Session {
    pub fn cancellation(&self) -> Cancellation {
        self.cancellation.clone()
    }
    pub fn validate_command(&self, command: &Command) -> Result<(), Error> {
        if self.state != State::Ready {
            return Err(Error::NotReady);
        }
        match command {
            Command::RawFrame(_) if self.kind == Kind::Ssh => Err(Error::Unsupported),
            Command::Signals { .. } if self.kind != Kind::Serial => Err(Error::Unsupported),
            Command::Resize { columns: 0, .. } | Command::Resize { rows: 0, .. } => {
                Err(Error::Unsupported)
            }
            Command::Resize { columns, rows } if *columns > 300 || *rows > 200 => {
                Err(Error::Unsupported)
            }
            Command::TerminalInput(data) | Command::RawFrame(data) if data.len() > 8192 => {
                Err(Error::FrameTooLarge)
            }
            Command::Upload(_) | Command::Download(_) | Command::CancelTransfer
                if self.kind == Kind::Udp =>
            {
                Err(Error::Unsupported)
            }
            Command::Upload(paths) if paths.is_empty() || paths.len() > 64 => {
                Err(Error::Unsupported)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Default)]
pub struct Manager {
    next_id: u64,
    pub(crate) sessions: BTreeMap<SessionId, Session>,
    pub(crate) prompts: crate::session_prompt::Prompts,
    selected: Option<SessionId>,
}

impl Manager {
    pub fn create(&mut self, kind: Kind) -> Result<Identity, Error> {
        if self.sessions.len() >= 8 {
            return Err(Error::Limit);
        }
        self.next_id = self.next_id.checked_add(1).ok_or(Error::Overflow)?;
        let identity = Identity {
            session: SessionId(self.next_id),
            generation: 0,
        };
        self.sessions.insert(
            identity.session,
            Session {
                identity,
                kind,
                state: State::Disconnected,
                received: 0,
                sent: 0,
                exit_code: None,
                cancellation: Cancellation::default(),
            },
        );
        if self.selected.is_none() {
            self.selected = Some(identity.session);
        }
        Ok(identity)
    }
    pub fn get(&self, id: SessionId) -> Option<&Session> {
        self.sessions.get(&id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }
    pub fn selected(&self) -> Option<SessionId> {
        self.selected
    }
    pub fn select(&mut self, id: SessionId) -> Result<(), Error> {
        if !self.sessions.contains_key(&id) {
            return Err(Error::UnknownSession);
        }
        self.selected = Some(id);
        Ok(())
    }
    pub fn connect(&mut self, id: SessionId) -> Result<Identity, Error> {
        let session = self.sessions.get_mut(&id).ok_or(Error::UnknownSession)?;
        if !matches!(
            session.state,
            State::Disconnected | State::Closed | State::Failed
        ) {
            return Err(Error::InvalidTransition);
        }
        let next = session
            .identity
            .generation
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        session.cancellation.cancel();
        session.cancellation = Cancellation::default();
        session.identity.generation = next;
        session.state = State::Connecting;
        session.received = 0;
        session.sent = 0;
        session.exit_code = None;
        self.prompts.invalidate(id);
        Ok(session.identity)
    }
    pub fn close(&mut self, id: SessionId) -> Result<(), Error> {
        self.prompts.invalidate(id);
        let session = self.sessions.get_mut(&id).ok_or(Error::UnknownSession)?;
        session.cancellation.cancel();
        if !matches!(session.state, State::Closed | State::Failed) {
            session.state = if session.state == State::Disconnected {
                State::Closed
            } else {
                State::Closing
            };
        }
        Ok(())
    }
    pub fn remove(&mut self, id: SessionId) -> Result<(), Error> {
        let session = self.sessions.get(&id).ok_or(Error::UnknownSession)?;
        if !matches!(
            session.state,
            State::Closed | State::Failed | State::Disconnected
        ) {
            return Err(Error::InvalidTransition);
        }
        session.cancellation.cancel();
        self.sessions.remove(&id);
        self.prompts.invalidate(id);
        if self.selected == Some(id) {
            self.selected = self.sessions.keys().next().copied();
        }
        Ok(())
    }
    pub fn apply(&mut self, envelope: Envelope) -> Result<Option<Vec<u8>>, Error> {
        let session = self
            .sessions
            .get_mut(&envelope.identity.session)
            .ok_or(Error::UnknownSession)?;
        if session.identity != envelope.identity {
            return Err(Error::StaleGeneration);
        }
        match envelope.event {
            Event::State(next) => {
                if !transition(session.kind, session.state, next) {
                    return Err(Error::InvalidTransition);
                }
                session.state = next;
                if matches!(next, State::Closed | State::Failed) {
                    session.cancellation.cancel();
                    self.prompts.invalidate(envelope.identity.session);
                }
            }
            Event::Received(data) => {
                if session.state != State::Ready {
                    return Err(Error::NotReady);
                }
                if data.len() > 8192 {
                    return Err(Error::FrameTooLarge);
                }
                session.received = session
                    .received
                    .checked_add(data.len() as u64)
                    .ok_or(Error::Overflow)?;
                return Ok(Some(data));
            }
            Event::Sent(count) => {
                if session.state != State::Ready {
                    return Err(Error::NotReady);
                }
                session.sent = session
                    .sent
                    .checked_add(count as u64)
                    .ok_or(Error::Overflow)?;
            }
            Event::Exit(code) => {
                if !matches!(session.state, State::Ready | State::Closing)
                    || session.exit_code.is_some()
                {
                    return Err(Error::InvalidTransition);
                }
                session.exit_code = Some(code);
                session.state = State::Closed;
                session.cancellation.cancel();
            }
            Event::Counted { received, sent } => {
                if session.state != State::Ready {
                    return Err(Error::NotReady);
                }
                let received = session
                    .received
                    .checked_add(received)
                    .ok_or(Error::Overflow)?;
                session.sent = session.sent.checked_add(sent).ok_or(Error::Overflow)?;
                session.received = received;
            }
        }
        Ok(None)
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.cancellation.cancel();
        }
    }
}

fn transition(kind: Kind, from: State, to: State) -> bool {
    use State::*;
    if matches!(from, Closed | Failed) {
        return false;
    }
    if to == Closing {
        return true;
    }
    if to == Failed {
        return from != Disconnected;
    }
    if to == Closed {
        return matches!(from, Closing | Ready | Listening);
    }
    match kind {
        Kind::Ssh => matches!(
            (from, to),
            (Connecting, AwaitingHostTrust | Authenticating)
                | (AwaitingHostTrust, Authenticating)
                | (Authenticating, OpeningPty)
                | (OpeningPty, Ready)
        ),
        Kind::TcpServer => matches!(
            (from, to),
            (Connecting, Listening) | (Listening, Ready) | (Ready, Listening)
        ),
        _ => matches!((from, to), (Connecting, Ready)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(m: &mut Manager, id: Identity, state: State) -> Result<(), Error> {
        m.apply(Envelope {
            identity: id,
            event: Event::State(state),
        })
        .map(|_| ())
    }
    #[test]
    fn session_contract_isolation_and_stale_events() {
        let mut m = Manager::default();
        let a = m.create(Kind::Serial).unwrap();
        let b = m.create(Kind::Ssh).unwrap();
        let a = m.connect(a.session).unwrap();
        let b = m.connect(b.session).unwrap();
        state(&mut m, a, State::Ready).unwrap();
        assert_eq!(
            state(&mut m, b, State::Ready),
            Err(Error::InvalidTransition)
        );
        for s in [
            State::AwaitingHostTrust,
            State::Authenticating,
            State::OpeningPty,
            State::Ready,
        ] {
            state(&mut m, b, s).unwrap();
        }
        m.apply(Envelope {
            identity: a,
            event: Event::Received(vec![1, 2, 3]),
        })
        .unwrap();
        assert_eq!(m.get(a.session).unwrap().received, 3);
        assert_eq!(m.get(b.session).unwrap().received, 0);
        let cancelled = m.get(a.session).unwrap().cancellation();
        m.close(a.session).unwrap();
        m.close(a.session).unwrap();
        assert!(cancelled.is_cancelled());
        assert!(!m.get(b.session).unwrap().cancellation().is_cancelled());
        state(&mut m, a, State::Closed).unwrap();
        let new = m.connect(a.session).unwrap();
        for event in [
            Event::State(State::Ready),
            Event::Received(vec![9]),
            Event::State(State::Failed),
        ] {
            assert_eq!(
                m.apply(Envelope { identity: a, event }),
                Err(Error::StaleGeneration)
            );
        }
        assert_ne!(new, a);
        assert_eq!(m.get(a.session).unwrap().received, 0);
    }
    #[test]
    fn session_contract_limits_capabilities_and_deletion() {
        let mut m = Manager::default();
        let id = m.create(Kind::Ssh).unwrap();
        let id = m.connect(id.session).unwrap();
        for s in [State::Authenticating, State::OpeningPty, State::Ready] {
            state(&mut m, id, s).unwrap();
        }
        let session = m.get(id.session).unwrap();
        assert_eq!(
            session.validate_command(&Command::RawFrame(vec![1])),
            Err(Error::Unsupported)
        );
        assert_eq!(
            session.validate_command(&Command::Signals {
                dtr: true,
                rts: true
            }),
            Err(Error::Unsupported)
        );
        assert_eq!(
            session.validate_command(&Command::TerminalInput(vec![0; 8193])),
            Err(Error::FrameTooLarge)
        );
        assert_eq!(m.remove(id.session), Err(Error::InvalidTransition));
        m.close(id.session).unwrap();
        state(&mut m, id, State::Closed).unwrap();
        m.remove(id.session).unwrap();
        let next = m.create(Kind::Serial).unwrap();
        assert_ne!(next.session, id.session);
        for _ in 0..7 {
            m.create(Kind::Serial).unwrap();
        }
        assert_eq!(m.create(Kind::Ssh), Err(Error::Limit));
        assert_eq!(m.select(id.session), Err(Error::UnknownSession));
    }
}
