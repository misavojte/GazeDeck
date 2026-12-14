use super::*;

const TEST_BACKOFF: Backoff = Backoff { initial_ms: 1, max_ms: 2, refresh_after: None };
/// One stream per kind, as the Neon.
const NEON_LIKE: &[StreamSpec] = &[
    StreamSpec { name: "gaze", kinds: &[PacketKind::Gaze], backoff: TEST_BACKOFF, silence_secs: 15 },
    StreamSpec { name: "video", kinds: &[PacketKind::Scene], backoff: TEST_BACKOFF, silence_secs: 3 },
];
/// Gaze and video on one session, as the G3.
const G3_LIKE: &[StreamSpec] = &[StreamSpec {
    name: "tobii",
    kinds: &[PacketKind::Gaze, PacketKind::Scene],
    backoff: TEST_BACKOFF,
    silence_secs: 3,
}];

fn flowing(link: &DeviceLink) -> bool {
    match link {
        DeviceLink::Reconnecting { gaze_flowing, .. } | DeviceLink::Failed { gaze_flowing, .. } => *gaze_flowing,
        other => panic!("not a lost link: {other:?}"),
    }
}

/// Video lost while gaze still arrives: the operator is told gaze is still recorded only when every gaze stream is up AND gaze arrived. Asymmetric: one bad window clears it, two good ones restore it, so a bursty link flips the headline once per loss, not every second.
#[test]
fn gaze_flowing_needs_every_gaze_stream_up_and_gaze_in_window() {
    let t = DeviceTelemetry::default();
    t.link_up("gaze");
    t.link_up("video");
    let mut streak = 0;
    for _ in 0..3 {
        assert_eq!(t.device_link(gaze_stream_names(NEON_LIKE), true, true, 0, &mut streak), DeviceLink::Streaming);
    }
    t.link_down("video", 1, "no UDP packet in 3 s".into());
    // Window gaze counts 180, 0, 140, 0, then two seen windows.
    let got: Vec<bool> = [true, false, true, false, true, true]
        .into_iter()
        .map(|seen| flowing(&t.device_link(gaze_stream_names(NEON_LIKE), seen, false, 0, &mut streak)))
        .collect();
    assert_eq!(got, [true, false, false, false, false, true], "one flip per loss, back after 2 seen windows");

    t.link_failed("video", "decoder init".into());
    assert!(
        matches!(t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut streak), DeviceLink::Failed { gaze_flowing: true, .. }),
        "video failed fatally, gaze still recorded"
    );

    let t = DeviceTelemetry::default();
    t.link_up("video");
    t.link_down("gaze", 1, "reset by peer".into());
    let mut streak = 5;
    assert!(
        !flowing(&t.device_link(gaze_stream_names(NEON_LIKE), true, true, 0, &mut streak)),
        "gaze stream down: counts left in the window are not flow"
    );
    t.link_up("gaze");
    t.link_down("video", 1, "RTSP 454".into());
    assert!(!flowing(&t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut streak)), "first window after gaze is back");
    assert!(flowing(&t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut streak)));

    let t = DeviceTelemetry::default();
    t.link_connecting("tobii", 2, Some("reset by peer".into()));
    let mut streak = 5;
    assert!(
        !flowing(&t.device_link(gaze_stream_names(G3_LIKE), true, false, 0, &mut streak)),
        "one session carries both: reconnecting means no gaze"
    );
}

/// Link precedence the operator acts on: fatal failure, then a stream down or reconnecting (has a cause), then a first connect in flight, then (all up) data versus silence. Silence needs [`SILENT_AFTER_SECS`] empty windows, so the partial first second is not a fault.
#[test]
fn device_link_precedence_and_silence_threshold() {
    let t = DeviceTelemetry::default();
    assert_eq!(t.device_link(gaze_stream_names(NEON_LIKE), false, false, 0, &mut 0), DeviceLink::Connecting, "no streams yet");

    t.link_connecting("gaze", 1, None);
    t.link_connecting("video", 1, None);
    assert_eq!(t.device_link(gaze_stream_names(NEON_LIKE), false, false, 0, &mut 0), DeviceLink::Connecting);

    t.link_up("gaze");
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0),
        DeviceLink::Connecting,
        "gaze flowing does not make the device streaming while video is on its first connect"
    );

    t.link_up("video");
    assert_eq!(t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0), DeviceLink::Streaming);
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), false, false, SILENT_AFTER_SECS - 1, &mut 0),
        DeviceLink::Streaming,
        "one empty window is grace, not a fault"
    );
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), false, false, SILENT_AFTER_SECS, &mut 0),
        DeviceLink::Silent { seconds: SILENT_AFTER_SECS }
    );

    t.link_down("video", 1, "reset by peer".into());
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0),
        DeviceLink::Reconnecting {
            stream: "video".into(),
            attempt: 1,
            error: Some("reset by peer".into()),
            gaze_flowing: false,
        },
        "a stream down outranks data still flowing on the other one"
    );

    t.link_connecting("video", 2, Some("reset by peer".into()));
    assert!(
        matches!(t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0), DeviceLink::Reconnecting { attempt: 2, .. }),
        "a second attempt is a reconnect, not a first connect"
    );

    t.link_failed("gaze", "decoder init".into());
    assert!(matches!(t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0), DeviceLink::Failed { .. }));
}

