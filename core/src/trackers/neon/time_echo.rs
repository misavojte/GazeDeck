//! Pupil Labs Time Echo client: the Companion app's clock, read directly. Protocol (the vendor's `pupil_labs.realtime_api.time_echo`): TCP service on `time_echo_port` from `/api/status`; the client sends its clock as a big-endian `u64` of Unix ms, the server echoes it then sends its own clock (both `u64` BE ms). The two-way estimate has an uncertainty of half the round trip; the smallest round trip is the least queued. Sign here is device - host (the vendor reports host - device).
//!
//! Role: the device-host offset `analysis::delivery` rests `A` on, in place of the Sender-Report pairs (`ClockPair`). It measured that estimator's error: 17 ms at session start, 62 ms four minutes in, on a Neon link whose Sender Reports queued behind the stream while this service read a clock drifting 9 ppm. A one-way minimum-delay estimator cannot tell a standing queue from a clock; a two-way exchange can. Every tracker runs a two-way probe through `device::clock_probe` into the same footer block and raw sidecar; the pairs are the flagged lower-bound fallback. Never used live.
//!
//! Resolution: the wire carries whole ms both ways, so the device stamp is quantised to 1 ms (+-0.5 ms per exchange); host stamps keep microseconds. Recorded as [`METHOD`].
//!
//! Protocol only: connect, one exchange. Cadence, warm-up, recording, reconnect and the batch summary are `device::clock_probe`'s.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;

use crate::device::{ClockProbe, ProbeExchange, ProbeExchangeRecord};
use crate::error::NetworkError;

/// The footer's `time_echo.method` for this probe.
pub const METHOD: &str = "pupil-labs time echo: TCP echo of the host's clock, device stamp in whole ms";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(1);

pub struct TimeEchoProbe {
    rd: OwnedReadHalf,
    wr: OwnedWriteHalf,
}

impl TimeEchoProbe {
    pub async fn connect(address: &str, port: u16) -> Result<Self, NetworkError> {
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((address, port)))
            .await
            .map_err(|_| NetworkError::Payload(format!("time echo: connect to {address}:{port} timed out")))?
            .map_err(NetworkError::io("time echo connect"))?;
        let _ = stream.set_nodelay(true);
        let (rd, wr) = stream.into_split();
        Ok(Self { rd, wr })
    }
}

impl ClockProbe for TimeEchoProbe {
    const METHOD: &'static str = METHOD;

    async fn exchange(&mut self) -> Result<ProbeExchangeRecord, NetworkError> {
        let exchange = ProbeExchange::begin();
        // The wire carries whole ms; host stamps keep their sub-ms part locally.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let sent = (exchange.sent_s() * 1000.0).floor() as u64;
        self.wr
            .write_all(&sent.to_be_bytes())
            .await
            .map_err(NetworkError::io("time echo write"))?;
        let mut buf = [0u8; 16];
        // A timeout abandons this connection only; the engine reconnects after the period.
        tokio::time::timeout(EXCHANGE_TIMEOUT, self.rd.read_exact(&mut buf))
            .await
            .map_err(|_| NetworkError::Payload("time echo: reply timed out".into()))?
            .map_err(NetworkError::io("time echo read"))?;
        let reply = exchange.received();
        let echo = u64::from_be_bytes(buf[0..8].try_into().expect("8 bytes"));
        let device = u64::from_be_bytes(buf[8..16].try_into().expect("8 bytes"));
        if echo != sent {
            return Err(NetworkError::Payload(format!("time echo: reply echoed {echo}, sent {sent}")));
        }
        #[allow(clippy::cast_precision_loss)]
        Ok(reply.finish(device as f64 / 1000.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::clock_probe::run_batch;
    use tokio::net::TcpListener;

    fn host_ms() -> f64 {
        crate::clock::host_wall_s() * 1000.0
    }

    /// Hold the calling thread for `delay`, to within scheduler jitter. Not `tokio::time::sleep`: on Windows a timed sleep is quantised to the 15.6 ms system timer (a 3 ms sleep took 3 to 19 ms and the median-offset assertion failed). Blocking the test runtime is fine: the only other task is the client, waiting on this reply.
    fn spin_for(delay: Duration) {
        let end = std::time::Instant::now() + delay;
        while std::time::Instant::now() < end {
            std::hint::spin_loop();
        }
    }

    /// A Companion stand-in: echoes the request and appends its own clock, `offset_ms` ahead
    /// of the host's, after `delay` spent entirely on the request leg (worst-case asymmetry).
    async fn mock_server(offset_ms: f64, delay: Duration, echo_correctly: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 8];
            while sock.read_exact(&mut buf).await.is_ok() {
                spin_for(delay);
                let mut reply = [0u8; 16];
                let echo = if echo_correctly { buf } else { [0u8; 8] };
                reply[0..8].copy_from_slice(&echo);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let now = (host_ms() + offset_ms).floor() as u64;
                reply[8..16].copy_from_slice(&now.to_be_bytes());
                if sock.write_all(&reply).await.is_err() {
                    break;
                }
            }
        });
        port
    }

    /// The min-RTT estimate recovers a planted offset to within half the round trip; sign is device - host.
    #[tokio::test]
    async fn min_rtt_sample_recovers_the_planted_offset_within_half_the_round_trip() {
        let planted = 12_345.0;
        let port = mock_server(planted, Duration::from_millis(3), true).await;
        let mut probe = TimeEchoProbe::connect("127.0.0.1", port).await.unwrap();
        let s = run_batch(&mut probe, 20, true, None).await.unwrap().unwrap();
        assert_eq!(s.n, 20);
        assert_eq!(s.method, METHOD);
        assert!(s.rtt_ms_min >= 3.0, "rtt {} must include the injected delay", s.rtt_ms_min);
        // Wire quantisation adds up to 1 ms on top of the asymmetry bound.
        let bound = s.rtt_ms_min / 2.0 + 1.0;
        assert!(
            (s.offset_ms_min_rtt - planted).abs() <= bound,
            "offset {} vs planted {planted}, bound {bound}",
            s.offset_ms_min_rtt
        );
        // The whole delay sits on the request leg, so each estimate is `planted + rtt_i / 2`: the median is biased high by half the median round trip; `spin_for` pins the delay so round trips cluster near the minimum, keeping the min-RTT bound valid.
        assert!(
            s.offset_ms_median >= planted - 1.0,
            "asymmetry on the request leg biases high, never low: median {}",
            s.offset_ms_median
        );
        assert!(
            (s.offset_ms_median - planted).abs() <= bound + 2.0,
            "median {} vs planted {planted}, bound {}",
            s.offset_ms_median,
            bound + 2.0
        );
        assert!(s.host_s > 1.6e9);
    }

    /// A server that does not echo the request is not the time echo service: refuse.
    #[tokio::test]
    async fn a_reply_that_does_not_echo_the_request_is_refused() {
        let port = mock_server(0.0, Duration::ZERO, false).await;
        let mut probe = TimeEchoProbe::connect("127.0.0.1", port).await.unwrap();
        let err = probe.exchange().await.unwrap_err();
        assert!(err.to_string().contains("echoed"), "{err}");
    }
}
