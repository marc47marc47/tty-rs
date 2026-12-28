use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

fn pump(app: &mut App, condition: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition(app) {
        app.poll();
        app.workspace.poll();
        assert!(Instant::now() < deadline, "app timeout: {:?}", app.error);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn app_e2e_two_ssh_sessions_with_raw_and_private_diagnostics() {
    use serial_assistant_rust::{
        session::State,
        session_prompt::{Answer, PromptKind, Secret, Trust},
        ssh_client::Profile,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port_a, _, server_a) = runtime.block_on(crate::ssh_fixture::fixture());
    let (port_b, _, server_b) = runtime.block_on(crate::ssh_fixture::fixture());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    app.workspace.known_hosts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-e2e-{}/known_hosts", std::process::id()));
    app.settings.mode = "TCP Client".into();
    app.settings.remote_address = listener.local_addr().unwrap().to_string();
    app.toggle_port();
    let (mut peer, _) = listener.accept().unwrap();
    pump(&mut app, |app| app.connected);
    for port in [port_a, port_b] {
        app.workspace.draft = Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        };
        app.workspace.connect();
    }
    let identities: Vec<_> = app.workspace.tabs.iter().map(|t| t.identity).collect();
    for id in &identities {
        for kind in [PromptKind::HostTrust, PromptKind::Credentials] {
            pump(&mut app, |app| {
                app.workspace.tabs.iter().any(|t| {
                    t.identity == *id && t.pending.as_ref().is_some_and(|p| p.ticket.kind == kind)
                })
            });
            let answer = match kind {
                PromptKind::HostTrust => Answer::Trust(Trust::Once),
                PromptKind::Credentials => {
                    Answer::Credentials(Secret::new(crate::ssh_fixture::PASSWORD.into()))
                }
            };
            app.workspace.answer(*id, answer);
        }
        pump(&mut app, |app| {
            app.workspace.manager.get(id.session).unwrap().state == State::Ready
        });
    }
    for (id, marker) in identities
        .iter()
        .zip(["PRIVATE-SSH-A-中文", "PRIVATE-SSH-B"])
    {
        app.workspace.selected = Some(*id);
        app.workspace.send_selected(marker.as_bytes().to_vec());
        pump(&mut app, |app| {
            app.workspace
                .tabs
                .iter()
                .find(|t| t.identity == *id)
                .unwrap()
                .terminal
                .screen()
                .contents()
                .contains(marker)
        });
    }
    peer.write_all(b"PUBLIC-RAW").unwrap();
    pump(&mut app, |app| app.output.contains("PUBLIC-RAW"));
    assert_eq!(app.received, 10);
    assert_eq!(app.wave.history.end, 10);
    assert!(
        !app.workspace.tabs[0]
            .terminal
            .screen()
            .contents()
            .contains("PRIVATE-SSH-B")
    );
    assert!(
        !app.workspace.tabs[1]
            .terminal
            .screen()
            .contents()
            .contains("PRIVATE-SSH-A")
    );
    let diagnostic = app.workspace.snapshots(app.error.as_deref());
    let serialized = diagnostic.to_string();
    assert_eq!(diagnostic.as_array().unwrap().len(), 3);
    for secret in ["PRIVATE-SSH", crate::ssh_fixture::PASSWORD] {
        assert!(!serialized.contains(secret));
        assert!(!app.trace.contains(secret));
        assert!(!app.output.contains(secret));
        assert!(
            !serial_assistant_rust::layout::logs(1000)
                .unwrap()
                .contains(secret)
        );
    }
    app.workspace.cancel(identities[0]);
    pump(&mut app, |app| {
        app.workspace
            .manager
            .get(identities[0].session)
            .unwrap()
            .state
            == State::Closed
    });
    assert_eq!(
        app.workspace
            .manager
            .get(identities[1].session)
            .unwrap()
            .state,
        State::Ready
    );
    assert!(app.connected);
    app.workspace.cancel(identities[1]);
    pump(&mut app, |app| {
        app.workspace
            .manager
            .get(identities[1].session)
            .unwrap()
            .state
            == State::Closed
    });
    app.disconnect();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), server_a)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), server_b)
            .await
            .unwrap()
            .unwrap();
    });
    assert!(
        !app.workspace.known_hosts.exists(),
        "trust once must not persist"
    );
}