/// After `refresh_after` failures the supervisor resets `fails`, so the next try is attempt 1 again; it carries `last_error`, and an outage must not read as a calm first connect.
#[test]
fn a_first_attempt_after_a_failure_is_still_reconnecting() {
    let t = DeviceTelemetry::default();
    t.link_up("gaze");
    t.link_connecting("video", 1, Some("RTSP read timed out".into()));
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0),
        DeviceLink::Reconnecting { stream: "video".into(), attempt: 1, error: Some("RTSP read timed out".into()), gaze_flowing: false }
    );
}

/// Two streams down: the one failing longest names the device's link (the persistent cause), whatever the map order.
#[test]
fn two_streams_down_the_longest_failing_one_is_shown() {
    let t = DeviceTelemetry::default();
    t.link_down("gaze", 4, "connection refused".into());
    t.link_down("video", 1, "RTSP 454".into());
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0),
        DeviceLink::Reconnecting { stream: "gaze".into(), attempt: 4, error: Some("connection refused".into()), gaze_flowing: false }
    );
    t.link_down("gaze", 1, "connection refused".into());
    t.link_connecting("video", 3, Some("RTSP 454".into()));
    assert_eq!(
        t.device_link(gaze_stream_names(NEON_LIKE), true, false, 0, &mut 0),
        DeviceLink::Reconnecting { stream: "video".into(), attempt: 3, error: Some("RTSP 454".into()), gaze_flowing: false }
    );
}

/// Zero-copy preview path: `wire_bytes` must borrow the pooled buffer; `Bytes::copy_from_slice` would add a 1.92 MB memcpy per frame at 1600x1200 @ 30 Hz and defeat `FramePool`.
#[test]
fn gray_frame_wire_bytes_borrows_the_pooled_buffer() {
    let pool = crate::decode::FramePool::new(4);
    let frame = Arc::new(GrayFrame {
        data: pool.acquire(64),
        width: 4,
        height: 3,
    });
    let src = frame.data.wire_bytes().as_ptr();
    let wire = frame.wire_bytes();
    assert_eq!(
        wire.as_ptr(),
        src,
        "wire_bytes must borrow the frame's buffer, not copy it"
    );
    assert_eq!(
        wire.clone().as_ptr(),
        src,
        "Bytes::clone must stay a refcount bump"
    );
}

/// The buffer outlives the frame handle: a WebSocket client may still be draining its `Bytes` after the preview watch moved on.
#[test]
fn wire_bytes_keeps_the_frame_alive_after_the_handle_drops() {
    let frame = Arc::new(GrayFrame {
        data: crate::decode::PooledBuffer::standalone(vec![0xAB; 12]),
        width: 4,
        height: 3,
    });
    let wire = frame.wire_bytes();
    drop(frame);
    // 4-byte header + 12 pixels, still readable with no live handle.
    assert_eq!(wire.len(), 16);
    assert_eq!(&wire[4..], &[0xABu8; 12]);
}


fn obs(sr_accepted: u64, retained: usize, mean: f64, rejected: u32, age: f64)
    -> MediaObservation
{
    MediaObservation {
        window: ClockWindow {
            sr_accepted,
            retained,
            mean_sr_interval_s: Some(mean),
            ..ClockWindow::default()
        },
        sr_rejected: rejected,
        first_rejected_ntp: (rejected > 0).then_some(2_085_978_496.0),
        sr_age_s: Some(age),
    }
}

/// One entry per `(stream, media)`, latest wins, ordered: the footer is a scientific record and identical input must give byte-identical evidence.
#[test]
fn clock_telemetry_keys_by_stream_and_track_in_a_stable_order() {
    let t = DeviceTelemetry::default();
    t.observe("video", 0, 1, obs(3, 3, 5.0, 0, 1.0));
    t.observe("gaze", 0, 2, obs(4, 4, 5.0, 0, 0.5));
    t.observe("gaze", 0, 2, obs(5, 5, 5.1, 2, 0.2));

    let snap = t.snapshot();
    assert_eq!(snap.len(), 2, "two media, not three observations");
    assert_eq!(snap[0].0, "gaze");
    assert_eq!(snap[1].0, "video");
    assert_eq!(snap[0].2.window.sr_accepted, 5, "latest observation wins");
    assert_eq!(snap[0].2.sr_rejected, 2);
}

