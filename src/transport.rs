use crate::{port::Port, settings::Settings};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream, ToSocketAddrs, UdpSocket},
    time::Duration,
};

pub enum Transport {
    Serial(Port),
    Client(TcpStream),
    Server {
        listener: TcpListener,
        client: Option<TcpStream>,
    },
    Udp {
        socket: UdpSocket,
        remote: std::net::SocketAddr,
    },
}

fn nonblocking(stream: TcpStream) -> io::Result<TcpStream> {
    stream.set_nonblocking(true)?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

impl Transport {
    pub fn open(s: &Settings) -> Result<Self, String> {
        let result = (|| -> io::Result<Self> {
            match s.mode.as_str() {
                "Serial" => Port::open(s).map(Self::Serial).map_err(io::Error::other),
                "TCP Client" => {
                    let addresses = s.remote_address.to_socket_addrs()?;
                    let mut error = io::Error::other("找不到遠端位址。");
                    for address in addresses {
                        match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
                            Ok(stream) => return Ok(Self::Client(nonblocking(stream)?)),
                            Err(e) => error = e,
                        }
                    }
                    Err(error)
                }
                "TCP Server" => {
                    let listener = TcpListener::bind(&s.local_address)?;
                    listener.set_nonblocking(true)?;
                    Ok(Self::Server {
                        listener,
                        client: None,
                    })
                }
                "UDP" => {
                    let socket = UdpSocket::bind(&s.local_address)?;
                    socket.set_nonblocking(true)?;
                    let remote = s
                        .remote_address
                        .to_socket_addrs()?
                        .next()
                        .ok_or_else(|| io::Error::other("找不到遠端位址。"))?;
                    Ok(Self::Udp { socket, remote })
                }
                _ => Err(io::Error::other("不支援的通訊模式。")),
            }
        })();
        result.map_err(|e| e.to_string())
    }

    pub fn ready(&self) -> bool {
        !matches!(self, Self::Server { client: None, .. })
    }
    pub fn datagram(&self) -> bool {
        matches!(self, Self::Udp { .. })
    }

    pub fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if let Self::Serial(port) = self {
            return port.read(data);
        }
        if let Self::Server { listener, client } = self
            && client.is_none()
        {
            match listener.accept() {
                Ok((stream, _)) => *client = Some(nonblocking(stream)?),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(0),
                Err(e) => return Err(e),
            }
        }
        let result = match self {
            Self::Client(stream) => stream.read(data),
            Self::Server {
                client: Some(stream),
                ..
            } => stream.read(data),
            Self::Udp { socket, .. } => {
                return match socket.recv_from(data) {
                    Ok((n, _)) => Ok(n),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
                    Err(e) => Err(e),
                };
            }
            _ => return Ok(0),
        };
        match result {
            Ok(0) => {
                if let Self::Server { client, .. } = self {
                    *client = None;
                    Ok(0)
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "遠端已關閉 TCP 連線。",
                    ))
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e)
                if matches!(self, Self::Server { .. })
                    && matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
            {
                if let Self::Server { client, .. } = self {
                    *client = None;
                }
                Ok(0)
            }
            other => other,
        }
    }

    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Serial(port) => port.write(data),
            Self::Client(stream) => stream.write(data),
            Self::Server {
                client: Some(stream),
                ..
            } => stream.write(data),
            Self::Server { .. } => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "等待 TCP 用戶端連線。",
            )),
            Self::Udp { socket, remote } => socket.send_to(data, *remote),
        }
    }

    pub fn signals(&mut self, dtr: bool, rts: bool) -> io::Result<()> {
        if let Self::Serial(port) = self {
            port.signals(dtr, rts)
        } else {
            Ok(())
        }
    }
    pub fn output_empty(&self) -> io::Result<bool> {
        if let Self::Serial(port) = self {
            port.output_empty()
        } else {
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    fn receive(port: &mut Transport, size: usize) -> Vec<u8> {
        let start = Instant::now();
        let mut result = vec![];
        let mut data = [0u8; 65536];
        while result.len() < size && start.elapsed() < Duration::from_secs(2) {
            let count = port.read(&mut data).unwrap();
            result.extend(&data[..count]);
            std::thread::sleep(Duration::from_millis(2));
        }
        result
    }
    #[test]
    fn tcp_bidirectional_and_server_accepts_again() {
        let s = Settings {
            mode: "TCP Server".into(),
            local_address: "127.0.0.1:0".into(),
            ..Settings::default()
        };
        let mut server = Transport::open(&s).unwrap();
        let address = match &server {
            Transport::Server { listener, .. } => listener.local_addr().unwrap().to_string(),
            _ => unreachable!(),
        };
        for _ in 0..2 {
            let s = Settings {
                mode: "TCP Client".into(),
                remote_address: address.clone(),
                ..Settings::default()
            };
            let mut client = Transport::open(&s).unwrap();
            client.write("繁體".as_bytes()).unwrap();
            assert_eq!(receive(&mut server, 6), "繁體".as_bytes());
            server.write(&[0, 255, 13, 10]).unwrap();
            assert_eq!(receive(&mut client, 4), [0, 255, 13, 10]);
            drop(client);
            let start = Instant::now();
            while server.ready() && start.elapsed() < Duration::from_secs(2) {
                server.read(&mut [0u8; 8]).unwrap();
            }
            assert!(!server.ready());
        }
    }
    #[test]
    fn udp_preserves_large_datagram_and_raw_bytes() {
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let s = Settings {
            mode: "UDP".into(),
            local_address: "127.0.0.1:0".into(),
            remote_address: peer.local_addr().unwrap().to_string(),
            ..Settings::default()
        };
        let mut transport = Transport::open(&s).unwrap();
        transport.write(&[0, 255, 13, 10]).unwrap();
        let mut bytes = [0u8; 100];
        let (n, from) = peer.recv_from(&mut bytes).unwrap();
        assert_eq!(&bytes[..n], &[0, 255, 13, 10]);
        // Exceed the old 8192-byte read buffer while staying below macOS's
        // default 9216-byte UDP datagram limit.
        let payload = vec![0xab; 9_000];
        peer.send_to(&payload, from).unwrap();
        assert_eq!(receive(&mut transport, payload.len()), payload);
    }
}
