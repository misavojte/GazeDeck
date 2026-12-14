//! Binary WebSocket server streaming raw grayscale frames to the frontend, which uploads the pixels straight to a GPU texture.
//! Wire format per binary message: bytes 0-1 width (u16 LE), 2-3 height (u16 LE), 4.. grayscale pixels (width x height, row-major).
//! Zero-copy: the buffer is built once per frame as `Bytes` and handed out as a refcount bump on the watch channel (1.92 MB x 30 fps otherwise).
//! Exactly one client (the app's webview); a new connection retires the previous one, bounding fan-out at 58 MB/s. A frontend leaking a socket per status poll otherwise grows WebContent until WebKit kills the page.
use bytes::Bytes;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_tungstenite::accept_async_with_config;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// Inbound frame ceiling: the stream is server to client only, so cap the tungstenite default (64 MiB).
const WS_MAX_INBOUND_BYTES: usize = 64 * 1024;

pub struct PreviewServer {
    frame_tx: watch::Sender<Bytes>,
    pub port: u16,
}

impl PreviewServer {
    pub async fn start() -> Result<Self, crate::error::NetworkError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(crate::error::NetworkError::io("Frame WS bind"))?;
        let port = listener
            .local_addr()
            .map_err(crate::error::NetworkError::io("Frame WS addr"))?
            .port();

        let (frame_tx, frame_rx) = watch::channel(Bytes::new());

        tokio::spawn(run_ws_server(listener, frame_rx));

        log::info!("[frame_ws] Raw frame server on ws://127.0.0.1:{port}");
        Ok(Self { frame_tx, port })
    }

    pub fn push_encoded_frame(&self, frame: Bytes) {
        let _ = self.frame_tx.send(frame);
    }

    /// Push a new raw frame: one allocation, a refcount-bump clone per client.
    pub fn push_frame(&self, width: u32, height: u32, pixels: &[u8]) {
        let _ = self.frame_tx.send(encode(width, height, pixels));
    }
}


/// Build the on-the-wire byte string: `[width:u16 LE][height:u16 LE][pixels..]`.
fn encode(width: u32, height: u32, pixels: &[u8]) -> Bytes {
    let mut buf = Vec::with_capacity(4 + pixels.len());
    buf.extend_from_slice(&(width as u16).to_le_bytes());
    buf.extend_from_slice(&(height as u16).to_le_bytes());
    buf.extend_from_slice(pixels);
    Bytes::from(buf)
}

async fn run_ws_server(
    listener: TcpListener,
    mut frame_rx: watch::Receiver<Bytes>,
) {
    // The one live client; a newer connection aborts it (dropping the task drops its socket).
    let mut client: Option<tokio::task::JoinHandle<()>> = None;
    loop {
        tokio::select! {
            accept_result = listener.accept() => {
                let (stream, _) = match accept_result {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let _ = stream.set_nodelay(true);
                if let Some(previous) = client.take() {
                    previous.abort();
                }
                let rx = frame_rx.clone();
                client = Some(tokio::spawn(handle_ws_client(stream, rx)));
            }

            change_result = frame_rx.changed() => {
                if change_result.is_err() {
                    log::info!("[frame_ws] Server dropped. Shutting down accept loop.");
                    break;
                }
            }
        }
    }
}

async fn handle_ws_client(
    stream: tokio::net::TcpStream,
    mut frame_rx: watch::Receiver<Bytes>,
) {
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(WS_MAX_INBOUND_BYTES))
        .max_frame_size(Some(WS_MAX_INBOUND_BYTES));
    let ws = match accept_async_with_config(stream, Some(cfg)).await {
        Ok(ws) => ws,
        Err(_) => return,
    };
    let (mut sink, mut source) = ws.split();

    loop {
        tokio::select! {
            changed = frame_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let bytes = frame_rx.borrow_and_update().clone(); // refcount bump only
                if bytes.len() <= 4 {
                    continue; // empty / header-only: skip
                }
                if sink.send(Message::Binary(bytes)).await.is_err() {
                    break;
                }
            }
            // Drain the read half so tungstenite answers Pings and reads Close; otherwise a conforming non-browser consumer times out and client bytes pile up. Cancel-safe.
            inbound = source.next() => {
                match inbound {
                    Some(Ok(_)) => {}   // control frames handled internally; discard data
                    _ => break,          // Close, error, or stream end
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn start_binds_to_random_port_and_accepts_pushes() {
        let server = PreviewServer::start().await.expect("start");
        assert!(server.port > 0);
        server.push_frame(4, 3, &[0; 12]);
        server.push_frame(0, 0, &[]);
    }

    /// One consumer only: a second connection retires the first, so a socket-leaking
    /// frontend cannot multiply the fan-out.
    #[tokio::test]
    async fn a_new_client_replaces_the_previous_one() {
        use std::time::Duration;
        let server = PreviewServer::start().await.expect("start");
        let url = format!("ws://127.0.0.1:{}", server.port);
        let (mut first, _) = tokio_tungstenite::connect_async(&url).await.expect("first client");
        // A completed handshake means the accept loop already spawned this client's task
        // and aborted the previous one.
        let (mut second, _) = tokio_tungstenite::connect_async(&url).await.expect("second client");

        server.push_frame(2, 1, &[7, 9]);
        let got = tokio::time::timeout(Duration::from_secs(2), second.next())
            .await
            .expect("second client receives in time")
            .expect("second client still open")
            .expect("second client frame ok");
        assert!(matches!(got, Message::Binary(ref b) if b[4..] == [7, 9]), "got {got:?}");

        let ended = tokio::time::timeout(Duration::from_secs(2), first.next())
            .await
            .expect("first client sees the close in time");
        assert!(
            matches!(ended, None | Some(Err(_)) | Some(Ok(Message::Close(_)))),
            "the earlier client must be disconnected, got {ended:?}"
        );
    }

    #[tokio::test]
    async fn two_servers_get_distinct_ports() {
        let a = PreviewServer::start().await.expect("a");
        let b = PreviewServer::start().await.expect("b");
        assert_ne!(a.port, b.port);
    }

    #[test]
    fn encode_emits_le_header_then_pixels() {
        let bytes = encode(4, 3, &[0xAA, 0xBB]);
        assert_eq!(&bytes[..2], &4u16.to_le_bytes());
        assert_eq!(&bytes[2..4], &3u16.to_le_bytes());
        assert_eq!(&bytes[4..], &[0xAA, 0xBB]);
    }

    /// Pin the zero-copy contract: cloning the encoded frame shares the buffer.
    #[test]
    fn encode_clone_shares_buffer() {
        let a = encode(4, 3, &[0xAA; 12]);
        let b = a.clone();
        assert_eq!(a.as_ptr(), b.as_ptr(), "Bytes::clone must share storage");
    }
}
