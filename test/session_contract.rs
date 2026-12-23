use serial_assistant_rust::{
    session::{Envelope, Error, Event, Identity, Kind, Manager, State},
    session_mailbox::Mailbox,
};
use std::collections::VecDeque;

/// Virtual time drives deterministic fragmentation, delay, failure and pressure.
struct Scripted {
    identity: Identity,
    steps: VecDeque<(u64, Event)>,
}
impl Scripted {
    fn pump(&mut self, now: u64, target: &mut Mailbox) {
        while self.steps.front().is_some_and(|(at, _)| *at <= now) {
            let (at, event) = self.steps.pop_front().unwrap();
            if let Err((Error::Backpressure, envelope)) = target.try_push(Envelope {
                identity: self.identity,
                event,
            }) {
                self.steps.push_front((at, envelope.event));
                break;
            }
        }
    }
}
#[test]
fn session_contract_scripted_fragments_delay_faults_and_backpressure() {
    let mut manager = Manager::default();
    let raw = manager.create(Kind::Serial).unwrap();
    let ssh = manager.create(Kind::Ssh).unwrap();
    let raw = manager.connect(raw.session).unwrap();
    let ssh = manager.connect(ssh.session).unwrap();
    let mut a = Scripted {
        identity: raw,
        steps: VecDeque::from([
            (0, Event::State(State::Ready)),
            (5, Event::Received(vec![0xe7])),
            (10, Event::Received(vec![0xb9, 0x81])),
            (15, Event::State(State::Failed)),
        ]),
    };
    let mut b = Scripted {
        identity: ssh,
        steps: VecDeque::from([
            (0, Event::State(State::Authenticating)),
            (1, Event::State(State::OpeningPty)),
            (2, Event::State(State::Ready)),
            (20, Event::Received(b"alive".to_vec())),
        ]),
    };
    let mut qa = Mailbox::default();
    let mut qb = Mailbox::default();
    let mut received = vec![];
    for time in 0..=20 {
        a.pump(time, &mut qa);
        b.pump(time, &mut qb);
        for queue in [&mut qa, &mut qb] {
            if let Some(event) = queue.pop()
                && let Some(bytes) = manager.apply(event).unwrap()
            {
                received.extend(bytes);
            }
        }
        if time == 4 {
            assert_eq!(manager.get(raw.session).unwrap().received, 0);
        }
    }
    assert_eq!(received, "繁alive".as_bytes());
    assert_eq!(manager.get(raw.session).unwrap().state, State::Failed);
    assert_eq!(manager.get(ssh.session).unwrap().state, State::Ready);
    let mut producer = Scripted {
        identity: ssh,
        steps: (0..256)
            .map(|n| (0, Event::Received(vec![n as u8; 8192])))
            .collect(),
    };
    producer.pump(0, &mut qb);
    assert_eq!(qb.payload_bytes(), 1024 * 1024);
    assert_eq!(producer.steps.len(), 128);
    let mut fragments = vec![];
    while !producer.steps.is_empty() || qb.pending() > 0 {
        if let Some(event) = qb.pop()
            && let Some(data) = manager.apply(event).unwrap()
        {
            fragments.push(data[0]);
        }
        producer.pump(0, &mut qb);
    }
    assert_eq!(fragments, (0..256).map(|n| n as u8).collect::<Vec<_>>());
}
