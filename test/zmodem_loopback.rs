//! ZMODEM engine tests: scripted peers check the exact bytes on the wire,
//! then both engines talk to each other over clean and faulty links.
use serial_assistant_rust::{
    zmodem::{self, Encoding, Header, encode_data, encode_header},
    zmodem_files::{DiskSink, DiskSource},
    zmodem_receive::receive_files,
    zmodem_send::send_files,
    zmodem_transfer::{Ending, FileStatus, Link, Outcome, Timing},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[path = "support/zmodem.rs"]
mod support;
use support::{Files, MemorySink, MemorySource, QueueLink, Store, pipe, pipe_with};

const WAIT: Duration = Duration::from_secs(5);
const HEX_ZRQINIT: &str = "2a2a184230303030303030303030303030300d8a11";
const HEX_ZRINIT: &str = "2a2a184230313030303030303233626535300d8a11";
const HEX_ZRPOS_0: &str = "2a2a184230393030303030303030613837630d8a11";
const HEX_ZFIN: &str = "2a2a184230383030303030303030303232640d8a";
const HEX_ZSKIP: &str = "2a2a184230353030303030303030323335370d8a11";
const BIN32_ZFILE: &str = "2a184304000000014b61a544";
const BIN16_ZFILE: &str = "2a184104000000019927";
const BIN32_ZDATA_0: &str = "2a18430a00000000bcef928c";
const BIN16_ZDATA_0: &str = "2a18410a0000000046ae";
const BIN32_ZEOF_5: &str = "2a18430b050000003e362c86";
const HELLO_32: &str = "68656c6c6f186854308695";
const HELLO_16: &str = "68656c6c6f18686681";
const INFO_32: &str = "612e747874003520302031303036343420302031203500186b68de178b";

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}
fn join(parts: &[&str]) -> Vec<u8> {
    parts.iter().flat_map(|part| unhex(part)).collect()
}
fn header(kind: u8, data: [u8; 4], encoding: Encoding) -> Vec<u8> {
    let mut out = vec![];
    encode_header(Header::new(kind, data), encoding, false, &mut out);
    out
}
fn position(kind: u8, offset: u32, encoding: Encoding) -> Vec<u8> {
    header(kind, offset.to_le_bytes(), encoding)
}
fn packet(payload: &[u8], end: u8, wide: bool) -> Vec<u8> {
    let mut out = vec![];
    encode_data(payload, end, wide, false, &mut out);
    out
}
fn named(files: &[(&str, &[u8])]) -> Files {
    files
        .iter()
        .map(|(name, content)| (name.to_string(), content.to_vec()))
        .collect()
}
fn noise(length: usize, mut seed: u64) -> Vec<u8> {
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect()
}
fn quick() -> Timing {
    Timing {
        frame: Duration::from_millis(200),
        retries: 50,
    }
}

/// Runs `send_files` on a thread; the returned link is the scripted peer.
fn sender(
    files: Files,
    initial: Vec<u8>,
    timing: Timing,
) -> (QueueLink, Arc<AtomicBool>, JoinHandle<Outcome>) {
    let (mut engine, peer) = pipe();
    let cancel = engine.cancel.clone();
    let handle = thread::spawn(move || {
        let mut source = MemorySource::new(files);
        send_files(&mut engine, &mut source, &initial, false, timing)
    });
    (peer, cancel, handle)
}

/// Runs `receive_files` on a thread; the returned link is the scripted peer.
fn receiver(sink: MemorySink, initial: Vec<u8>) -> (QueueLink, JoinHandle<Outcome>) {
    let (mut engine, peer) = pipe();
    let handle = thread::spawn(move || {
        let mut sink = sink;
        receive_files(&mut engine, &mut sink, &initial, Timing::default())
    });
    (peer, handle)
}

