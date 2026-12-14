//! One two-way clock exchange: `ProbeExchange` -> `ProbeReply` -> `ProbeExchangeRecord`. Besides SR clock pairs, the one place a host reading sits beside a device reading on purpose. Here, not in `device`, because three layers share it: the tracker seam produces a record, the evidence writer serialises it unchanged (`evidence::schema::ClockProbeRow`), and offline analysis applies the same guard.

use serde::{Deserialize, Serialize};

use super::host_wall_s;


/// One completed two-way exchange, raw: host wall clock either side, the device's reading, and the round trip on the host monotonic clock (`clock_probe.jsonl.gz`). `device_s` is a plain `f64`, not [`super::DeviceTime`]: this record relates the two clocks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProbeExchangeRecord {
    /// Host wall clock at send, Unix seconds.
    pub host_send_s: f64,
    /// Host wall clock when the reply was in, Unix seconds; stamped before parsing.
    pub host_recv_s: f64,
    /// The device's reading, Unix seconds on its own clock.
    pub device_s: f64,
    /// Round trip on the host's monotonic clock, ms.
    pub rtt_ms: f64,
}

impl ProbeExchangeRecord {
    /// `(rtt_ms, device − host ms)`, offset against the midpoint of the two host reads. `None`
    /// when the wall clock moved against the monotonic clock by more than 1 ms (NTP slew or
    /// step) or the round trip is not positive. Same guard offline and live.
    #[must_use]
    pub fn offset(&self) -> Option<(f64, f64)> {
        let wall_ms = (self.host_recv_s - self.host_send_s) * 1000.0;
        if self.rtt_ms <= 0.0 || (wall_ms - self.rtt_ms).abs() > 1.0 {
            return None;
        }
        Some((self.rtt_ms, (self.device_s - (self.host_send_s + self.host_recv_s) / 2.0) * 1000.0))
    }
}

/// Host side of one exchange: wall stamp before the request, another when the reply is in, and the monotonic round trip between. Wall clock for the offset, monotonic for the round trip: a wall adjustment would give a near-zero or negative round trip that min-RTT selection would prefer.
pub struct ProbeExchange {
    started: std::time::Instant,
    t1_s: f64,
}

/// A [`ProbeExchange`] whose reply arrived. Stamped *before* the parse, so a slow parse
/// cannot lengthen the round trip.
pub struct ProbeReply {
    t1_s: f64,
    t2_s: f64,
    rtt_ms: f64,
}

impl ProbeExchange {
    #[must_use]
    pub fn begin() -> Self {
        Self { started: std::time::Instant::now(), t1_s: host_wall_s() }
    }

    /// Host wall clock at send, Unix seconds, for protocols that echo the client's time.
    #[must_use]
    pub fn sent_s(&self) -> f64 {
        self.t1_s
    }

    #[must_use]
    pub fn received(self) -> ProbeReply {
        let t2_s = host_wall_s();
        let rtt_ms = self.started.elapsed().as_secs_f64() * 1000.0;
        ProbeReply { t1_s: self.t1_s, t2_s, rtt_ms }
    }
}

impl ProbeReply {
    #[must_use]
    pub fn finish(self, device_s: f64) -> ProbeExchangeRecord {
        ProbeExchangeRecord { host_send_s: self.t1_s, host_recv_s: self.t2_s, device_s, rtt_ms: self.rtt_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_exchange_offsets_against_the_midpoint_and_refuses_a_moved_clock() {
        let clean = ProbeExchangeRecord {
            host_send_s: 1_772_000_000.000,
            host_recv_s: 1_772_000_000.004,
            device_s: 1_772_000_000.002 - 0.116,
            rtt_ms: 4.0,
        };
        let (rtt, off) = clean.offset().unwrap();
        assert!((rtt - 4.0).abs() < 1e-12);
        // Stamps near 1.77e9 s resolve to ~0.25 µs in f64, so a difference is exact to ~2.4e-4 ms.
        assert!((off + 116.0).abs() < 1e-3, "device − host in ms: {off}");
        // Wall clock jumped 5 ms during the exchange: wall span and monotonic RTT disagree (2.5 ms off).
        let moved = ProbeExchangeRecord { host_recv_s: 1_772_000_000.009, ..clean };
        assert!(moved.offset().is_none());
        assert!(ProbeExchangeRecord { rtt_ms: 0.0, ..clean }.offset().is_none());
        let json = serde_json::to_value(clean).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 4);
        assert_eq!(json["rtt_ms"], 4.0);
    }

    /// The Neon's Time Echo puts the host wall clock at send on the wire, not a constant.
    #[test]
    fn sent_s_is_the_host_wall_clock_at_begin() {
        let p = ProbeExchange::begin();
        assert!((p.sent_s() - host_wall_s()).abs() < 5.0);
    }
}
