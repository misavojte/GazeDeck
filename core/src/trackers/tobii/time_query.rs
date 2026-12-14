//! Tobii Pro Glasses 3 clock probe: the recording unit's clock, read directly.
//!
//! The G3 has no time-echo service and no NTP server (the Developer Guide v1.6 §4.6 describes an NTP client, but its access-point table reads "NTP: Not available"). What it has is `system.time`: the unit's UTC wall clock as an RFC 3339 string with decimal seconds (microseconds), readable over the REST shim like any property (§3.4.1).
//!
//! A GET bracketed by two host stamps is the same two-way measurement as the Neon's Time Echo (`device::ProbeExchange` holds the arithmetic): device stamp against the midpoint of the host reads, error at most half the round trip, smallest round trip least queued, with a finer device stamp (microsecond, not whole ms). Sign device - host, like every `TimeEchoSample`.
//!
//! One clock: §6 of the guide has every stream timestamp from the one physical clock its RTCP Sender Reports carry, so the offset read here is the offset of the Unix seconds `rtp_to_unix` produces; `analysis::delivery` rests the G3's `A` on it, not on the Sender-Report lower bound. The report's one-sided same-clock bound and the latency bench check the claim on hardware.
//!
//! Protocol only: one HTTP GET and its parse; cadence, warm-up, recording, reconnect and the batch summary are `device::clock_probe`'s. A shim closing after each answer costs a handshake, not accuracy (the stamps bracket the request either way).
//!
//! Untested on hardware: a unit could disagree on the property path (`system.time`) or the response shape (bare JSON string or `{"body": ...}`; both accepted). A wrong guess lands in the footer as `time_echo.failures` with no samples, and the analysis falls back to the Sender-Report lower bound and says so.

use crate::device::{ClockProbe, ProbeExchange, ProbeExchangeRecord};
use crate::error::NetworkError;
use crate::trackers::tobii::http_api::TobiiApiClient;

/// The footer's `time_echo.method` for this probe.
pub const METHOD: &str = "tobii g3 rest system.time: HTTP GET, device stamp RFC 3339 to the microsecond";

pub struct G3ClockProbe {
    client: TobiiApiClient,
}

impl G3ClockProbe {
    /// No I/O here: the client connects lazily; the engine's warm-up exchange pays for it.
    #[must_use]
    pub fn new(address: &str, port: u16) -> Self {
        Self { client: TobiiApiClient::new(address, port) }
    }
}

impl ClockProbe for G3ClockProbe {
    const METHOD: &'static str = METHOD;

    async fn exchange(&mut self) -> Result<ProbeExchangeRecord, NetworkError> {
        let exchange = ProbeExchange::begin();
        let text = self.client.system_time().await?;
        // Stamped before the parse: its microseconds are not the network's.
        let reply = exchange.received();
        let device_s = parse_system_time(&text)?;
        Ok(reply.finish(device_s))
    }
}