#[test]
fn zmodem_support_pipe_round_trip() {
    let (mut a, mut b) = pipe();
    let mut buf = [0u8; 16];
    let started = Instant::now();
    assert_eq!(b.read(&mut buf, Duration::ZERO).unwrap(), 0);
    assert!(started.elapsed() < Duration::from_millis(50));
    assert_eq!(b.read(&mut buf, Duration::from_millis(30)).unwrap(), 0);
    assert!(started.elapsed() >= Duration::from_millis(30));
    a.write(b"hello ").unwrap();
    a.write(b"world").unwrap();
    assert_eq!(b.take(11, WAIT), b"hello world");
    b.write(&[1, 2, 3]).unwrap();
    assert_eq!(a.read(&mut buf[..2], WAIT).unwrap(), 2);
    assert_eq!(a.read(&mut buf[2..], WAIT).unwrap(), 1);
    assert_eq!(buf[..3], [1, 2, 3]);
    assert!(!a.cancelled());
    a.cancel.store(true, Ordering::Release);
    assert!(a.cancelled());
    a.write(b"last").unwrap();
    drop(a);
    assert_eq!(b.take(4, WAIT), b"last");
    assert!(b.read(&mut buf, WAIT).is_err());
    assert!(b.read(&mut buf, Duration::ZERO).is_err());
    assert!(b.write(b"x").is_err());
    let (mut first, mut second) = pipe_with(|data| data.chunks(2).map(<[u8]>::to_vec).collect());
    first.write(b"abcde").unwrap();
    assert_eq!(second.read(&mut buf, WAIT).unwrap(), 2);
    assert_eq!(second.take(3, WAIT), b"cde");
}

#[test]
fn send_single_file_wire_format() {
    let (mut peer, _, handle) = sender(
        named(&[("a.txt", b"hello")]),
        unhex(HEX_ZRINIT),
        Timing::default(),
    );
    let file = join(&[BIN32_ZFILE, INFO_32]);
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&unhex(HEX_ZRPOS_0)).unwrap();
    let body = join(&[BIN32_ZDATA_0, HELLO_32, BIN32_ZEOF_5]);
    assert_eq!(peer.take(body.len(), WAIT), body);
    peer.write(&unhex(HEX_ZRINIT)).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    peer.write(&unhex(HEX_ZFIN)).unwrap();
    assert_eq!(peer.take(2, WAIT), b"OO");
    let outcome = handle.join().unwrap();
    assert!(peer.drain(Duration::from_millis(100)).is_empty());
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(outcome.files.len(), 1);
    assert_eq!(outcome.files[0].name, "a.txt");
    assert_eq!(outcome.files[0].bytes, 5);
    assert_eq!(outcome.files[0].status, FileStatus::Done);
    assert!(outcome.leftover.is_empty());
    assert_eq!(outcome.wire_out as usize, file.len() + body.len() + 20 + 2);
    assert_eq!(outcome.wire_in, 21 + 21 + 21 + 20);
}

#[test]
fn send_uses_crc16_without_canfc32() {
    let ready = header(
        zmodem::ZRINIT,
        [0, 0, 0, zmodem::CANFDX | zmodem::CANOVIO],
        Encoding::Hex,
    );
    let (mut peer, _, handle) = sender(named(&[("a.txt", b"hello")]), ready, Timing::default());
    let mut file = unhex(BIN16_ZFILE);
    file.extend(packet(
        b"a.txt\x005 0 100644 0 1 5\x00",
        zmodem::ZCRCW,
        false,
    ));
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&unhex(HEX_ZRPOS_0)).unwrap();
    let mut body = join(&[BIN16_ZDATA_0, HELLO_16]);
    body.extend(position(zmodem::ZEOF, 5, Encoding::Bin16));
    assert_eq!(peer.take(body.len(), WAIT), body);
    peer.write(&unhex(HEX_ZRINIT)).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    peer.write(&unhex(HEX_ZFIN)).unwrap();
    assert_eq!(peer.take(2, WAIT), b"OO");
    assert_eq!(handle.join().unwrap().ending, Ending::Completed);
}

#[test]
fn send_honours_zrpos_and_zskip() {
    let (mut peer, _, handle) = sender(
        named(&[("one.bin", b"11111"), ("two.bin", b"abcdefgh")]),
        unhex(HEX_ZRINIT),
        Timing::default(),
    );
    let mut first = unhex(BIN32_ZFILE);
    first.extend(packet(
        b"one.bin\x005 0 100644 0 2 5\x00",
        zmodem::ZCRCW,
        true,
    ));
    assert_eq!(peer.take(first.len(), WAIT), first);
    peer.write(&unhex(HEX_ZSKIP)).unwrap();
    let mut second = unhex(BIN32_ZFILE);
    second.extend(packet(
        b"two.bin\x008 0 100644 0 1 8\x00",
        zmodem::ZCRCW,
        true,
    ));
    assert_eq!(peer.take(second.len(), WAIT), second);
    peer.write(&position(zmodem::ZRPOS, 3, Encoding::Hex))
        .unwrap();
    let mut body = position(zmodem::ZDATA, 3, Encoding::Bin32);
    body.extend(packet(b"defgh", zmodem::ZCRCE, true));
    body.extend(position(zmodem::ZEOF, 8, Encoding::Bin32));
    assert_eq!(peer.take(body.len(), WAIT), body);
    peer.write(&unhex(HEX_ZRINIT)).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    peer.write(&unhex(HEX_ZFIN)).unwrap();
    assert_eq!(peer.take(2, WAIT), b"OO");
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    let statuses: Vec<_> = outcome.files.iter().map(|f| f.status.clone()).collect();
    assert_eq!(statuses, [FileStatus::Skipped, FileStatus::Done]);
    assert_eq!(outcome.files[1].bytes, 8);
}

