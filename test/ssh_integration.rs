use serial_assistant_rust::{
    session::{Command, Envelope, Event, Identity, Kind, Manager, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
    ssh_client::{self, Notice, Profile},
    terminal::Terminal,
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[path = "support/ssh.rs"]
mod ssh_fixture;
use ssh_fixture::{PASSWORD, fixture};

fn path(name: &str) -> PathBuf {
    static ID: AtomicUsize = AtomicUsize::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tmp")
        .join(format!(
            "ssh-{name}-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&path).unwrap();
    path.join("known_hosts")
}
async fn next(connection: &mut ssh_client::Connection) -> Notice {
    tokio::time::timeout(Duration::from_secs(15), connection.events.recv())
        .await
        .unwrap()
        .expect("worker ended")
}
fn prepare() -> (Manager, Identity) {
    let mut m = Manager::default();
    let id = m.create(Kind::Ssh).unwrap();
    let id = m.connect(id.session).unwrap();
    (m, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_password_pty_resize_terminal_exit_and_secret_separation() {
    let (port, server, task) = fixture().await;
    let known = path("success");
    let (mut manager, id) = prepare();
    let raw = manager.create(Kind::Serial).unwrap();
    let raw = manager.connect(raw.session).unwrap();
    manager
        .apply(Envelope {
            identity: raw,
            event: Event::State(State::Ready),
        })
        .unwrap();
    let mut conn = ssh_client::start(
        &tokio::runtime::Handle::current(),
        Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        },
        id,
        manager.get(id.session).unwrap().cancellation(),
        known.clone(),
    );
    let mut term = Terminal::default();
    let mut ready = false;
    let mut echoed = false;
    let mut exited = false;
    let mut exit_requested = false;
    for _ in 0..30 {
        match next(&mut conn).await {
            Notice::Prompt {
                identity,
                kind,
                reply,
                text,
            } => {
                assert!(!text.contains(PASSWORD));
                let ticket = manager
                    .issue_prompt(identity, kind, Instant::now())
                    .unwrap();
                let answer = match kind {
                    PromptKind::HostTrust => Answer::Trust(Trust::Remember),
                    PromptKind::Credentials => Answer::Credentials(Secret::new(PASSWORD.into())),
                };
                reply
                    .send(
                        manager
                            .answer_prompt(ticket, answer, Instant::now())
                            .unwrap(),
                    )
                    .unwrap();
            }
            Notice::Event(event) => {
                if matches!(event.event, Event::State(State::Ready)) {
                    ready = true;
                }
                if matches!(event.event, Event::Exit(23)) {
                    exited = true;
                }
                let data = manager.apply(event).unwrap();
                if let Some(data) = data {
                    for response in term.process(&data).unwrap() {
                        conn.commands
                            .send(Command::TerminalInput(response))
                            .await
                            .unwrap();
                    }
                }
                if ready && term.screen().contents().contains("READY-SSH") && !echoed {
                    conn.commands
                        .send(Command::Resize {
                            columns: 100,
                            rows: 30,
                        })
                        .await
                        .unwrap();
                    conn.commands
                        .send(Command::TerminalInput("回音\r".as_bytes().to_vec()))
                        .await
                        .unwrap();
                    echoed = true;
                }
                if echoed && !exit_requested && term.screen().contents().contains("回音") {
                    conn.commands
                        .send(Command::TerminalInput(b"exit\r".to_vec()))
                        .await
                        .unwrap();
                    exit_requested = true;
                }
                if exited {
                    break;
                }
            }
            Notice::Error { message, .. } => panic!("SSH failed: {message}"),
            Notice::Transfer { .. } => {}
        }
    }
    assert!(exited);
    assert_eq!(manager.get(id.session).unwrap().exit_code, Some(23));
    assert_eq!(manager.get(raw.session).unwrap().state, State::Ready);
    assert_eq!(manager.get(raw.session).unwrap().received, 0);
    assert_eq!(*server.observations.lock().unwrap(), [(80, 24), (100, 30)]);
    assert!(!std::fs::read_to_string(&known).unwrap().contains(PASSWORD));
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_changed_host_is_rejected_before_authentication() {
    let (port, server, task) = fixture().await;
    let known = path("changed");
    let wrong =
        russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap();
    russh::keys::known_hosts::learn_known_hosts_path("127.0.0.1", port, wrong.public_key(), &known)
        .unwrap();
    let (manager, id) = prepare();
    let mut conn = ssh_client::start(
        &tokio::runtime::Handle::current(),
        Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        },
        id,
        manager.get(id.session).unwrap().cancellation(),
        known,
    );
    assert!(matches!(next(&mut conn).await, Notice::Error { .. }));
    assert_eq!(server.auth.load(Ordering::Relaxed), 0);
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_cancelling_unanswered_trust_stops_worker() {
    let (port, server, task) = fixture().await;
    let known = path("cancel");
    let (mut manager, id) = prepare();
    let mut conn = ssh_client::start(
        &tokio::runtime::Handle::current(),
        Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        },
        id,
        manager.get(id.session).unwrap().cancellation(),
        known,
    );
    assert!(matches!(next(&mut conn).await, Notice::Event(_)));
    let prompt = next(&mut conn).await;
    assert!(matches!(prompt, Notice::Prompt { .. }));
    manager.close(id.session).unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), next(&mut conn))
            .await
            .unwrap(),
        Notice::Event(_)
    ));
    assert_eq!(server.auth.load(Ordering::Relaxed), 0);
    drop(prompt);
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

async fn login(
    manager: &mut Manager,
    id: Identity,
    conn: &mut ssh_client::Connection,
    secret: &str,
) -> Result<(), String> {
    loop {
        match next(conn).await {
            Notice::Prompt {
                identity,
                kind,
                reply,
                ..
            } => {
                assert_eq!(identity, id);
                let ticket = manager
                    .issue_prompt(identity, kind, Instant::now())
                    .unwrap();
                let answer = if kind == PromptKind::HostTrust {
                    Answer::Trust(Trust::Once)
                } else {
                    Answer::Credentials(Secret::new(secret.into()))
                };
                reply
                    .send(
                        manager
                            .answer_prompt(ticket, answer, Instant::now())
                            .unwrap(),
                    )
                    .unwrap();
            }
            Notice::Event(event) => {
                let ready = matches!(event.event, Event::State(State::Ready));
                manager.apply(event).unwrap();
                if ready {
                    return Ok(());
                }
            }
            Notice::Error { message, .. } => return Err(message),
            Notice::Transfer { .. } => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_encrypted_and_plain_private_keys_and_wrong_passphrase() {
    for (encrypted, correct) in [(false, true), (true, true), (true, false)] {
        let (port, server, task) = fixture().await;
        let known = path("private");
        let plain =
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .unwrap();
        *server.accepted_key.lock().unwrap() = Some(plain.public_key().clone());
        let key = if encrypted {
            plain
                .encrypt(&mut rand::rng(), "only-in-memory-passphrase")
                .unwrap()
        } else {
            plain
        };
        let private = known.with_file_name("id_test");
        let text = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        serial_assistant_rust::storage::atomic_write(&private, text.as_bytes()).unwrap();
        let (mut manager, id) = prepare();
        let mut conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            Profile {
                host: "127.0.0.1".into(),
                port,
                user: "tester".into(),
                key_path: private.to_string_lossy().into(),
                ..Default::default()
            },
            id,
            manager.get(id.session).unwrap().cancellation(),
            known,
        );
        let secret = if !encrypted {
            ""
        } else if correct {
            "only-in-memory-passphrase"
        } else {
            "wrong-passphrase"
        };
        let result = login(&mut manager, id, &mut conn, secret).await;
        assert_eq!(result.is_ok(), correct);
        if let Err(message) = result {
            assert!(!message.contains(secret));
            assert_eq!(server.auth.load(Ordering::Relaxed), 0);
        }
        manager.close(id.session).unwrap();
        drop(conn);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_full_receive_queue_does_not_block_cancellation() {
    let (port, _server, task) = fixture().await;
    let known = path("flood");
    let (mut manager, id) = prepare();
    let mut conn = ssh_client::start(
        &tokio::runtime::Handle::current(),
        Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        },
        id,
        manager.get(id.session).unwrap().cancellation(),
        known,
    );
    login(&mut manager, id, &mut conn, PASSWORD).await.unwrap();
    conn.commands
        .send(Command::TerminalInput(b"flood".to_vec()))
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while conn.events.len() < 128 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    manager.close(id.session).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while conn.completion().is_none() {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_authentication_and_pty_failures_never_become_ready() {
    use ssh_fixture::Mode;
    for (mode, password, missing_key) in [
        (Mode::Normal, "incorrect-password", false),
        (Mode::Normal, "", true),
        (Mode::RejectPty, PASSWORD, false),
        (Mode::RejectShell, PASSWORD, false),
    ] {
        let (port, server, task) = ssh_fixture::fixture_with(mode).await;
        let known = path("failure");
        let (mut manager, id) = prepare();
        let mut conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            Profile {
                host: "127.0.0.1".into(),
                port,
                user: "tester".into(),
                key_path: if missing_key {
                    known.with_file_name("missing-key").to_string_lossy().into()
                } else {
                    String::new()
                },
                ..Default::default()
            },
            id,
            manager.get(id.session).unwrap().cancellation(),
            known.clone(),
        );
        let error = login(&mut manager, id, &mut conn, password)
            .await
            .unwrap_err();
        assert_ne!(manager.get(id.session).unwrap().state, State::Ready);
        if !password.is_empty() {
            assert!(!error.contains(password));
        }
        assert!(!known.exists());
        if missing_key {
            assert_eq!(server.auth.load(Ordering::Relaxed), 0);
        }
        drop(conn);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_cancel_credentials_and_unanswered_pty() {
    use ssh_fixture::Mode;
    for target in [State::Authenticating, State::OpeningPty] {
        let (port, _, task) = ssh_fixture::fixture_with(Mode::StallPty).await;
        let known = path("cancel-stage");
        let (mut manager, id) = prepare();
        let mut conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            Profile {
                host: "127.0.0.1".into(),
                port,
                user: "tester".into(),
                ..Default::default()
            },
            id,
            manager.get(id.session).unwrap().cancellation(),
            known,
        );
        loop {
            match next(&mut conn).await {
                Notice::Event(event) => {
                    let state = if let Event::State(state) = event.event {
                        Some(state)
                    } else {
                        None
                    };
                    manager.apply(event).unwrap();
                    if state == Some(target) {
                        break;
                    }
                }
                Notice::Prompt { kind, reply, .. } => {
                    let answer = if kind == PromptKind::HostTrust {
                        Answer::Trust(Trust::Once)
                    } else {
                        Answer::Credentials(Secret::new(PASSWORD.into()))
                    };
                    reply.send(answer).unwrap();
                }
                Notice::Error { message, .. } => panic!("unexpected failure: {message}"),
                Notice::Transfer { .. } => {}
            }
        }
        manager.close(id.session).unwrap();
        let started = Instant::now();
        while conn.completion().is_none() {
            assert!(started.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(conn);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_handshake_timeout_and_connect_cancel() {
    for cancel in [true, false] {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let (manager, id) = prepare();
        let mut conn = ssh_client::start(
            &tokio::runtime::Handle::current(),
            Profile {
                host: "127.0.0.1".into(),
                port,
                user: "tester".into(),
                ..Default::default()
            },
            id,
            manager.get(id.session).unwrap().cancellation(),
            path("handshake"),
        );
        let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let started = Instant::now();
        if cancel {
            manager.get(id.session).unwrap().cancellation().cancel();
        }
        let notice = tokio::time::timeout(
            Duration::from_secs(if cancel { 5 } else { 17 }),
            conn.events.recv(),
        )
        .await
        .unwrap()
        .unwrap();
        if cancel {
            assert!(matches!(
                notice,
                Notice::Event(Envelope {
                    event: Event::State(State::Closed),
                    ..
                })
            ));
        } else {
            assert!(matches!(notice, Notice::Error { .. }));
            assert!(started.elapsed() >= Duration::from_secs(14));
        }
        drop(socket);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ssh_integration_wake_called_for_every_notice() {
    let (port, _server, task) = fixture().await;
    let known = path("wake");
    let (mut manager, id) = prepare();
    let wakes = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let mut conn = ssh_client::start_with(
        &tokio::runtime::Handle::current(),
        Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        },
        id,
        manager.get(id.session).unwrap().cancellation(),
        known,
        std::sync::Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }),
    );
    let mut notices = 0usize;
    loop {
        match next(&mut conn).await {
            Notice::Prompt {
                identity,
                kind,
                reply,
                ..
            } => {
                notices += 1;
                let ticket = manager
                    .issue_prompt(identity, kind, Instant::now())
                    .unwrap();
                let answer = if kind == PromptKind::HostTrust {
                    Answer::Trust(Trust::Once)
                } else {
                    Answer::Credentials(Secret::new(PASSWORD.into()))
                };
                reply
                    .send(
                        manager
                            .answer_prompt(ticket, answer, Instant::now())
                            .unwrap(),
                    )
                    .unwrap();
            }
            Notice::Event(event) => {
                notices += 1;
                let ready = matches!(event.event, Event::State(State::Ready));
                manager.apply(event).unwrap();
                if ready {
                    break;
                }
            }
            Notice::Error { message, .. } => panic!("SSH failed: {message}"),
            Notice::Transfer { .. } => {}
        }
    }
    // The wake runs right after the send that delivered the notice.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(notices >= 4, "expected trust, login and state notices");
    assert!(
        wakes.load(Ordering::Relaxed) >= notices,
        "{} wakes for {notices} notices",
        wakes.load(Ordering::Relaxed)
    );
    manager.close(id.session).unwrap();
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
}
