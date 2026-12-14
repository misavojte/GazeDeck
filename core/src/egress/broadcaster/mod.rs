//! `Broadcaster`: the WebSocket server that hands every gaze sample, refused ones included, to consumers as one `gazedeck-gaze/1` frame, after a `hello` text frame (re-sent in order when the app replaces it). Consumer echoes, pongs and notes go into the current recording via `try_send`, never touching the send path.
use std::collections::VecDeque;
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use bytes::{Bytes, BytesMut};
use parking_lot::Mutex;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::accept_async_with_config;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::recording::{ConsumerRow, ConsumerRowKind, JournalEvent};
use crate::clock::host_wall_s;
use crate::current::Current;
use crate::recording::Recording;

mod packet;
mod emission_ring;
mod hello;
mod inbound;
#[cfg(test)]
mod tests;

use emission_ring::*;
use inbound::*;
pub use packet::{frame_bytes, BroadcastPacket, Outbound, WireEcho, WireField, WireHeader, WireRecord};
pub use hello::{Hello, HelloDevice, HelloSession, HelloSurface, PROTOCOL, STATUS_LEGEND};

/// One pool chunk holds ~1024 one-surface frames (~5 s at 200 Hz), fewer at more
/// surfaces: amortises allocation while a slow subscriber cannot pin a multi-MB Vec.
const POOL_CHUNK_BYTES: usize = frame_bytes(1) * 1024;

/// Upper bound on packets coalesced into one flush per client: only already-queued samples are taken, so it never delays anything; the cap stops a stalled socket piling the backlog into tungstenite. 32 is ~160 ms of 200 Hz gaze.
const MAX_COALESCED_PACKETS: usize = 32;

/// Handshake deadline: a peer that never sends the HTTP upgrade would park its task forever (it is never counted: `client_count` holds consumers past the handshake). A timeout is safe here: expiry abandons the whole connection, so no framing desyncs.
const WS_HANDSHAKE_TIMEOUT_SECS: u64 = 10;

/// Inbound frame ceiling. Legitimate traffic is a 32-byte echo or a short JSON note; the tungstenite default (64 MiB) would let one client force that much buffering on a LAN-facing port.
const WS_MAX_INBOUND_BYTES: usize = 64 * 1024;

/// Ping interval per connection. Browsers answer in their network process, so the
/// round trip is the transport floor beneath the echo, even when nothing echoes.
const PING_PERIOD: std::time::Duration = std::time::Duration::from_secs(1);
/// Pings awaiting a pong per connection; older ones are forgotten.
const MAX_OUTSTANDING_PINGS: usize = 8;

/// Largest text frame parsed and stored as a note (test-page notes ~200 bytes).
/// Larger is counted malformed *before* parsing, so a consumer cannot spend this
/// task's time on JSON or grow the bundle by the 64 KiB frame cap per message.
const MAX_NOTE_BYTES: usize = 4096;

/// Told once per consumer leaving while a recording is open: `(peer ip:port, consumers remaining, close code)`.
/// Close code `None`: the connection ended without a WebSocket Close frame (crash, kill, link loss).
/// Leaving with no recording open is not told (broadcast-only sessions included).
/// Called on the connection's task: must not block. Not per packet, so `dyn`.
pub type ConsumerLeftFn = Arc<dyn Fn(&str, usize, Option<u16>) + Send + Sync>;

/// WebSocket gaze broadcaster: clients connect to `ws://{host}:{port}` and receive one binary frame per gaze sample (layout named in the hello). Feed samples through `data_tx`; [`Broadcaster::stop`] tears down.
pub struct Broadcaster {
    pub data_tx: mpsc::Sender<Outbound>,
    stop_tx: Option<oneshot::Sender<()>>,
    pub host: String,
    pub port: u16,
    pub throughput: Arc<AtomicU64>,
    pub client_count: Arc<AtomicUsize>,
    /// Echoes received over the broadcaster's lifetime (live readout; the per-session record is the evidence stream).
    pub echo_count: Arc<AtomicU64>,
    /// Latest ping round trip, µs, any connection. `0` until the first pong.
    pub last_pong_rtt_us: Arc<AtomicU64>,
    /// Well-formed inbound frames dropped because no evidence session was in the slot.
    /// Live only, but not silent: a consumer connecting between broadcaster start and
    /// session start loses its first notes here, the only trace.
    pub inbound_without_session: Arc<AtomicU64>,
    /// Gaze packets consumers skipped by reading slower than their broadcast queue (256),
    /// over the broadcaster's lifetime. Per recording: footer `totals.consumer_lagged`.
    pub consumer_lagged: Arc<AtomicU64>,
    /// Connections whose last echo is younger than `ECHOING_WINDOW`. Beside
    /// `client_count`: `0` of `1` means delivery latency will not be measured.
    pub echoing_clients: Arc<AtomicUsize>,
    /// Latest echo round trip (emission to arrival), µs; `0` until the first matched echo.
    pub c_rt_last_us: Arc<AtomicU64>,
    /// Mean and max echo round trip over the last complete second, µs; `0` if none.
    pub c_rt_mean_us: Arc<AtomicU64>,
    pub c_rt_max_us: Arc<AtomicU64>,
    /// The [`Hello`] text last handed to the fan-out task, so an identical hello is sent once, and its sequence number.
    hello: Mutex<(u64, Utf8Bytes)>,
}

