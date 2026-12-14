//! `on_inbound`, `InboundSinks`, `EchoStats`: every frame a consumer sends back, stamped on arrival, parsed, recorded.

use super::*;

/// Where a connection's inbound frames go: the evidence slot (read per frame) plus the two live counters the UI shows.
#[derive(Clone)]
pub(super) struct InboundSinks {
    pub(super) evidence: Current<Arc<Recording>>,
    pub(super) echo_count: Arc<AtomicU64>,
    pub(super) pong_rtt_us: Arc<AtomicU64>,
    pub(super) without_session: Arc<AtomicU64>,
    /// Packets connections skipped behind their broadcast queue, lifetime.
    pub(super) lagged: Arc<AtomicU64>,
    /// Emissions an echo is matched against for its live round trip.
    pub(super) ring: Arc<Mutex<EmissionRing>>,
    /// This second's matched round trips, swapped out by the fan-out ticker.
    pub(super) echo_window: Arc<Mutex<EchoWindow>>,
    pub(super) c_rt_last_us: Arc<AtomicU64>,
    pub(super) echoing_clients: Arc<AtomicUsize>,
    pub(super) on_consumer_left: ConsumerLeftFn,
}

impl InboundSinks {
    /// A connection read slower than its broadcast queue and skipped `n` packets: counted live, and into the session when open (`totals.consumer_lagged`). Rare, so the slot read is off the per-packet path.
    pub(super) fn note_lagged(&self, n: u64) {
        self.lagged.fetch_add(n, Ordering::Relaxed);
        if let Some(session) = self.evidence.read().as_ref() {
            session.note_consumer_lagged(n);
        }
    }
}

/// One consumer's presence in recordings: a `ConsumerConnected` row in each recording it is seen in
/// (at handshake, 1 Hz tick, close), `ConsumerDisconnected` + [`ConsumerLeftFn`] at close if one is
/// open. Never per frame.
pub(super) struct Presence<'a> {
    pub(super) peer: &'a str,
    /// Host wall at handshake: a row for a consumer present before Start lands later than this.
    pub(super) connected_wall_ts: f64,
}

impl Presence<'_> {
    /// The open recording, its `ConsumerConnected` written if not yet. `Weak`: a connection keeps no
    /// closed recording alive, and the held allocation keeps the address from being reused.
    /// `None`: no recording. One being stopped refuses the row, silently ([`journal`]).
    pub(super) fn announce(&self, inbound: &InboundSinks, announced: &mut Weak<Recording>) -> Option<Arc<Recording>> {
        let rec = inbound.evidence.read().clone()?;
        if !std::ptr::eq(announced.as_ptr(), Arc::as_ptr(&rec)) {
            *announced = Arc::downgrade(&rec);
            journal(&rec, JournalEvent::ConsumerConnected {
                peer: self.peer.to_string(),
                connected_wall_ts: self.connected_wall_ts,
            });
        }
        Some(rec)
    }

    /// The connection closed: announced first, so a consumer closing before its first tick in a new
    /// recording still has its `ConsumerConnected` ahead of the `ConsumerDisconnected`.
    pub(super) fn leave(&self, inbound: &InboundSinks, announced: &mut Weak<Recording>, remaining: usize, close_code: Option<u16>) {
        let Some(rec) = self.announce(inbound, announced) else { return };
        journal(&rec, JournalEvent::ConsumerDisconnected { peer: self.peer.to_string(), close_code });
        // Stop may have finished the journal since the announce: no report for a closed recording.
        if !rec.journal_finished() {
            (inbound.on_consumer_left)(self.peer, remaining, close_code);
        }
    }
}

/// A refusal is already counted by the journal (footer `journal_io_failures`); one racing Stop is
/// not a failure, so no warning for it.
fn journal(rec: &Recording, event: JournalEvent) {
    if let Err(e) = rec.emit_journal(event) {
        if !rec.journal_finished() {
            log::warn!("[broadcaster] consumer journal row refused: {e}");
        }
    }
}

