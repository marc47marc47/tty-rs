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
