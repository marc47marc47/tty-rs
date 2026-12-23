use russh::{
    Channel, ChannelId, Pty,
    server::{self, Session},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpListener;

pub const PASSWORD: &str = "integration-only-password-勿記錄";
#[derive(Clone)]
pub struct Server {
    pub observations: Arc<Mutex<Vec<(u32, u32)>>>,
    pub auth: Arc<AtomicUsize>,
    pub accepted_key: Arc<Mutex<Option<russh::keys::PublicKey>>>,
}
impl server::Handler for Server {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        self.auth.fetch_add(1, Ordering::Relaxed);
        Ok(
            if user == "tester"
                && self.accepted_key.lock().unwrap().as_ref() == Some(key.public_key)
            {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        self.auth.fetch_add(1, Ordering::Relaxed);
        Ok(if user == "tester" && password == PASSWORD {
            server::Auth::Accept
        } else {
            server::Auth::Reject {
                proceed_with_methods: None,
                partial_success: false,
            }
        })
    }
    async fn channel_open_session(
        &mut self,
        _channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _px: u32,
        _py: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(term, "xterm-256color");
        self.observations.lock().unwrap().push((cols, rows));
        session.channel_success(id)
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        session.data(id, b"\x1b[2J\x1b[HREADY-SSH\r\n".to_vec())
    }
    async fn window_change_request(
        &mut self,
        _id: ChannelId,
        cols: u32,
        rows: u32,
        _px: u32,
        _py: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.observations.lock().unwrap().push((cols, rows));
        Ok(())
    }
    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if data == b"flood" {
            session.data(id, vec![b'x'; 3 * 1024 * 1024])
        } else if data == b"exit\r" {
            session.exit_status_request(id, 23)?;
            session.eof(id)?;
            session.close(id)
        } else {
            session.data(id, data.to_vec())
        }
    }
}

pub async fn fixture() -> (u16, Server, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Server {
        observations: Arc::default(),
        auth: Arc::default(),
        accepted_key: Arc::default(),
    };
    let config = Arc::new(server::Config {
        keys: vec![
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .unwrap(),
        ],
        auth_rejection_time: Duration::ZERO,
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let server = handler.clone();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        if let Ok(session) = server::run_stream(config, socket, server).await {
            let _ = session.await;
        }
    });
    (port, handler, task)
}