impl Broadcaster {
    /// Bind and start serving; binds *before* returning so a taken port is a real `Err`. `evidence` is read per inbound frame (never captured). `hello` is every connection's first frame ([`Broadcaster::set_hello`] changes it). Each consumer's presence is journalled in the open recording (`ConsumerConnected`/`ConsumerDisconnected`) and its leaving told to `on_consumer_left`.
    pub async fn start(
        host: &str,
        port: u16,
        hello: &Hello,
        evidence: Current<Arc<Recording>>,
        on_consumer_left: ConsumerLeftFn,
    ) -> Result<Self, crate::error::NetworkError> {
        let addr = format!("{host}:{port}");
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(crate::error::NetworkError::io(format!(
                "broadcaster bind failed on {addr}"
            )))?;
        let bound_port = listener.local_addr().map_or(port, |a| a.port());
        log::info!("[broadcaster] listening on ws://{host}:{bound_port}");

        let throughput = Arc::new(AtomicU64::new(0));
        let client_count = Arc::new(AtomicUsize::new(0));
        let echo_count = Arc::new(AtomicU64::new(0));
        let last_pong_rtt_us = Arc::new(AtomicU64::new(0));
        let inbound_without_session = Arc::new(AtomicU64::new(0));
        let consumer_lagged = Arc::new(AtomicU64::new(0));
        let echoing_clients = Arc::new(AtomicUsize::new(0));
        let c_rt_last_us = Arc::new(AtomicU64::new(0));
        let c_rt_mean_us = Arc::new(AtomicU64::new(0));
        let c_rt_max_us = Arc::new(AtomicU64::new(0));
        let (data_tx, data_rx) = mpsc::channel::<Outbound>(256);
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let hello = Utf8Bytes::from(hello.to_json());

        let ring = Arc::new(Mutex::new(EmissionRing::new()));
        let echo_window = Arc::new(Mutex::new(EchoWindow::default()));
        tokio::spawn(run(
            listener,
            data_rx,
            stop_rx,
            hello.clone(),
            throughput.clone(),
            client_count.clone(),
            ring.clone(),
            EchoStats { window: echo_window.clone(), mean_us: c_rt_mean_us.clone(), max_us: c_rt_max_us.clone() },
            InboundSinks {
                evidence,
                echo_count: echo_count.clone(),
                pong_rtt_us: last_pong_rtt_us.clone(),
                without_session: inbound_without_session.clone(),
                lagged: consumer_lagged.clone(),
                ring,
                echo_window,
                c_rt_last_us: c_rt_last_us.clone(),
                echoing_clients: echoing_clients.clone(),
                on_consumer_left,
            },
        ));

        Ok(Self {
            data_tx,
            stop_tx: Some(stop_tx),
            host: host.to_string(),
            port: bound_port,
            throughput,
            client_count,
            echo_count,
            last_pong_rtt_us,
            inbound_without_session,
            consumer_lagged,
            echoing_clients,
            c_rt_last_us,
            c_rt_mean_us,
            c_rt_max_us,
            hello: Mutex::new((0, hello)),
        })
    }