/// The fan-out task's half of the live round-trip readout.
pub(super) struct EchoStats {
    pub(super) window: Arc<Mutex<EchoWindow>>,
    pub(super) mean_us: Arc<AtomicU64>,
    pub(super) max_us: Arc<AtomicU64>,
}

/// One inbound frame becomes at most one consumer row in the current session. Returns whether it was an echo.
/// The arrival stamp is taken first: nothing else can supply that measurement. A frame arriving with no session in the slot is dropped (each session's `totals.consumer_*` describe what it received). Junk is counted (`consumer_malformed`), never stored.
/// An echo is also timed live: `arrival - emitted` from the emission ring feeds the round-trip readout, the subtraction the offline report makes.
pub(super) fn on_inbound(
    msg: Message,
    peer: &Arc<str>,
    inbound: &InboundSinks,
    pings: &mut VecDeque<(u32, f64)>,
) -> bool {
    let arrival = host_wall_s();
    let mut was_echo = false;
    let session = inbound.evidence.read().clone();
    let blank = || ConsumerRow {
        kind: ConsumerRowKind::Note,
        peer: peer.clone(),
        device_id: None,
        device_ts: None,
        recv_ms_k: None,
        done_ms_k: None,
        rtt_ms: None,
        raw: None,
    };
    let row = match msg {
        Message::Binary(b) if b.len() == WireEcho::BYTES => {
            let slot = |i: usize| f64::from_le_bytes(b[i * 8..(i + 1) * 8].try_into().expect("8 bytes"));
            let id = slot(0);
            let device_ts = slot(1);
            let time = |i: usize| Some(slot(i)).filter(|v| !v.is_nan());
            inbound.echo_count.fetch_add(1, Ordering::Relaxed);
            was_echo = true;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let device_id = (id.is_finite() && id >= 0.0 && id <= f64::from(u32::MAX)).then_some(id as u32);
            // Live round trip, when the emission is still in the ring.
            if let Some(emitted) = device_id.and_then(|d| inbound.ring.lock().find(d, device_ts.to_bits())) {
                let rt_us = ((arrival - emitted) * 1_000_000.0).max(0.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let rt_us_int = rt_us as u64;
                inbound.c_rt_last_us.store(rt_us_int, Ordering::Relaxed);
                let mut w = inbound.echo_window.lock();
                w.sum_us += rt_us;
                w.n += 1;
                w.max_us = w.max_us.max(rt_us_int);
            }
            ConsumerRow {
                kind: ConsumerRowKind::Echo,
                device_id,
                device_ts: Some(device_ts),
                recv_ms_k: time(2),
                done_ms_k: time(3),
                ..blank()
            }
        }
        Message::Binary(_) => {
            if let Some(s) = session {
                s.note_consumer_malformed();
            }
            return false;
        }
        Message::Pong(p) => {
            let Some(seq) = p.get(0..4).map(|s| u32::from_le_bytes(s.try_into().expect("4 bytes"))) else {
                return false;
            };
            let Some(pos) = pings.iter().position(|&(s, _)| s == seq) else { return false };
            let (_, sent) = pings.remove(pos).expect("position from iter");
            let rtt_ms = (arrival - sent) * 1000.0;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            inbound.pong_rtt_us.store((rtt_ms * 1000.0).max(0.0) as u64, Ordering::Relaxed);
            ConsumerRow { kind: ConsumerRowKind::Pong, rtt_ms: Some(rtt_ms), ..blank() }
        }
        Message::Text(t) if t.len() > MAX_NOTE_BYTES => {
            if let Some(s) = session {
                s.note_consumer_malformed();
            }
            return false;
        }
        Message::Text(t) => match serde_json::from_str::<serde_json::Value>(t.as_str()) {
            Ok(raw) => ConsumerRow { raw: Some(raw), ..blank() },
            Err(_) => {
                if let Some(s) = session {
                    s.note_consumer_malformed();
                }
                return false;
            }
        },
        // Ping (tungstenite answers it), Close, raw Frame: nothing to record.
        _ => return false,
    };
    match session {
        Some(s) => s.emit_consumer(arrival, row),
        None => {
            inbound.without_session.fetch_add(1, Ordering::Relaxed);
        }
    }
    was_echo
}