#[test]
fn raw_regression_real_worker_counts_once_query_reply_and_codec_separation() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx);
    let mut app = App::new(&cc, true);
    app.settings.mode = "TCP Client".into();
    app.settings.remote_address = listener.local_addr().unwrap().to_string();
    app.settings.checksum = 1;
    app.settings.tx_hex = true;
    app.settings.crlf = true;
    app.toggle_port();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    pump(&mut app, |app| app.connected);
    app.workspace.raw_terminal_enabled = true;
    let data = vec![b'x'; 9000];
    peer.write_all(&data).unwrap();
    pump(&mut app, |app| app.received == 9000);
    assert_eq!(
        app.workspace
            .manager
            .get(app.workspace.raw.session)
            .unwrap()
            .received,
        9000
    );
    assert_eq!(app.wave.history.end, 9000);
    peer.write_all(b"\x1b[H\x1b[6n").unwrap();
    pump(&mut app, |app| app.received == 9007);
    let mut response = [0u8; 6];
    peer.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"\x1b[1;1R");
    let control = app.workspace.raw_terminal.key(
        serial_assistant_rust::terminal::Key::Character('c'),
        true,
        false,
        false,
    );
    assert!(app.command(Command::Write(control)));
    let mut input = [0u8; 1];
    peer.read_exact(&mut input).unwrap();
    assert_eq!(input, [3]);
    pump(&mut app, |app| app.transmitted == 7);
    assert_eq!(
        app.workspace
            .manager
            .get(app.workspace.raw.session)
            .unwrap()
            .sent,
        7
    );
    app.disconnect();
    assert_eq!(
        app.workspace
            .manager
            .get(app.workspace.raw.session)
            .unwrap()
            .state,
        serial_assistant_rust::session::State::Closed
    );
}

#[test]
fn raw_regression_server_listens_reaccepts_and_switches_kind() {
    let temporary = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = temporary.local_addr().unwrap();
    drop(temporary);
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    app.settings.mode = "TCP Server".into();
    app.settings.local_address = address.to_string();
    app.toggle_port();
    pump(&mut app, |app| {
        app.workspace
            .manager
            .get(app.workspace.raw.session)
            .unwrap()
            .state
            == serial_assistant_rust::session::State::Listening
    });
    for _ in 0..2 {
        let peer = TcpStream::connect(address).unwrap();
        pump(&mut app, |app| app.connected);
        drop(peer);
        pump(&mut app, |app| {
            app.workspace
                .manager
                .get(app.workspace.raw.session)
                .unwrap()
                .state
                == serial_assistant_rust::session::State::Listening
        });
    }
    app.disconnect();
}

#[test]
fn app_e2e_failed_pty_and_shell_and_cancelled_opening_clear_prompts() {
    use crate::ssh_fixture::{Mode, PASSWORD};
    use serial_assistant_rust::{
        session::State,
        session_prompt::{Answer, PromptKind, Secret, Trust},
        ssh_client::Profile,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for mode in [Mode::RejectPty, Mode::RejectShell, Mode::StallPty] {
        let (port, _, task) = runtime.block_on(crate::ssh_fixture::fixture_with(mode));
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = App::new(&cc, true);
        app.workspace.known_hosts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            format!("tmp/app-e2e-failure-{}/known_hosts", std::process::id()),
        );
        app.workspace.draft = Profile {
            host: "127.0.0.1".into(),
            port,
            user: "tester".into(),
            ..Default::default()
        };
        app.workspace.connect();
        let id = app.workspace.tabs[0].identity;
        for kind in [PromptKind::HostTrust, PromptKind::Credentials] {
            pump(&mut app, |app| {
                app.workspace.tabs[0]
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.ticket.kind == kind)
            });
            app.workspace.answer(
                id,
                if kind == PromptKind::HostTrust {
                    Answer::Trust(Trust::Once)
                } else {
                    Answer::Credentials(Secret::new(PASSWORD.into()))
                },
            );
        }
        if matches!(mode, Mode::StallPty) {
            pump(&mut app, |app| {
                app.workspace.manager.get(id.session).unwrap().state == State::OpeningPty
            });
            app.workspace.cancel(id);
            pump(&mut app, |app| {
                app.workspace.manager.get(id.session).unwrap().state == State::Closed
            });
        } else {
            pump(&mut app, |app| {
                app.workspace.manager.get(id.session).unwrap().state == State::Failed
            });
            assert!(app.workspace.tabs[0].error.is_some());
        }
        assert!(app.workspace.tabs[0].pending.is_none());
        assert!(
            !app.workspace.tabs[0]
                .terminal
                .screen()
                .contents()
                .contains("READY-SSH")
        );
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap();
        });
    }
}