#[test]
fn send_times_out() {
    let started = Instant::now();
    let (peer, _, handle) = sender(
        named(&[("a.txt", b"hello")]),
        vec![],
        Timing {
            frame: Duration::from_millis(50),
            retries: 2,
        },
    );
    let outcome = handle.join().unwrap();
    assert!(matches!(outcome.ending, Ending::Failed(_)));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert_eq!(outcome.wire_out, 0);
    drop(peer);
}

#[test]
fn send_local_cancel_writes_abort() {
    let (mut peer, cancel, handle) = sender(
        vec![("big.bin".into(), vec![0x55; 16 * 1024 * 1024])],
        unhex(HEX_ZRINIT),
        Timing::default(),
    );
    let mut file = unhex(BIN32_ZFILE);
    file.extend(packet(
        b"big.bin\x0016777216 0 100644 0 1 16777216\x00",
        zmodem::ZCRCW,
        true,
    ));
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&unhex(HEX_ZRPOS_0)).unwrap();
    let mut seen = peer.take(50_000, WAIT);
    assert_eq!(seen.len(), 50_000);
    cancel.store(true, Ordering::Release);
    let started = Instant::now();
    seen.extend(peer.drain(Duration::from_secs(2)));
    let outcome = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(outcome.ending, Ending::Cancelled);
    assert!(seen.ends_with(&zmodem::ABORT));
    assert!(seen.len() < 16 * 1024 * 1024);
}

#[test]
fn receive_single_file_wire_format() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), unhex(HEX_ZRQINIT));
    let mut script = join(&[
        BIN32_ZFILE,
        INFO_32,
        BIN32_ZDATA_0,
        HELLO_32,
        BIN32_ZEOF_5,
        HEX_ZFIN,
    ]);
    script.extend(b"OO");
    peer.write(&script).unwrap();
    let expected = join(&[HEX_ZRINIT, HEX_ZRPOS_0, HEX_ZRINIT, HEX_ZFIN]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let outcome = handle.join().unwrap();
    assert!(peer.drain(Duration::from_millis(100)).is_empty());
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(outcome.files.len(), 1);
    assert_eq!(outcome.files[0].name, "a.txt");
    assert_eq!(outcome.files[0].bytes, 5);
    assert_eq!(outcome.files[0].status, FileStatus::Done);
    assert!(outcome.leftover.is_empty());
    assert_eq!(outcome.wire_in as usize, 21 + script.len());
    assert_eq!(outcome.wire_out as usize, expected.len());
    assert_eq!(*store.lock().unwrap(), named(&[("a.txt", b"hello")]));
}

/// Found against GNU lrzsz 0.12.21: its `sz` discards pending input when it starts,
/// so it never sees a ZRINIT that was sent before its own ZRQINIT. A request that
/// arrives over the line must be answered immediately, not after a frame timeout.
#[test]
fn receive_answers_a_request_that_follows_an_unseen_zrinit() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), vec![]);
    let announced = unhex(HEX_ZRINIT);
    assert_eq!(peer.take(announced.len(), WAIT), announced);
    // Well inside the first second after that ZRINIT.
    std::thread::sleep(Duration::from_millis(50));
    let asked = Instant::now();
    peer.write(b"rz\r").unwrap();
    peer.write(&unhex(HEX_ZRQINIT)).unwrap();
    assert_eq!(peer.take(announced.len(), WAIT), announced);
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "answered after {:?}",
        asked.elapsed()
    );
    let mut script = join(&[
        BIN32_ZFILE,
        INFO_32,
        BIN32_ZDATA_0,
        HELLO_32,
        BIN32_ZEOF_5,
        HEX_ZFIN,
    ]);
    script.extend(b"OO");
    peer.write(&script).unwrap();
    let expected = join(&[HEX_ZRPOS_0, HEX_ZRINIT, HEX_ZFIN]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    assert_eq!(handle.join().unwrap().ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), named(&[("a.txt", b"hello")]));
}