/// A reconnect is detected from the session epoch, not a report count running backwards (a fast-flapping supervisor would reach the old count unseen).
#[test]
fn clock_telemetry_counts_a_restart_from_the_session_epoch() {
    let t = DeviceTelemetry::default();
    t.observe("gaze", 0, 7, obs(8, 8, 5.0, 0, 1.0));
    assert_eq!(t.snapshot()[0].2.restarts, 0);

    // New connection, and the count happens to be *equal*, not lower.
    t.observe("gaze", 0, 8, obs(8, 8, 5.0, 0, 0.1));
    assert_eq!(t.snapshot()[0].2.restarts, 1, "a counter compare would miss this");

    // Growth within the new session is not another restart.
    t.observe("gaze", 0, 8, obs(9, 8, 5.0, 0, 0.1));
    assert_eq!(t.snapshot()[0].2.restarts, 1);
}

/// `sr_rejected` and `sr_age_s` are instantaneous upstream, so a snapshot at stop erases a recovered episode; the peaks keep the footer honest about a session that began with a bad clock.
#[test]
fn clock_telemetry_keeps_the_worst_of_the_two_self_clearing_counters() {
    let t = DeviceTelemetry::default();
    t.observe("gaze", 0, 1, obs(0, 0, 5.0, 3, 9.0));
    t.observe("gaze", 0, 1, obs(1, 1, 5.0, 0, 0.1));

    let c = t.snapshot()[0].2;
    assert_eq!(c.sr_rejected, 0, "the phone recovered");
    assert_eq!(c.sr_rejected_peak, 3, "but three reports were refused first");
    assert_eq!(c.first_rejected_ntp, Some(2_085_978_496.0), "and this says why");
    assert_eq!(c.last_sr_age_s, Some(0.1));
    assert_eq!(c.worst_sr_age_s, Some(9.0));
}

/// The pair buffer is bounded: a multi-day activation evicts the oldest and counts.
#[test]
fn clock_pairs_are_kept_in_order_and_capped_with_evictions_counted() {
    let t = DeviceTelemetry::default();
    let pair = |i: usize| ClockPair {
        device_s: 1_772_000_000.0 + i as f64,
        host_s: 1_772_000_000.5 + i as f64,
    };
    t.record_clock_pairs("gaze", 0, (0..MAX_CLOCK_PAIRS).map(pair).collect());
    t.record_clock_pairs("video", 0, (MAX_CLOCK_PAIRS..MAX_CLOCK_PAIRS + 10).map(pair).collect());

    let (kept, dropped) = t.take_clock_pairs();
    assert_eq!(kept.len(), MAX_CLOCK_PAIRS);
    assert_eq!(dropped, 10);
    assert_eq!(kept[0].pair.device_s, 1_772_000_010.0, "the oldest ten were evicted");
    assert_eq!(kept[0].stream, "gaze");
    let last = kept.last().unwrap();
    assert_eq!(last.stream, "video");
    assert_eq!(last.pair.device_s, 1_772_000_000.0 + (MAX_CLOCK_PAIRS + 9) as f64);
    t.record_clock_pairs("gaze", 1, vec![]);
    // A take is a drain: the next session starts from what arrives after, and the eviction count restarts.
    assert_eq!(t.take_clock_pairs(), (vec![], 0));
}

/// A fresh `DeviceStreams` with throw-away channels; senders are returned so receivers do not see an immediate close.
#[allow(clippy::type_complexity)]
fn make_streams() -> (
    DeviceStreams,
    tokio::sync::oneshot::Receiver<()>,
    (
        GazeSender,
        mpsc::Sender<Vec<SceneRegistration>>,
        watch::Sender<Option<Arc<GrayFrame>>>,
    ),
) {
    let (g_tx, g_rx) = gaze_queue_with_capacity(1);
    let (v_tx, v_rx) = mpsc::channel(1);
    let (p_tx, p_rx) = watch::channel(None);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    (
        DeviceStreams::new(g_rx, v_rx, p_rx, None, stop_tx, crate::device::DriverFinished::pair().1),
        stop_rx,
        (g_tx, v_tx, p_tx),
    )
}

#[tokio::test]
async fn stop_fires_signal_and_is_idempotent() {
    let (mut streams, stop_rx, _keepalive) = make_streams();
    streams.stop();
    // Second call must not panic; stop_tx was taken on the first call.
    streams.stop();
    assert!(stop_rx.await.is_ok(), "first stop() should have signalled");
}

/// One spelling per tracker: serde's, both ways.
#[test]
fn wire_name_is_the_serde_name() {
    for t in [DeviceType::Neon, DeviceType::TobiiG3] {
        assert_eq!(serde_json::to_value(t).unwrap(), serde_json::json!(t.wire_name()), "{t:?}");
        assert_eq!(serde_json::from_value::<DeviceType>(serde_json::json!(t.wire_name())).unwrap(), t);
    }
}
