//! Bounded, lossless mailbox. Rejected events are returned to their producer.
use crate::session::{Cancellation, Envelope, Error, Event};
use std::collections::VecDeque;

const MAX_EVENTS: usize = 128;
const MAX_PAYLOAD: usize = 1024 * 1024;
const MAX_FRAME: usize = 8192;

#[derive(Default)]
pub struct Mailbox {
    queue: VecDeque<Envelope>,
    bytes: usize,
}
impl Mailbox {
    pub fn try_push(&mut self, event: Envelope) -> Result<(), (Error, Envelope)> {
        let size = match &event.event {
            Event::Received(data) => data.len(),
            _ => 0,
        };
        if size > MAX_FRAME {
            return Err((Error::FrameTooLarge, event));
        }
        if self.queue.len() >= MAX_EVENTS || size > MAX_PAYLOAD - self.bytes {
            return Err((Error::Backpressure, event));
        }
        self.bytes += size;
        self.queue.push_back(event);
        Ok(())
    }
    pub fn pop(&mut self) -> Option<Envelope> {
        let event = self.queue.pop_front()?;
        if let Event::Received(data) = &event.event {
            self.bytes -= data.len();
        }
        Some(event)
    }
    pub fn payload_bytes(&self) -> usize {
        self.bytes
    }
    pub fn pending(&self) -> usize {
        self.queue.len()
    }
}

/// One event from each mailbox per round prevents a busy session starving peers.
pub fn round(mailboxes: &mut [Mailbox], cancellation: &Cancellation) -> Vec<Envelope> {
    if cancellation.is_cancelled() {
        return vec![];
    }
    mailboxes.iter_mut().filter_map(Mailbox::pop).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Kind, Manager};
    #[test]
    fn session_contract_backpressure_retains_data_and_cancel_is_independent() {
        let mut manager = Manager::default();
        let identity = manager.create(Kind::Serial).unwrap();
        let mut mailbox = Mailbox::default();
        for _ in 0..128 {
            mailbox
                .try_push(Envelope {
                    identity,
                    event: Event::Received(vec![1; 8192]),
                })
                .unwrap();
        }
        assert_eq!(mailbox.payload_bytes(), 1_048_576);
        let (error, retained) = mailbox
            .try_push(Envelope {
                identity,
                event: Event::Received(vec![9]),
            })
            .unwrap_err();
        assert_eq!(error, Error::Backpressure);
        assert!(matches!(&retained.event, Event::Received(data) if data == &[9]));
        let token = manager.get(identity.session).unwrap().cancellation();
        manager.close(identity.session).unwrap();
        assert!(token.is_cancelled());
        assert_eq!(mailbox.pending(), 128);
        mailbox.pop();
        mailbox.try_push(retained).unwrap();
        assert_eq!(mailbox.payload_bytes(), 127 * 8192 + 1);
    }
    #[test]
    fn session_contract_round_robin_preserves_order_and_peer_progress() {
        let mut manager = Manager::default();
        let a = manager.create(Kind::Serial).unwrap();
        let b = manager.create(Kind::Ssh).unwrap();
        let mut mailboxes = [Mailbox::default(), Mailbox::default()];
        for n in 0..100 {
            mailboxes[0]
                .try_push(Envelope {
                    identity: a,
                    event: Event::Received(vec![n]),
                })
                .unwrap();
        }
        mailboxes[1]
            .try_push(Envelope {
                identity: b,
                event: Event::Received(vec![255]),
            })
            .unwrap();
        let events = round(&mut mailboxes, &Cancellation::default());
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].identity, b);
        assert_eq!(mailboxes[0].pending(), 99);
        let event = mailboxes[0].pop().unwrap();
        assert!(matches!(event.event,Event::Received(data) if data == [1]));
    }
}
