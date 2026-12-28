//! Explicitly run by the isolated Linux OpenSSH fixture, never against user hosts.
use serial_assistant_rust::{
    session::{Command, Event, Kind, Manager, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
    ssh_client::{self, Notice, Profile},
    terminal::Terminal,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires test/openssh-interop.sh isolated OpenSSH server"]
async fn openssh_interop_real_server_key_auth_pty_resize_and_exit() {
    let env = |key| std::env::var(key).unwrap_or_else(|_| panic!("Missing fixture variable {key}"));
    let host = env("TTY_RS_OPENSSH_HOST");
    assert_eq!(host, "127.0.0.1", "fixture must be loopback");
    let port = env("TTY_RS_OPENSSH_PORT").parse().unwrap();
    let profile = Profile {
        name: "OpenSSH interop".into(),
        host,
        port,
        user: env("TTY_RS_OPENSSH_USER"),
        key_path: env("TTY_RS_OPENSSH_KEY"),
    };
    let known = PathBuf::from(env("TTY_RS_OPENSSH_KNOWN_HOSTS"));
    let mut manager = Manager::default();
    let id = manager.create(Kind::Ssh).unwrap();
    let id = manager.connect(id.session).unwrap();
    let mut connection = ssh_client::start(
        &tokio::runtime::Handle::current(),
        profile,
        id,
        manager.get(id.session).unwrap().cancellation(),
        known,
    );
    let mut terminal = Terminal::default();
    let mut command_sent = false;
    let mut exit = None;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let notice = tokio::time::timeout(Duration::from_secs(15), connection.events.recv())
            .await
            .unwrap()
            .expect("SSH worker stopped before exit");
        match notice {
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
                    Answer::Credentials(Secret::new(String::new()))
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
                if let Event::Exit(code) = event.event {
                    exit = Some(code);
                }
                let ready = matches!(event.event, Event::State(State::Ready));
                if let Some(data) = manager.apply(event).unwrap() {
                    for reply in terminal.process(&data).unwrap() {
                        connection
                            .commands
                            .send(Command::TerminalInput(reply))
                            .await
                            .unwrap();
                    }
                }
                if ready && !command_sent {
                    connection
                        .commands
                        .send(Command::Resize {
                            rows: 30,
                            columns: 100,
                        })
                        .await
                        .unwrap();
                    connection
                        .commands
                        .send(Command::TerminalInput(
                            b"printf '\\033[2J\\033[HOPENSSH-EXECUTED\\n'; stty size; exit 17\r"
                                .to_vec(),
                        ))
                        .await
                        .unwrap();
                    command_sent = true;
                }
                if exit.is_some() {
                    break;
                }
            }
            Notice::Error { message, .. } => panic!("OpenSSH interoperability failed: {message}"),
            Notice::Transfer { .. } => {}
        }
    }
    assert_eq!(exit, Some(17));
    assert!(terminal.screen().contents().contains("OPENSSH-EXECUTED"));
    assert!(
        terminal.screen().contents().contains("30 100"),
        "PTY size was not applied: {}",
        terminal.screen().contents()
    );
}