#[test]
fn receive_leftover_after_oo() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), unhex(HEX_ZRQINIT));
    let mut script = join(&[
        BIN32_ZFILE,
        INFO_32,
        BIN32_ZDATA_0,
        HELLO_32,
        BIN32_ZEOF_5,
        HEX_ZFIN,
    ]);
    let consumed = script.len() + 2;
    script.extend(b"OO$ ");
    peer.write(&script).unwrap();
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(outcome.leftover, b"$ ");
    assert_eq!(outcome.wire_in as usize, 21 + consumed);
    assert_eq!(store.lock().unwrap().len(), 1);
}

#[test]
fn receive_bad_crc_requests_resend() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), vec![]);
    let mut damaged = unhex(HELLO_32);
    damaged[1] ^= 0x04;
    let mut script = join(&[BIN32_ZFILE, INFO_32, BIN32_ZDATA_0]);
    script.extend(damaged);
    peer.write(&script).unwrap();
    let expected = join(&[HEX_ZRINIT, HEX_ZRPOS_0, HEX_ZRPOS_0]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let mut retry = join(&[BIN32_ZDATA_0, HELLO_32, BIN32_ZEOF_5, HEX_ZFIN]);
    retry.extend(b"OO");
    peer.write(&retry).unwrap();
    let expected = join(&[HEX_ZRINIT, HEX_ZFIN]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), named(&[("a.txt", b"hello")]));
}

#[test]
fn receive_acks_zcrcq_and_zcrcw() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), vec![]);
    let mut script = unhex(BIN32_ZFILE);
    script.extend(packet(b"q.bin\x004\x00", zmodem::ZCRCW, true));
    script.extend(unhex(BIN32_ZDATA_0));
    script.extend(packet(b"ab", zmodem::ZCRCQ, true));
    script.extend(packet(b"cd", zmodem::ZCRCW, true));
    script.extend(position(zmodem::ZEOF, 4, Encoding::Bin32));
    script.extend(unhex(HEX_ZFIN));
    script.extend(b"OO");
    peer.write(&script).unwrap();
    let mut expected = join(&[HEX_ZRINIT, HEX_ZRPOS_0]);
    expected.extend(position(zmodem::ZACK, 2, Encoding::Hex));
    expected.extend(position(zmodem::ZACK, 4, Encoding::Hex));
    expected.extend(join(&[HEX_ZRINIT, HEX_ZFIN]));
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), named(&[("q.bin", b"abcd")]));
}

#[test]
fn receive_refuses_zcommand() {
    let sink = MemorySink::default();
    let (store, created) = (Arc::clone(&sink.files), Arc::clone(&sink.created));
    let (mut peer, handle) = receiver(sink, vec![]);
    let mut script = header(zmodem::ZCOMMAND, [0; 4], Encoding::Bin32);
    script.extend(packet(b"rm -rf /\x00", zmodem::ZCRCW, true));
    peer.write(&script).unwrap();
    let mut expected = unhex(HEX_ZRINIT);
    expected.extend(zmodem::ABORT);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let outcome = handle.join().unwrap();
    assert_eq!(
        outcome.ending,
        Ending::Failed("遠端要求執行指令，已拒絕".into())
    );
    assert!(outcome.files.is_empty());
    assert_eq!(created.load(Ordering::Relaxed), 0);
    assert!(store.lock().unwrap().is_empty());
}

#[test]
fn receive_create_failure_sends_zskip() {
    let sink = MemorySink {
        fail_create: true,
        ..Default::default()
    };
    let (store, created) = (Arc::clone(&sink.files), Arc::clone(&sink.created));
    let (mut peer, handle) = receiver(sink, vec![]);
    peer.write(&join(&[BIN32_ZFILE, INFO_32])).unwrap();
    let expected = join(&[HEX_ZRINIT, HEX_ZSKIP]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let mut script = unhex(HEX_ZFIN);
    script.extend(b"OO");
    peer.write(&script).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(outcome.files.len(), 1);
    assert_eq!(outcome.files[0].name, "a.txt");
    assert!(matches!(outcome.files[0].status, FileStatus::Failed(_)));
    assert_eq!(created.load(Ordering::Relaxed), 1);
    assert!(store.lock().unwrap().is_empty());
}

#[test]
fn receive_remote_cancel_discards() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), vec![]);
    let mut script = join(&[BIN32_ZFILE, INFO_32, BIN32_ZDATA_0]);
    script.extend(packet(b"hel", zmodem::ZCRCG, true));
    script.extend(zmodem::ABORT);
    script.extend(b"$ ");
    peer.write(&script).unwrap();
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::RemoteCancelled);
    assert_eq!(outcome.leftover, b"$ ");
    assert!(outcome.files.is_empty());
    assert!(store.lock().unwrap().is_empty());
    assert_eq!(
        peer.drain(Duration::from_millis(100)),
        join(&[HEX_ZRINIT, HEX_ZRPOS_0])
    );
}