/// `system.time`'s RFC 3339 value as Unix seconds: `Z` or a numeric offset, with or without fractional seconds (the guide sets time in both spellings, §4.6, and reads it back in UTC, §4.7).
pub fn parse_system_time(text: &str) -> Result<f64, NetworkError> {
    let dt = chrono::DateTime::parse_from_rfc3339(text.trim()).map_err(|e| {
        NetworkError::Payload(format!("g3 clock probe: system.time {text:?} is not RFC 3339: {e}"))
    })?;
    #[allow(clippy::cast_precision_loss)]
    Ok(dt.timestamp() as f64 + f64::from(dt.timestamp_subsec_nanos()) * 1e-9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::clock_probe::run_batch;
    use chrono::{SecondsFormat, TimeZone, Utc};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn system_time_parses_the_guides_spellings_to_the_same_instant() {
        // Developer Guide v1.6 §4.6: the UTC and +02:00 spellings of one instant; 2020-07-16 00:00:00 UTC is 1 594 857 600.
        let utc = parse_system_time("2020-07-16T07:56:04.089725Z").unwrap();
        let local = parse_system_time("2020-07-16T09:56:04.089725+02:00").unwrap();
        assert!((utc - 1_594_886_164.089_725).abs() < 1e-6, "{utc}");
        assert!((utc - local).abs() < 1e-9);
        // Whole seconds and surrounding whitespace are fine; garbage is not.
        assert!((parse_system_time(" 2020-07-16T07:56:04Z\n").unwrap() - 1_594_886_164.0).abs() < 1e-9);
        let err = parse_system_time("16/07/2020 07:56").unwrap_err();
        assert!(err.to_string().contains("not RFC 3339"), "{err}");
    }

    /// Hold the thread for `delay`; see `neon::time_echo::tests::spin_for` for why not
    /// `tokio::time::sleep` on Windows.
    fn spin_for(delay: Duration) {
        let end = std::time::Instant::now() + delay;
        while std::time::Instant::now() < end {
            std::hint::spin_loop();
        }
    }

    /// A recording-unit stand-in: answers `GET /rest/system.time` with its own clock `offset_ms` ahead of the host's, as the bare JSON string (or the `{"body": ...}` envelope when `enveloped`), after `delay` spent entirely on the request leg. `Connection: close`: every exchange is its own connection.
    async fn mock_unit(offset_ms: f64, delay: Duration, enveloped: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    let mut byte = [0u8; 1];
                    while !req.ends_with(b"\r\n\r\n") && sock.read_exact(&mut byte).await.is_ok() {
                        req.push(byte[0]);
                    }
                    let path_ok = req.starts_with(b"GET /rest/system.time ");
                    spin_for(delay);
                    let now_s = crate::clock::host_wall_s() + offset_ms / 1000.0;
                    #[allow(clippy::cast_possible_truncation)]
                    let secs = now_s.floor() as i64;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let nanos = ((now_s - now_s.floor()) * 1e9) as u32;
                    let stamp = Utc
                        .timestamp_opt(secs, nanos)
                        .single()
                        .unwrap()
                        .to_rfc3339_opts(SecondsFormat::Micros, true);
                    let body = if enveloped {
                        format!("{{\"body\":\"{stamp}\"}}")
                    } else {
                        format!("\"{stamp}\"")
                    };
                    let (status, body) = if path_ok { ("200 OK", body) } else { ("404 Not Found", String::new()) };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        port
    }

    /// The min-RTT estimate recovers a planted offset to within half the round trip; the sign
    /// is device - host. No quantisation slack: the unit stamps to the microsecond.
    #[tokio::test]
    async fn min_rtt_sample_recovers_the_planted_offset_within_half_the_round_trip() {
        let planted = -116_000.0;
        let port = mock_unit(planted, Duration::from_millis(3), false).await;
        let mut probe = G3ClockProbe::new("127.0.0.1", port);
        let s = run_batch(&mut probe, 20, true, None).await.unwrap().unwrap();
        assert_eq!(s.n, 20);
        assert_eq!(s.method, METHOD);
        assert!(s.rtt_ms_min >= 3.0, "rtt {} must include the injected delay", s.rtt_ms_min);
        let bound = s.rtt_ms_min / 2.0 + 0.01;
        assert!(
            (s.offset_ms_min_rtt - planted).abs() <= bound,
            "offset {} vs planted {planted}, bound {bound}",
            s.offset_ms_min_rtt
        );
        // Delay entirely on the request leg biases every exchange high by rtt/2, never low.
        assert!(s.offset_ms_median >= planted - 0.01, "median {}", s.offset_ms_median);
        assert!(s.host_s > 1.6e9);
    }

    /// The `{"body": …}` envelope reads the same as the bare string.
    #[tokio::test]
    async fn an_enveloped_reply_is_read_too() {
        let port = mock_unit(250.0, Duration::ZERO, true).await;
        let mut probe = G3ClockProbe::new("127.0.0.1", port);
        let s = run_batch(&mut probe, 5, false, None).await.unwrap().unwrap();
        assert_eq!(s.n, 5);
        assert!((s.offset_ms_min_rtt - 250.0).abs() <= s.rtt_ms_min / 2.0 + 0.01, "{}", s.offset_ms_min_rtt);
    }

    /// A unit that does not serve the property fails the exchange, which the engine counts:
    /// the footer shows `failures` with no samples and the analysis falls back, flagged.
    #[tokio::test]
    async fn a_unit_without_the_property_fails_the_exchange() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });
        let mut probe = G3ClockProbe::new("127.0.0.1", port);
        let err = probe.exchange().await.unwrap_err();
        assert!(err.to_string().contains("404"), "{err}");
    }
}