    /// Replace the hello. It rides the frames' own queue: every open connection gets it after the frames already queued and before any sent after (the app calls it before a new profile's pipeline starts), so no frame of a new length precedes its hello. A later connection sends it first. Returns whether it changed; an identical hello is not re-sent. A full queue waits for room on a spawned task rather than drop the hello; a later hello queued first wins, the fan-out drops the overtaken one by sequence number (Start, Stop and deactivations set hellos microseconds apart).
    pub fn set_hello(&self, hello: &Hello) -> bool {
        let text = Utf8Bytes::from(hello.to_json());
        let seq = {
            let mut current = self.hello.lock();
            if current.1.as_str() == text.as_str() {
                return false;
            }
            current.0 += 1;
            current.1 = text.clone();
            current.0
        };
        if let Err(mpsc::error::TrySendError::Full(msg)) = self.data_tx.try_send(Outbound::Hello(seq, text)) {
            let tx = self.data_tx.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _ = tx.send(msg).await;
                });
            }
        }
        true
    }

    /// Stop serving: the listener drops (port released), the broadcast sender drops
    /// (clients see `Closed`). Idempotent.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn run(
    listener: TcpListener,
    mut data_rx: mpsc::Receiver<Outbound>,
    mut stop_rx: oneshot::Receiver<()>,
    hello: Utf8Bytes,
    throughput: Arc<AtomicU64>,
    client_count: Arc<AtomicUsize>,
    ring: Arc<Mutex<EmissionRing>>,
    echo_stats: EchoStats,
    inbound: InboundSinks,
) {
    // The broadcast channel carries `Message`s: a frame's `Bytes` built once, refcount-bumped to every client, the hello in the same queue to stay ordered.
    let (bcast_tx, _bcast_rx) = broadcast::channel::<Message>(256);
    // The hello last queued: first frame of a connection subscribed now, and what a
    // lagged connection re-sends.
    let (published_tx, published_rx) = watch::channel(hello);
    let mut published_seq = 0u64;

    let mut sent_in_window: u64 = 0;
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));

    // Per-broadcaster bump-allocator pool, task-local: no lock.
    let mut pool = PacketPool::new();

    loop {
        tokio::select! {
            _ = &mut stop_rx => {
                log::info!("[broadcaster] stopping");
                break;
            }
            accepted = listener.accept() => {
                if let Ok((stream, peer)) = accepted {
                    let _ = stream.set_nodelay(true);
                    // Subscribed and the hello taken on this task, between two queue writes: the
                    // connection's first frame describes exactly the frames queued after it.
                    let bcast_rx = bcast_tx.subscribe();
                    let first = published_rx.borrow().clone();
                    let count = client_count.clone();
                    let peer: Arc<str> = peer.to_string().into();
                    tokio::spawn(handle_client(
                        stream,
                        peer,
                        bcast_rx,
                        first,
                        published_rx.clone(),
                        count,
                        inbound.clone(),
                    ));
                }

                // Accept errors (reset mid-handshake, fd pressure) are transient: keep serving.
            }
            data = data_rx.recv() => {
                match data {
                    Some(Outbound::Hello(seq, text)) => {
                        if seq > published_seq {
                            published_seq = seq;
                            published_tx.send_replace(text.clone());
                            let _ = bcast_tx.send(Message::Text(text));
                        }
                    }
                    Some(Outbound::Frame(sample)) => {
                        let packet = pool.build_packet(&sample);
                        // One short uncontended lock per frame (tens of ns): the ring lets an echo be
                        // timed live against its emission.
                        ring.lock().push(sample.device_id(), sample.header.device_ts.to_bits(), sample.emitted_wall_s);
                        let _ = bcast_tx.send(Message::Binary(packet));
                        sent_in_window += 1;
                    }
                    None => break,
                }
            }
            _ = interval.tick() => {
                throughput.store(sent_in_window, Ordering::Relaxed);
                sent_in_window = 0;
                let w = std::mem::take(&mut *echo_stats.window.lock());
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
                let mean = if w.n > 0 { (w.sum_us / w.n as f64).max(0.0) as u64 } else { 0 };
                echo_stats.mean_us.store(mean, Ordering::Relaxed);
                echo_stats.max_us.store(w.max_us, Ordering::Relaxed);
            }
        }
    }
}