/// Found against GNU lrzsz over SSH: when a download is cancelled here, megabytes
/// of the sender's stream are still on their way. None of that may be handed to
/// the terminal, but what the remote shell prints afterwards must be.
#[test]
fn receive_local_cancel_drops_the_stream_and_keeps_what_follows() {
    let block = noise(1024, 77);
    let prompt: &[u8] = b"\r\nuser@host:~$ ";
    // (what the peer still sends after the cancel, what the terminal gets back)
    let mut cut_frame = packet(&block, zmodem::ZCRCG, true);
    cut_frame.truncate(600);
    assert!(cut_frame.contains(&zmodem::ZDLE));
    for (after, expected) in [(prompt.to_vec(), prompt), (cut_frame, &b""[..])] {
        let (mut engine, mut peer) = pipe();
        let cancel = engine.cancel.clone();
        let store: Store = Arc::default();
        let stored = Arc::clone(&store);
        let handle = thread::spawn(move || {
            let mut sink = MemorySink::new(stored);
            receive_files(&mut engine, &mut sink, &[], Timing::default())
        });
        let mut script = join(&[BIN32_ZFILE, INFO_32, BIN32_ZDATA_0]);
        for _ in 0..20 {
            script.extend(packet(&block, zmodem::ZCRCG, true));
        }
        peer.write(&script).unwrap();
        let opening = join(&[HEX_ZRINIT, HEX_ZRPOS_0]);
        assert_eq!(peer.take(opening.len(), WAIT), opening);
        thread::sleep(Duration::from_millis(100));
        cancel.store(true, Ordering::Release);
        let mut rest = vec![];
        for _ in 0..200 {
            rest.extend(packet(&block, zmodem::ZCRCG, true));
        }
        rest.extend(&after);
        peer.write(&rest).unwrap();
        let started = Instant::now();
        let outcome = handle.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(outcome.ending, Ending::Cancelled);
        assert_eq!(outcome.leftover, expected);
        assert_eq!(
            outcome.wire_in as usize,
            script.len() + rest.len() - expected.len()
        );
        assert!(store.lock().unwrap().is_empty());
        assert!(
            peer.drain(Duration::from_millis(200))
                .ends_with(&zmodem::ABORT)
        );
    }
}

struct Run {
    sent: Outcome,
    received: Outcome,
    stored: Files,
}

/// Connects `send_files` (announcing like `sz`) to `receive_files`.
fn transfer(files: Files, links: (QueueLink, QueueLink), timing: Timing) -> Run {
    let (mut first, mut second) = links;
    let store = Arc::new(Mutex::new(vec![]));
    let sink = MemorySink::new(Arc::clone(&store));
    let sending = thread::spawn(move || {
        let mut source = MemorySource::new(files);
        send_files(&mut first, &mut source, &[], true, timing)
    });
    let receiving = thread::spawn(move || {
        let mut sink = sink;
        receive_files(&mut second, &mut sink, &[], timing)
    });
    let sent = sending.join().unwrap();
    let received = receiving.join().unwrap();
    let stored = store.lock().unwrap().clone();
    Run {
        sent,
        received,
        stored,
    }
}

fn samples(large: usize) -> Files {
    let mut files: Files = [0usize, 1, 1023, 1024, 1025]
        .iter()
        .map(|&size| (format!("size-{size}.bin"), noise(size, size as u64 + 7)))
        .collect();
    files.push((
        "all-bytes.bin".into(),
        (0..70_000).map(|n| n as u8).collect(),
    ));
    files.push(("large 檔案.bin".into(), noise(large, 0xC0FFEE)));
    files
}

fn assert_complete(run: &Run, files: &Files) {
    assert_eq!(run.sent.ending, Ending::Completed);
    assert_eq!(run.received.ending, Ending::Completed);
    assert_eq!(run.stored.len(), files.len());
    for ((name, content), (stored_name, stored)) in files.iter().zip(&run.stored) {
        assert_eq!(name, stored_name);
        assert_eq!(content.len(), stored.len(), "{name}");
        assert!(content == stored, "{name} differs");
    }
    for outcome in [&run.sent, &run.received] {
        assert_eq!(outcome.files.len(), files.len());
        for (result, (name, content)) in outcome.files.iter().zip(files) {
            assert_eq!(&result.name, name);
            assert_eq!(result.bytes, content.len() as u64);
            assert_eq!(result.status, FileStatus::Done);
        }
    }
}