/// Connects one SSH tab to the loopback fixture and waits until it is Ready.
fn ssh_ready(app: &mut App, port: u16, name: &str) -> serial_assistant_rust::session::Identity {
    use serial_assistant_rust::{
        session::State,
        session_prompt::{Answer, PromptKind, Secret, Trust},
        ssh_client::Profile,
    };
    app.workspace.known_hosts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-{name}-{}/known_hosts", std::process::id()));
    app.workspace.draft = Profile {
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        ..Default::default()
    };
    app.workspace.connect();
    let id = app.workspace.tabs.last().unwrap().identity;
    for kind in [PromptKind::HostTrust, PromptKind::Credentials] {
        pump(app, |app| {
            app.workspace.tabs.iter().any(|t| {
                t.identity == id && t.pending.as_ref().is_some_and(|p| p.ticket.kind == kind)
            })
        });
        app.workspace.answer(
            id,
            if kind == PromptKind::HostTrust {
                Answer::Trust(Trust::Once)
            } else {
                Answer::Credentials(Secret::new(crate::ssh_fixture::PASSWORD.into()))
            },
        );
    }
    pump(app, |app| {
        app.workspace.manager.get(id.session).unwrap().state == State::Ready
    });
    id
}

fn ssh_received(app: &App, id: serial_assistant_rust::session::Identity) -> u64 {
    app.workspace.manager.get(id.session).unwrap().received
}

fn ssh_close(
    app: &mut App,
    id: serial_assistant_rust::session::Identity,
    runtime: &tokio::runtime::Runtime,
    server: tokio::task::JoinHandle<()>,
) {
    app.workspace.cancel(id);
    pump(app, |app| {
        app.workspace.manager.get(id.session).unwrap().state
            == serial_assistant_rust::session::State::Closed
    });
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    });
}

#[test]
fn app_e2e_poll_budget_drains_flood() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, _, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    let id = ssh_ready(&mut app, port, "poll-budget");
    // A generous time budget leaves only the notice and byte limits in effect.
    app.workspace.poll_time = Duration::from_secs(1);
    app.workspace.selected = Some(id);
    app.workspace.send_selected(b"flood".to_vec());
    thread::sleep(Duration::from_millis(300));
    let before = ssh_received(&app, id);
    let more = app.workspace.poll();
    let gained = ssh_received(&app, id) - before;
    assert!(more, "a full budget must report pending work");
    assert!(
        (200_000..=262_144 + 8192).contains(&gained),
        "one poll handled {gained} bytes"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while ssh_received(&app, id) < 3 * 1024 * 1024 {
        app.workspace.poll();
        assert!(Instant::now() < deadline, "flood was not drained in time");
        thread::sleep(Duration::from_millis(1));
    }
    assert!(app.workspace.tabs[0].error.is_none());
    ssh_close(&mut app, id, &runtime, server);
}

#[test]
fn app_e2e_poll_always_makes_progress() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, _, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    let id = ssh_ready(&mut app, port, "poll-progress");
    app.workspace.selected = Some(id);
    let start = ssh_received(&app, id);
    app.workspace.send_selected(b"flood".to_vec());
    pump(&mut app, |app| ssh_received(app, id) > start);
    thread::sleep(Duration::from_millis(100));
    app.workspace.poll_time = Duration::ZERO;
    let before = ssh_received(&app, id);
    assert!(app.workspace.poll(), "more data is queued");
    assert!(ssh_received(&app, id) > before);
    ssh_close(&mut app, id, &runtime, server);
}

#[test]
fn app_due_throttles() {
    let start = Instant::now();
    let period = Duration::from_millis(200);
    let mut last = start;
    assert!(!due(&mut last, start + Duration::from_millis(199), period));
    assert_eq!(last, start);
    assert!(due(&mut last, start + period, period));
    assert_eq!(last, start + period);
    assert!(!due(&mut last, start + Duration::from_millis(250), period));
    assert!(due(&mut last, start + Duration::from_millis(400), period));
}

#[test]
fn app_repaint_interval_follows_activity() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    assert_eq!(app.repaint_interval(), Duration::from_millis(100));
    app.settings.mode = "TCP Client".into();
    app.settings.remote_address = listener.local_addr().unwrap().to_string();
    app.toggle_port();
    assert_eq!(app.repaint_interval(), Duration::from_millis(25));
    app.disconnect();
    assert_eq!(app.repaint_interval(), Duration::from_millis(100));
}

