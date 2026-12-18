use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::{TcpListener, TcpStream},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub port: u16,
}
impl Default for Config {
    fn default() -> Self {
        Self { port: 17777 }
    }
}
pub fn config() -> Result<Config, String> {
    let path = crate::layout::root().join("etc/app.json");
    if path.exists() {
        serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    } else {
        Ok(Config::default())
    }
}

pub struct Shared {
    pub snapshot: RwLock<Value>,
    pub show: AtomicBool,
    pub shutdown: AtomicBool,
    stop: AtomicBool,
}
pub struct Service {
    pub port: u16,
    pub shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Service {
    pub fn start() -> Result<Self, String> {
        let port = config()?.port;
        if port == 0 {
            return Err("MCP port must be nonzero".into());
        }
        Self::start_on(port)
    }

    fn start_on(port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            snapshot: RwLock::new(json!({"program":"tty-rs","status":"starting"})),
            show: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let state = shared.clone();
        let thread = thread::spawn(move || {
            crate::layout::log(&format!(
                "MCP/WebView service listening at http://127.0.0.1:{port}"
            ));
            while !state.stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Err(e) = serve(stream, port, &state) {
                            crate::layout::log(&format!("HTTP request failed: {e}"));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => {
                        crate::layout::log(&format!("HTTP accept failed: {e}"));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            port,
            shared,
            thread: Some(thread),
        })
    }
    pub fn publish(&self, value: Value) {
        if let Ok(mut state) = self.shared.snapshot.write() {
            *state = value;
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(mut stream: TcpStream, port: u16, state: &Shared) -> std::io::Result<()> {
    use std::io::{Read, Write};
    // Winsock accepted sockets inherit the listener's nonblocking mode.
    // A request may arrive in separate header/body packets.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 8192 {
            return Ok(());
        }
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let header = String::from_utf8_lossy(&header);
    let mut lines = header.split("\r\n");
    let mut request = lines.next().unwrap_or("").split_whitespace();
    let method = request.next().unwrap_or("");
    let path = request.next().unwrap_or("");
    let headers: Vec<_> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, val)| (key.to_ascii_lowercase(), val.trim()))
        .collect();
    let get = |name: &str| headers.iter().find(|h| h.0 == name).map(|h| h.1);
    let expected = format!("127.0.0.1:{port}");
    let localhost = format!("localhost:{port}");
    let origin_ok = get("origin")
        .is_none_or(|o| o == format!("http://{expected}") || o == format!("http://{localhost}"));
    let allowed = get("host").is_some_and(|h| h == expected || h == localhost) && origin_ok;
    let mut code = "200 OK";
    let mut mime = "application/json";
    let body: Vec<u8> = if !allowed {
        code = "403 Forbidden";
        b"{}".to_vec()
    } else if method == "GET" && path == "/" {
        mime = "text/html; charset=utf-8";
        include_bytes!("../assets/dashboard.html").to_vec()
    } else if method == "GET" && path == "/icon.png" {
        mime = "image/png";
        include_bytes!("../assets/icon.png").to_vec()
    } else if method == "GET" && path == "/health" {
        json!({"program":"tty-rs","version":env!("CARGO_PKG_VERSION")})
            .to_string()
            .into_bytes()
    } else if method == "GET" && path == "/api/state" {
        state
            .snapshot
            .read()
            .map(|s| s.to_string())
            .unwrap_or_else(|_| "{}".into())
            .into_bytes()
    } else if method == "GET" && path == "/api/logs" {
        json!({"log":crate::layout::logs(200).unwrap_or_default()})
            .to_string()
            .into_bytes()
    } else if method == "POST" && matches!(path, "/api/show" | "/api/shutdown") {
        if path == "/api/show" {
            state.show.store(true, Ordering::Relaxed);
        } else {
            state.shutdown.store(true, Ordering::Relaxed);
        }
        b"{}".to_vec()
    } else if method == "POST" && path == "/mcp" {
        let length = get("content-length")
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(0);
        if length > 1_048_576 {
            code = "413 Payload Too Large";
            b"{}".to_vec()
        } else {
            let mut data = vec![0u8; length];
            stream.read_exact(&mut data)?;
            let result = match serde_json::from_slice::<Value>(&data) {
                Ok(request) => crate::protocol::handle(
                    &request,
                    &state
                        .snapshot
                        .read()
                        .map(|s| s.clone())
                        .unwrap_or(json!({})),
                ),
                Err(_) => Some(crate::protocol::error(Value::Null, -32700, "Parse error")),
            };
            match result {
                Some(reply) => reply.to_string().into_bytes(),
                None => {
                    code = "202 Accepted";
                    vec![]
                }
            }
        }
    } else {
        code = "404 Not Found";
        b"{}".to_vec()
    };
    write!(
        stream,
        "HTTP/1.1 {code}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_http_and_mcp_observe_updated_state() {
        let service = Service::start_on(0).unwrap();
        use std::io::{Read, Write};
        let mut delayed = TcpStream::connect(("127.0.0.1", service.port)).unwrap();
        std::thread::sleep(Duration::from_millis(40));
        write!(
            delayed,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            service.port
        )
        .unwrap();
        let mut delayed_response = String::new();
        delayed.read_to_string(&mut delayed_response).unwrap();
        assert!(delayed_response.starts_with("HTTP/1.1 200"));
        let call = |body: Value| -> Value {
            serde_json::from_str(
                &crate::http::request(service.port, "POST", "/mcp", &body.to_string()).unwrap(),
            )
            .unwrap()
        };
        let query =
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_status"}});
        service.publish(json!({"program":"tty-rs","received":1}));
        assert_eq!(
            call(query.clone())["result"]["structuredContent"]["received"],
            1
        );
        service.publish(json!({"program":"tty-rs","received":9}));
        assert_eq!(call(query)["result"]["structuredContent"]["received"], 9);
        assert!(
            crate::http::request(service.port, "GET", "/", "")
                .unwrap()
                .contains("egui")
        );
        assert!(
            crate::http::request(service.port, "GET", "/health", "")
                .unwrap()
                .contains("tty-rs")
        );
        crate::http::request(service.port, "POST", "/api/show", "").unwrap();
        assert!(service.shared.show.load(Ordering::Relaxed));
        let mut connection = TcpStream::connect(("127.0.0.1", service.port)).unwrap();
        write!(connection, "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://untrusted.example\r\n\r\n", service.port).unwrap();
        let mut response = String::new();
        connection.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 403"));
    }
}