#[test]
fn loopback_many_files() {
    let files = samples(3 * 1024 * 1024);
    let run = transfer(files.clone(), pipe(), Timing::default());
    assert_complete(&run, &files);
    assert!(run.sent.leftover.is_empty());
    assert!(run.received.leftover.is_empty());
}

#[test]
fn loopback_random_fragmentation() {
    let files = samples(3 * 1024 * 1024);
    let mut seed = 0x5EED_u64;
    let links = pipe_with(move |data| {
        let mut pieces = vec![];
        let mut rest = &data[..];
        while !rest.is_empty() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let size = (1 + (seed >> 24) as usize % 7).min(rest.len());
            pieces.push(rest[..size].to_vec());
            rest = &rest[size..];
        }
        pieces
    });
    let run = transfer(files.clone(), links, Timing::default());
    assert_complete(&run, &files);
}

#[test]
fn loopback_bit_flips_recover() {
    let files: Files = vec![("flipped.bin".into(), noise(3 * 1024 * 1024, 0xF11B))];
    let faults = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&faults);
    let mut total = 0usize;
    let links = pipe_with(move |mut data| {
        for byte in &mut data {
            total += 1;
            if total.is_multiple_of(50_000) {
                *byte ^= 1 << (total / 50_000 % 8);
                counter.fetch_add(1, Ordering::Relaxed);
            }
        }
        vec![data]
    });
    let run = transfer(files.clone(), links, quick());
    assert_complete(&run, &files);
    assert!(faults.load(Ordering::Relaxed) >= 60);
}

#[test]
fn loopback_dropped_bytes_recover() {
    let files: Files = vec![("dropped.bin".into(), noise(3 * 1024 * 1024, 0xD20B))];
    let faults = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&faults);
    let mut total = 0usize;
    let links = pipe_with(move |data| {
        let kept = data
            .into_iter()
            .filter(|_| {
                total += 1;
                let dropped = total.is_multiple_of(80_000);
                if dropped {
                    counter.fetch_add(1, Ordering::Relaxed);
                }
                !dropped
            })
            .collect();
        vec![kept]
    });
    let run = transfer(files.clone(), links, quick());
    assert_complete(&run, &files);
    assert!(faults.load(Ordering::Relaxed) >= 38);
}