async fn handle_client(
    stream: tokio::net::TcpStream,
    peer: Arc<str>,
    mut bcast_rx: broadcast::Receiver<Message>,
    first: Utf8Bytes,
    published: watch::Receiver<Utf8Bytes>,
    count: Arc<AtomicUsize>,
    inbound: InboundSinks,
) {
    // Bound the handshake and cap inbound frames (see the const docs). A failure
    // abandons the connection, never counted.
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(WS_MAX_INBOUND_BYTES))
        .max_frame_size(Some(WS_MAX_INBOUND_BYTES));
    let ws = match tokio::time::timeout(
        std::time::Duration::from_secs(WS_HANDSHAKE_TIMEOUT_SECS),
        accept_async_with_config(stream, Some(cfg)),
    )
    .await
    {
        Ok(Ok(ws)) => ws,
        _ => return,
    };
    let (mut sink, mut source) = ws.split();
    let mut return_early = false;

    if sink.send(Message::Text(first)).await.is_err() {
        return;
    }
    // A consumer from here: counted, and journalled in each recording it is present in.
    count.fetch_add(1, Ordering::Relaxed);
    let presence = Presence { peer: &peer, connected_wall_ts: host_wall_s() };
    let mut announced: Weak<Recording> = Weak::new();
    presence.announce(&inbound, &mut announced);
    let mut close_code: Option<u16> = None;

    // Ping bookkeeping: `(seq, host_wall_s at send)`, newest at the back.
    let mut ping_tick = tokio::time::interval(PING_PERIOD);
    ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ping_seq: u32 = 0;
    let mut pings: VecDeque<(u32, f64)> = VecDeque::with_capacity(MAX_OUTSTANDING_PINGS);
    // Echo state of this connection, folded into the shared `echoing_clients` on each
    // transition (at most once a second), never per echo.
    let mut last_echo: Option<std::time::Instant> = None;
    let mut counted_echoing = false;

    loop {
        tokio::select! {
            // Inbound: echoes, pongs, notes. Bounded work on this task only (a parse, one slot
            // read, one ring lookup, one `try_send`), never touching projection or outbound.
            msg = source.next() => {
                match msg {
                    Some(Ok(msg)) => {
                        if let Message::Close(frame) = &msg {
                            // 1005: Close frame without a code (RFC 6455 7.1.5).
                            close_code = Some(frame.as_ref().map_or(1005, |f| u16::from(f.code)));
                        }
                        if on_inbound(msg, &peer, &inbound, &mut pings) {
                            last_echo = Some(std::time::Instant::now());
                        }
                    }
                    _ => break,
                }
            }
            _ = ping_tick.tick() => {
                // A recording published since the last tick learns this consumer is present.
                presence.announce(&inbound, &mut announced);
                let echoing = last_echo.is_some_and(|t| t.elapsed() < ECHOING_WINDOW);
                if echoing != counted_echoing {
                    if echoing {
                        inbound.echoing_clients.fetch_add(1, Ordering::Relaxed);
                    } else {
                        inbound.echoing_clients.fetch_sub(1, Ordering::Relaxed);
                    }
                    counted_echoing = echoing;
                }
                ping_seq = ping_seq.wrapping_add(1);
                if pings.len() >= MAX_OUTSTANDING_PINGS {
                    pings.pop_front();
                }
                pings.push_back((ping_seq, host_wall_s()));
                let payload = Bytes::copy_from_slice(&ping_seq.to_le_bytes());
                if sink.send(Message::Ping(payload)).await.is_err() {
                    break;
                }
            }
            data = bcast_rx.recv() => {
                match data {
                    Ok(msg) => {
                        // `SinkExt::send` is start_send + flush, a write syscall per frame (nodelay on): feed this sample, drain what is *already* queued behind it, flush once. No added latency: nothing waits for more (a timer batch would trade gaze latency for syscalls). A hello in the same queue goes out in order.
                        if sink.feed(msg).await.is_err() {
                            break;
                        }
                        let mut coalesced = 0usize;
                        while coalesced < MAX_COALESCED_PACKETS {
                            match bcast_rx.try_recv() {
                                Ok(more) => {
                                    if sink.feed(more).await.is_err() {
                                        return_early = true;
                                        break;
                                    }
                                    coalesced += 1;
                                }
                                // Overrun while draining: the skipped samples are gone, and a hello may have been
                                // among them; count them, re-send the current hello, keep going.
                                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                                    inbound.note_lagged(n);
                                    let text = published.borrow().clone();
                                    if sink.feed(Message::Text(text)).await.is_err() {
                                        return_early = true;
                                        break;
                                    }
                                    continue;
                                }
                                Err(_) => break,
                            }
                        }
                        if return_early || sink.flush().await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        inbound.note_lagged(n);
                        let text = published.borrow().clone();
                        if sink.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
    // A consumer that stopped reading parks this task in a flush, so it sees no `Lagged`
    // until the consumer reads again. One that never does is counted here, at the close.
    if let Err(broadcast::error::TryRecvError::Lagged(n)) = bcast_rx.try_recv() {
        inbound.note_lagged(n);
    }
    if counted_echoing {
        inbound.echoing_clients.fetch_sub(1, Ordering::Relaxed);
    }
    let remaining = count.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
    presence.leave(&inbound, &mut announced, remaining, close_code);
}
