//! Authentication is a separate typed path, never a generic input event.
use crate::session::{Error, Identity, Kind, Manager, SessionId, State};
use std::{
    collections::BTreeMap,
    fmt,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub struct Secret(Zeroizing<String>);
impl Secret {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    HostTrust,
    Credentials,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub identity: Identity,
    pub request_id: u64,
    pub kind: PromptKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Once,
    Remember,
    Reject,
}
#[derive(Debug)]
pub enum Answer {
    Trust(Trust),
    Credentials(Secret),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptError {
    Session(Error),
    WrongRequest,
    Expired,
    WrongAnswer,
}

struct Pending {
    ticket: Ticket,
    expires: Instant,
}
#[derive(Default)]
pub struct Prompts {
    next_id: u64,
    pending: BTreeMap<SessionId, Pending>,
}
impl Prompts {
    pub(crate) fn invalidate(&mut self, id: SessionId) {
        self.pending.remove(&id);
    }
}

impl Manager {
    pub fn issue_prompt(
        &mut self,
        identity: Identity,
        kind: PromptKind,
        now: Instant,
    ) -> Result<Ticket, PromptError> {
        self.validate_prompt_session(identity, kind)?;
        if self.prompts.pending.contains_key(&identity.session) {
            return Err(PromptError::WrongRequest);
        }
        let request_id = self
            .prompts
            .next_id
            .checked_add(1)
            .ok_or(PromptError::Session(Error::Overflow))?;
        let ticket = Ticket {
            identity,
            request_id,
            kind,
        };
        self.prompts.next_id = request_id;
        self.prompts.pending.insert(
            identity.session,
            Pending {
                ticket,
                expires: now + Duration::from_secs(120),
            },
        );
        Ok(ticket)
    }

    /// Ownership moves only after all identity, phase, expiry and type checks.
    /// Invalid replies are dropped, including their zeroizing secret payload.
    pub fn answer_prompt(
        &mut self,
        ticket: Ticket,
        answer: Answer,
        now: Instant,
    ) -> Result<Answer, PromptError> {
        self.validate_prompt_session(ticket.identity, ticket.kind)?;
        let pending = self
            .prompts
            .pending
            .get(&ticket.identity.session)
            .ok_or(PromptError::WrongRequest)?;
        if pending.ticket != ticket {
            return Err(PromptError::WrongRequest);
        }
        if now >= pending.expires {
            self.prompts.invalidate(ticket.identity.session);
            return Err(PromptError::Expired);
        }
        if !matches!(
            (&answer, ticket.kind),
            (Answer::Trust(_), PromptKind::HostTrust)
                | (Answer::Credentials(_), PromptKind::Credentials)
        ) {
            return Err(PromptError::WrongAnswer);
        }
        self.prompts.invalidate(ticket.identity.session);
        Ok(answer)
    }

    fn validate_prompt_session(
        &self,
        identity: Identity,
        kind: PromptKind,
    ) -> Result<(), PromptError> {
        let session = self
            .get(identity.session)
            .ok_or(PromptError::Session(Error::UnknownSession))?;
        if session.identity != identity {
            return Err(PromptError::Session(Error::StaleGeneration));
        }
        if session.kind != Kind::Ssh || session.cancellation().is_cancelled() {
            return Err(PromptError::Session(Error::NotReady));
        }
        let expected = match kind {
            PromptKind::HostTrust => State::AwaitingHostTrust,
            PromptKind::Credentials => State::Authenticating,
        };
        if session.state != expected {
            return Err(PromptError::Session(Error::InvalidTransition));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Envelope, Event};
    fn phase(m: &mut Manager, id: Identity, state: State) {
        m.apply(Envelope {
            identity: id,
            event: Event::State(state),
        })
        .unwrap();
    }
    #[test]
    fn prompts_are_one_shot_typed_and_isolated() {
        let mut m = Manager::default();
        let a = m.create(Kind::Ssh).unwrap();
        let b = m.create(Kind::Ssh).unwrap();
        let a = m.connect(a.session).unwrap();
        let b = m.connect(b.session).unwrap();
        phase(&mut m, a, State::AwaitingHostTrust);
        phase(&mut m, b, State::Authenticating);
        let now = Instant::now();
        let ta = m.issue_prompt(a, PromptKind::HostTrust, now).unwrap();
        let tb = m.issue_prompt(b, PromptKind::Credentials, now).unwrap();
        let forged = Ticket { identity: b, ..ta };
        assert!(
            m.answer_prompt(forged, Answer::Trust(Trust::Once), now)
                .is_err()
        );
        assert!(matches!(
            m.answer_prompt(
                ta,
                Answer::Credentials(Secret::new("do-not-log".into())),
                now
            ),
            Err(PromptError::WrongAnswer)
        ));
        assert!(m.answer_prompt(ta, Answer::Trust(Trust::Once), now).is_ok());
        assert!(matches!(
            m.answer_prompt(ta, Answer::Trust(Trust::Remember), now),
            Err(PromptError::WrongRequest)
        ));
        let answer = m
            .answer_prompt(
                tb,
                Answer::Credentials(Secret::new("test-secret".into())),
                now,
            )
            .unwrap();
        assert!(!format!("{answer:?}").contains("test-secret"));
    }
    #[test]
    fn expired_closed_and_reconnected_prompts_cannot_authenticate() {
        let mut m = Manager::default();
        let id = m.create(Kind::Ssh).unwrap();
        let id = m.connect(id.session).unwrap();
        phase(&mut m, id, State::Authenticating);
        let now = Instant::now();
        let t = m.issue_prompt(id, PromptKind::Credentials, now).unwrap();
        assert!(matches!(
            m.answer_prompt(
                t,
                Answer::Credentials(Secret::new("s".into())),
                now + Duration::from_secs(120)
            ),
            Err(PromptError::Expired)
        ));
        let t = m.issue_prompt(id, PromptKind::Credentials, now).unwrap();
        m.close(id.session).unwrap();
        phase(&mut m, id, State::Closed);
        let new = m.connect(id.session).unwrap();
        phase(&mut m, new, State::Authenticating);
        assert!(matches!(
            m.answer_prompt(t, Answer::Credentials(Secret::new("s".into())), now),
            Err(PromptError::Session(Error::StaleGeneration))
        ));
        assert!(m.issue_prompt(new, PromptKind::Credentials, now).is_ok());
    }
}