#[test]
fn loopback_disk_files() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!("zmodem-loopback-{}", std::process::id()));
    let (from, to) = (root.join("from"), root.join("to"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let files: Files = vec![
        ("empty.txt".into(), vec![]),
        ("報告 final.bin".into(), noise(200_000, 11)),
        ("small.txt".into(), b"hello disk".to_vec()),
    ];
    let mut paths = vec![];
    for (name, content) in &files {
        std::fs::write(from.join(name), content).unwrap();
        paths.push(from.join(name));
    }
    // An existing file with the same name must survive untouched.
    std::fs::write(to.join("small.txt"), b"keep me").unwrap();
    let (mut first, mut second) = pipe();
    let sending = thread::spawn(move || {
        let mut source = DiskSource::new(paths);
        send_files(&mut first, &mut source, &[], true, Timing::default())
    });
    let target = to.clone();
    let receiving = thread::spawn(move || {
        let mut sink = DiskSink::new(target);
        let outcome = receive_files(&mut second, &mut sink, &[], Timing::default());
        (outcome, sink.saved().to_vec())
    });
    let sent = sending.join().unwrap();
    let (received, saved) = receiving.join().unwrap();
    assert_eq!(sent.ending, Ending::Completed);
    assert_eq!(received.ending, Ending::Completed);
    assert_eq!(
        saved,
        [
            to.join("empty.txt"),
            to.join("報告 final.bin"),
            to.join("small (1).txt")
        ]
    );
    for ((_, content), path) in files.iter().zip(&saved) {
        assert!(&std::fs::read(path).unwrap() == content, "{path:?}");
    }
    assert_eq!(std::fs::read(to.join("small.txt")).unwrap(), b"keep me");
    let mut names: Vec<String> = std::fs::read_dir(&to)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["empty.txt", "small (1).txt", "small.txt", "報告 final.bin"]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn loopback_cancel_either_side() {
    for cancel_sender in [true, false] {
        let (mut first, mut second) = pipe();
        let flag = if cancel_sender {
            Arc::clone(&first.cancel)
        } else {
            Arc::clone(&second.cancel)
        };
        let progress = Arc::clone(&second.progress);
        let store = Arc::new(Mutex::new(vec![]));
        let sink = MemorySink::new(Arc::clone(&store));
        let sending = thread::spawn(move || {
            let mut source =
                MemorySource::new(vec![("huge.bin".into(), vec![0x33; 64 * 1024 * 1024])]);
            send_files(&mut first, &mut source, &[], true, Timing::default())
        });
        let receiving = thread::spawn(move || {
            let mut sink = sink;
            receive_files(&mut second, &mut sink, &[], Timing::default())
        });
        let deadline = Instant::now() + WAIT;
        while progress
            .lock()
            .unwrap()
            .last()
            .is_none_or(|p| p.bytes < 100_000)
        {
            assert!(Instant::now() < deadline, "transfer never started");
            thread::sleep(Duration::from_millis(5));
        }
        flag.store(true, Ordering::Release);
        let started = Instant::now();
        let sent = sending.join().unwrap();
        let received = receiving.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(3));
        if cancel_sender {
            assert_eq!(sent.ending, Ending::Cancelled);
            assert_eq!(received.ending, Ending::RemoteCancelled);
        } else {
            assert_eq!(received.ending, Ending::Cancelled);
            // The sender either reads the abort sequence or finds the link gone.
            assert!(
                matches!(sent.ending, Ending::RemoteCancelled | Ending::Failed(_)),
                "{:?}",
                sent.ending
            );
        }
        assert!(store.lock().unwrap().is_empty());
        assert!(received.files.is_empty());
    }
}

#[test]
fn loopback_wire_counts_match() {
    let files = named(&[("a.txt", b"hello"), ("b.bin", &[0x18; 5000]), ("c", b"")]);
    let run = transfer(files.clone(), pipe(), Timing::default());
    assert_complete(&run, &files);
    assert_eq!(run.sent.wire_out, run.received.wire_in);
    assert_eq!(run.received.wire_out, run.sent.wire_in);
    assert!(run.sent.wire_out > 10_000);
    assert!(run.sent.leftover.is_empty() && run.received.leftover.is_empty());
}

#[test]
fn send_window_waits_for_ack() {
    // A receiver with a 1024-byte buffer gets one acknowledged block at a time.
    let ready = header(zmodem::ZRINIT, [0, 4, 0, zmodem::CANFC32], Encoding::Hex);
    let content = noise(1500, 77);
    let (mut peer, _, handle) = sender(
        vec![("w.bin".into(), content.clone())],
        ready,
        Timing::default(),
    );
    let mut file = unhex(BIN32_ZFILE);
    file.extend(packet(
        b"w.bin\x001500 0 100644 0 1 1500\x00",
        zmodem::ZCRCW,
        true,
    ));
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&unhex(HEX_ZRPOS_0)).unwrap();
    let mut first = unhex(BIN32_ZDATA_0);
    first.extend(packet(&content[..1024], zmodem::ZCRCW, true));
    assert_eq!(peer.take(first.len(), WAIT), first);
    assert!(peer.drain(Duration::from_millis(150)).is_empty());
    peer.write(&position(zmodem::ZACK, 1024, Encoding::Hex))
        .unwrap();
    let mut second = position(zmodem::ZDATA, 1024, Encoding::Bin32);
    second.extend(packet(&content[1024..], zmodem::ZCRCW, true));
    assert_eq!(peer.take(second.len(), WAIT), second);
    peer.write(&position(zmodem::ZACK, 1500, Encoding::Hex))
        .unwrap();
    let eof = position(zmodem::ZEOF, 1500, Encoding::Bin32);
    assert_eq!(peer.take(eof.len(), WAIT), eof);
    peer.write(&unhex(HEX_ZRINIT)).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    peer.write(&unhex(HEX_ZFIN)).unwrap();
    assert_eq!(peer.take(2, WAIT), b"OO");
    assert_eq!(handle.join().unwrap().ending, Ending::Completed);
}