#[test]
fn ssh_form_closes_after_connect() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, _, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    assert!(
        app.workspace.form_open,
        "the form is offered when no tab exists"
    );
    // An invalid draft creates no tab and keeps the form open.
    app.workspace.draft = Default::default();
    crate::ssh_form::connect(&mut app.workspace);
    assert!(app.workspace.form_open && app.workspace.tabs.is_empty());
    app.workspace.known_hosts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-form-{}/known_hosts", std::process::id()));
    app.workspace.draft = serial_assistant_rust::ssh_client::Profile {
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        ..Default::default()
    };
    crate::ssh_form::connect(&mut app.workspace);
    assert!(!app.workspace.form_open);
    assert_eq!(app.workspace.tabs.len(), 1);
    let id = app.workspace.tabs[0].identity;
    app.workspace.cancel(id);
    drop(app);
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    });
}

#[test]
fn app_e2e_zmodem_upload_through_workspace() {
    use crate::transfer_ui::TransferState;
    use serial_assistant_rust::zmodem_transfer::{Direction, Request};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, fixture, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    let id = ssh_ready(&mut app, port, "zmodem");
    let secret_name = format!("PRIVATE-UPLOAD-NAME-{}.bin", std::process::id());
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-zmodem-files-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(&secret_name);
    let content: Vec<u8> = (0..150_000u32).map(|i| (i * 31 % 251) as u8).collect();
    std::fs::write(&path, &content).unwrap();

    app.workspace.selected = Some(id);
    app.workspace.send_selected(b"rz\r".to_vec());
    let state = |app: &App| {
        app.workspace.tabs[0]
            .transfer
            .as_ref()
            .map(|state| match state {
                TransferState::Offered(direction) => (*direction, false),
                TransferState::Active { direction, .. } => (*direction, true),
            })
    };
    pump(&mut app, |app| {
        state(app) == Some((Direction::Upload, false))
    });
    let offered = app.workspace.snapshots(None).to_string();
    assert!(offered.contains(r#""transfer":{"bytes":0,"direction":"Upload","total":null}"#));
    app.workspace
        .answer_transfer(id, Request::Upload(vec![path.clone()]));
    assert_eq!(state(&app), Some((Direction::Upload, true)));
    pump(&mut app, |app| state(app).is_none());
    assert_eq!(
        app.workspace.tabs[0].notice.as_deref(),
        Some("已上傳 1 個檔案")
    );
    pump(&mut app, |app| {
        app.workspace.tabs[0]
            .terminal
            .screen()
            .contents()
            .contains("DONE-RZ")
    });
    assert_eq!(
        *fixture.zmodem.received.lock().unwrap(),
        [(secret_name.clone(), content.clone())]
    );
    let session = app.workspace.manager.get(id.session).unwrap();
    assert!(
        session.sent >= content.len() as u64,
        "transfer bytes are counted"
    );
    let screen = app.workspace.tabs[0].terminal.screen().contents();
    assert!(!screen.contains("**"), "protocol bytes on screen: {screen}");
    // The file name stays out of diagnostics, logs and the raw receive views.
    let sessions = app.sessions_snapshot();
    let ssh = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id.session.value())
        .unwrap();
    assert_eq!(ssh["transfer"], serde_json::Value::Null);
    assert_eq!(ssh["last_transfer"]["result"], "Completed");
    assert_eq!(ssh["last_transfer"]["bytes"], 150_000);
    let diagnostic = sessions.to_string();
    for text in [
        diagnostic,
        serial_assistant_rust::layout::logs(1000).unwrap(),
        app.trace.clone(),
        app.output.clone(),
    ] {
        assert!(!text.contains("PRIVATE-UPLOAD-NAME"));
    }
    assert!(
        serial_assistant_rust::layout::logs(1000)
            .unwrap()
            .contains("direction=Upload files=1 bytes=150000 result=Completed")
    );
    ssh_close(&mut app, id, &runtime, server);
    let _ = std::fs::remove_dir_all(directory);
}

/// The cancel button of the SSH status line, pressed with the pointer, stops a transfer.
#[test]
fn app_e2e_zmodem_cancel_button_on_the_ssh_tab() {
    use crate::transfer_ui::TransferState;
    use serial_assistant_rust::zmodem_transfer::Request;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, fixture, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    let id = ssh_ready(&mut app, port, "zmodem-button");
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-zmodem-button-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("large.bin");
    std::fs::write(&path, vec![0x5a; 96 * 1024 * 1024]).unwrap();
    app.tab = 4;
    app.workspace.selected = Some(id);
    app.workspace.send_selected(b"rz\r".to_vec());
    pump(&mut app, |app| {
        matches!(
            app.workspace.tabs[0].transfer,
            Some(TransferState::Offered(_))
        )
    });
    app.workspace
        .answer_transfer(id, Request::Upload(vec![path]));
    let mut screen = crate::ui_tests::Screen::with(app, egui::Context::default());
    assert!(screen.mentions("（傳輸）"), "the tab is marked");
    assert!(screen.mentions("上傳"), "the progress line is shown");
    screen.click("取消", 0);
    pump(&mut screen.app, |app| {
        app.workspace.tabs[0].transfer.is_none()
    });
    assert_eq!(
        screen.app.workspace.tabs[0].notice.as_deref(),
        Some("傳輸已取消")
    );
    assert!(screen.mentions("傳輸已取消") && !screen.shows("取消"));
    assert!(
        fixture.zmodem.received.lock().unwrap().is_empty(),
        "nothing was stored by the receiver"
    );
    let mut app = screen.app;
    ssh_close(&mut app, id, &runtime, server);
    let _ = std::fs::remove_dir_all(directory);
}

/// Typing the password and pressing Enter logs in, without touching the button.
#[test]
fn ssh_prompt_enter_submits_the_password() {
    use serial_assistant_rust::{
        session::State,
        session_prompt::{Answer, PromptKind, Trust},
        ssh_client::Profile,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (port, _, server) = runtime.block_on(crate::ssh_fixture::fixture());
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    let mut app = App::new(&cc, true);
    app.tab = 4;
    app.workspace.known_hosts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tmp/app-enter-{}/known_hosts", std::process::id()));
    app.workspace.draft = Profile {
        host: "127.0.0.1".into(),
        port,
        user: "tester".into(),
        ..Default::default()
    };
    crate::ssh_form::connect(&mut app.workspace);
    let id = app.workspace.tabs[0].identity;
    let asked = |app: &App, kind: PromptKind| {
        app.workspace.tabs[0]
            .pending
            .as_ref()
            .is_some_and(|p| p.ticket.kind == kind)
    };
    pump(&mut app, |app| asked(app, PromptKind::HostTrust));
    app.workspace.answer(id, Answer::Trust(Trust::Once));
    pump(&mut app, |app| asked(app, PromptKind::Credentials));

    // The password field takes the keyboard by itself when the prompt appears.
    let mut screen = crate::ui_tests::Screen::with(app, egui::Context::default());
    assert!(screen.shows("登入") && screen.shows("取消連線"));
    screen.frame(vec![egui::Event::Text(crate::ssh_fixture::PASSWORD.into())]);
    assert_eq!(
        screen.app.workspace.tabs[0]
            .pending
            .as_ref()
            .unwrap()
            .secret
            .as_str(),
        crate::ssh_fixture::PASSWORD,
        "typed text goes to the password field"
    );
    screen.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert!(
        screen.app.workspace.tabs[0].pending.is_none(),
        "Enter submits the prompt"
    );
    pump(&mut screen.app, |app| {
        app.workspace.manager.get(id.session).unwrap().state == State::Ready
    });
    assert!(!screen.shows("登入"), "the prompt is gone");
    // The terminal has the keyboard without a click, and keeps it through Tab and Esc.
    screen.frame(vec![]);
    screen.frame(vec![]);
    assert!(screen.focused(), "the terminal took the keyboard");
    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let before = screen.app.workspace.manager.get(id.session).unwrap().sent;
    screen.frame(vec![egui::Event::Text("ls".into())]);
    screen.frame(vec![press(egui::Key::Tab)]);
    screen.frame(vec![press(egui::Key::Escape)]);
    screen.frame(vec![egui::Event::Copy]);
    assert!(
        screen.focused(),
        "Tab and Esc did not take the keyboard away"
    );
    // "ls", Tab, Esc and Ctrl+C: five bytes reached the server.
    pump(&mut screen.app, |app| {
        app.workspace.manager.get(id.session).unwrap().sent >= before + 5
    });
    assert_eq!(
        screen.app.workspace.manager.get(id.session).unwrap().sent,
        before + 5
    );
    let mut app = screen.app;
    ssh_close(&mut app, id, &runtime, server);
}
