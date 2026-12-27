//! Rustls transport for the same bounded Phoenix and Watch Party protocol.
//! Commands and incoming frames share one TLS state, with short read slices
//! so heartbeats and cancellation never have to wait for the peer to send.
use super::*;
use std::{
    io::ErrorKind,
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tungstenite::{
    Error, Message, WebSocket, client_tls_with_config, protocol::WebSocketConfig,
    stream::MaybeTlsStream,
};

pub(super) struct Socket {
    ws: Mutex<WebSocket<MaybeTlsStream<TcpStream>>>,
    stop: AtomicBool,
    control: TcpStream,
}

impl Socket {
    pub(super) fn open(raw: &str) -> Result<Self> {
        let mut url = net::endpoint(raw)?;
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(scheme).map_err(|_| FAILED)?;
        let host = url.host_str().ok_or(FAILED)?.trim_matches(['[', ']']);
        let port = url.port_or_known_default().ok_or(FAILED)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        let socket = (host, port)
            .to_socket_addrs()
            .map_err(|_| FAILED)?
            .filter(|a| !net::isolated() || a.ip().is_loopback())
            .find_map(|a| {
                TcpStream::connect_timeout(&a, deadline.checked_duration_since(Instant::now())?)
                    .ok()
            })
            .ok_or(FAILED)?;
        let control = socket.try_clone().map_err(|_| FAILED)?;
        socket
            .set_read_timeout(Some(Duration::from_secs(12)))
            .map_err(|_| FAILED)?;
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .map_err(|_| FAILED)?;
        let config = WebSocketConfig::default()
            .max_frame_size(Some(LIMIT))
            .max_message_size(Some(LIMIT));
        // The single handshake never follows redirects. Rustls checks the
        // server identity and certificate chain for every secure connection.
        let (ws, _) =
            client_tls_with_config(url.as_str(), socket, Some(config), None).map_err(|_| FAILED)?;
        // Set the timeout on the actual reader. A duplicated socket can
        // maintain independent I/O settings on some hosts.
        let reader = match ws.get_ref() {
            MaybeTlsStream::Plain(s) => s,
            MaybeTlsStream::Rustls(tls) => tls.get_ref(),
            _ => return Err(FAILED.into()),
        };
        reader
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|_| FAILED)?;
        Ok(Self {
            ws: Mutex::new(ws),
            stop: AtomicBool::new(false),
            control,
        })
    }

    pub(super) fn send(&self, value: &Value) -> Result<()> {
        let text = serde_json::to_string(value).map_err(|_| FAILED)?;
        if text.len() > LIMIT || self.stop.load(Ordering::Acquire) {
            return Err(FAILED.into());
        }
        self.ws
            .lock()
            .map_err(|_| FAILED)?
            .send(Message::Text(text.into()))
            .map_err(|_| FAILED.into())
    }

    pub(super) fn read(&self) -> Result<Value> {
        while !self.stop.load(Ordering::Acquire) {
            let message = self.ws.lock().map_err(|_| FAILED)?.read();
            match message {
                Ok(Message::Text(text)) => {
                    return serde_json::from_str(&text).map_err(|_| FAILED.into());
                }
                Ok(Message::Ping(_) | Message::Pong(_)) => {}
                Err(Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    thread::sleep(Duration::from_millis(1));
                }
                _ => return Err(FAILED.into()),
            }
        }
        Err(FAILED.into())
    }

    pub(super) fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut ws) = self.ws.try_lock() {
            let _ = ws.close(None);
        }
        let _ = self.control.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_websocket_idle_then_send_and_receive() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let request = socket.read().unwrap();
            socket.send(request).unwrap();
        });
        let channel = Arc::new(Socket::open(&format!("http://{addr}/socket?vsn=1")).unwrap());
        let wait = channel.clone();
        let reader = thread::spawn(move || wait.read());
        thread::sleep(Duration::from_millis(250));
        assert!(channel.send(&json!({"x":"!".repeat(LIMIT)})).is_err());
        let value = json!({"event":"phx_join","topic":"fixture","ref":"1"});
        channel.send(&value).unwrap();
        assert_eq!(reader.join().unwrap().unwrap(), value);
        channel.shutdown();
        peer.join().unwrap();
        assert!(channel.send(&value).is_err());
        assert!(Socket::open("http://example.invalid/socket").is_err());
    }
}