#[test]
fn send_answers_zchallenge_zcrc_and_znak() {
    let mut initial = header(zmodem::ZCHALLENGE, [9, 8, 7, 6], Encoding::Hex);
    initial.extend(unhex(HEX_ZRINIT));
    let (mut peer, _, handle) = sender(named(&[("a.txt", b"hello")]), initial, Timing::default());
    let mut expected = header(zmodem::ZACK, [9, 8, 7, 6], Encoding::Hex);
    let file = join(&[BIN32_ZFILE, INFO_32]);
    expected.extend(&file);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    peer.write(&header(zmodem::ZNAK, [0; 4], Encoding::Hex))
        .unwrap();
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&header(zmodem::ZCRC, [0; 4], Encoding::Hex))
        .unwrap();
    let crc = position(zmodem::ZCRC, zmodem::crc32(b"hello"), Encoding::Hex);
    assert_eq!(peer.take(crc.len(), WAIT), crc);
    peer.write(&unhex(HEX_ZSKIP)).unwrap();
    assert_eq!(peer.take(20, WAIT), unhex(HEX_ZFIN));
    peer.write(&unhex(HEX_ZFIN)).unwrap();
    assert_eq!(peer.take(2, WAIT), b"OO");
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(outcome.files[0].status, FileStatus::Skipped);
}

#[test]
fn send_stops_when_remote_cancels() {
    let (mut peer, _, handle) = sender(
        vec![("big.bin".into(), vec![0x55; 16 * 1024 * 1024])],
        unhex(HEX_ZRINIT),
        Timing::default(),
    );
    let mut file = unhex(BIN32_ZFILE);
    file.extend(packet(
        b"big.bin\x0016777216 0 100644 0 1 16777216\x00",
        zmodem::ZCRCW,
        true,
    ));
    assert_eq!(peer.take(file.len(), WAIT), file);
    peer.write(&unhex(HEX_ZRPOS_0)).unwrap();
    assert_eq!(peer.take(20_000, WAIT).len(), 20_000);
    let mut abort = zmodem::ABORT.to_vec();
    abort.extend(b"$ ");
    peer.write(&abort).unwrap();
    let started = Instant::now();
    let seen = peer.drain(Duration::from_secs(2));
    let outcome = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(outcome.ending, Ending::RemoteCancelled);
    assert_eq!(outcome.leftover, b"$ ");
    assert!(!seen.ends_with(&zmodem::ABORT));
    assert!(matches!(outcome.files[0].status, FileStatus::Failed(_)));
}

#[test]
fn receive_acks_zsinit_and_survives_duplicates() {
    let store = Arc::default();
    let (mut peer, handle) = receiver(MemorySink::new(Arc::clone(&store)), vec![]);
    let mut script = header(zmodem::ZSINIT, [0; 4], Encoding::Bin32);
    script.extend(packet(b"\x00", zmodem::ZCRCW, true));
    peer.write(&script).unwrap();
    let mut expected = unhex(HEX_ZRINIT);
    expected.extend(header(zmodem::ZACK, [1, 0, 0, 0], Encoding::Hex));
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    // The sender repeats ZFILE because it missed the first ZRPOS, then starts
    // at a stale offset before it sends the file properly.
    let mut script = join(&[BIN32_ZFILE, INFO_32, BIN32_ZFILE, INFO_32]);
    script.extend(position(zmodem::ZDATA, 3, Encoding::Bin32));
    script.extend(packet(b"lo", zmodem::ZCRCE, true));
    script.extend(position(zmodem::ZEOF, 9, Encoding::Bin32));
    peer.write(&script).unwrap();
    let expected = join(&[HEX_ZRPOS_0, HEX_ZRPOS_0]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    assert!(peer.drain(Duration::from_millis(150)).is_empty());
    let mut script = join(&[BIN32_ZDATA_0, HELLO_32, BIN32_ZEOF_5, HEX_ZFIN]);
    script.extend(b"OO");
    peer.write(&script).unwrap();
    let expected = join(&[HEX_ZRINIT, HEX_ZFIN]);
    assert_eq!(peer.take(expected.len(), WAIT), expected);
    let outcome = handle.join().unwrap();
    assert_eq!(outcome.ending, Ending::Completed);
    assert_eq!(*store.lock().unwrap(), named(&[("a.txt", b"hello")]));
}

#[test]
fn receive_times_out_and_retries() {
    let (mut first, peer) = pipe();
    let started = Instant::now();
    let handle = thread::spawn(move || {
        let mut sink = MemorySink::default();
        let timing = Timing {
            frame: Duration::from_millis(50),
            retries: 3,
        };
        receive_files(&mut first, &mut sink, &[], timing)
    });
    let outcome = handle.join().unwrap();
    assert!(matches!(outcome.ending, Ending::Failed(_)));
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert!(started.elapsed() < Duration::from_secs(2));
    // The first ZRINIT plus one repeat for each timeout before giving up.
    assert_eq!(outcome.wire_out, 3 * 21);
    drop(peer);
}
