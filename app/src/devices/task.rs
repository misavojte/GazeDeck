use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::oneshot;

use crate::event::{AppEvent, EventSink};
use crate::devices::DoneSignal;
use crate::orchestrator::{DeviceLiveState, log};
use gazedeck_core::device::DeviceStreams;
use gazedeck_core::telemetry::DeviceLink;
use gazedeck_core::projection::ProjectionStage;
use gazedeck_core::device::DeviceBlueprint;
use gazedeck_core::surface::SurfaceSet;
use gazedeck_core::live::{self, LiveInputs, LiveSinks};

// Background device task: the application-side shell around `gazedeck_core::live::spawn`. Owns client-facing concerns (log forwarding, frame WebSocket, the tickers behind `device:live_state` and `device:window`); the device-agnostic ProjectionStage wiring stays in `live::spawn`. Reports to an `EventSink`, not an `AppHandle`.

/// Everything one device's background task needs, built by `activate_device`: cluster handles under the orchestrator lock, then, outside it, the projection stage and the driver's streams, so an unreachable device fails that command instead of spawning a task with nothing to run.
pub struct DeviceTask {
    pub blueprint: DeviceBlueprint,
    pub live_state: Arc<parking_lot::Mutex<DeviceLiveState>>,
    pub broadcast: gazedeck_core::current::Current<tokio::sync::mpsc::Sender<gazedeck_core::egress::broadcaster::Outbound>>,
    pub stop_rx: oneshot::Receiver<()>,
    pub surfaces: SurfaceSet,
    pub evidence: gazedeck_core::current::Current<std::sync::Arc<gazedeck_core::recording::Recording>>,
    /// The driver's streams, connected at the control-API level; RTSP sessions come up in the driver's supervised tasks and report through `clock`'s stream links.
    pub streams: DeviceStreams,
    /// Built from the blueprint's calibration in `activate_device`, where a rejected camera matrix is an error the operator sees.
    pub projection: Arc<parking_lot::RwLock<ProjectionStage>>,
    pub clock: Arc<gazedeck_core::telemetry::DeviceTelemetry>,
    /// The session's episode trackers; the emit tick pushes this device's.
    pub episode_progress: crate::session::EpisodeProgressSlots,
}

impl DeviceTask {
    /// Runs the device until stopped, then releases `done` only after the driver has dropped every session.
    ///
    /// The pipeline runs as its own task so every way it ends (stop, early return, panic) comes back here and `done` drops after `finished` on all of them. `finished` is taken first: a panic unwinding the pipeline drops its `DeviceStreams`, and a handle still inside. The registry parks `done`'s handle, so the next activation of this id and a shutdown both wait for the driver's sessions to be gone.
    /// The wait on `finished` is unbounded; its waiters carry the bounds (`TEARDOWN_WAIT`, `SHUTDOWN_TEARDOWN_WAIT`).
    pub async fn run(mut self, events: EventSink, done: DoneSignal) {
        let dev_id = self.blueprint.device_id_numeric;
        let finished = self.streams.take_finished();
        if let Err(e) = tokio::spawn(self.pipeline(events)).await {
            log("WARN", format!("Device {dev_id}: the device task ended abnormally: {e}"));
        }
        finished.wait().await;
        drop(done);
    }

    async fn pipeline(self, events: EventSink) {
    let Self {
        blueprint,
        live_state,
        broadcast,
        mut stop_rx,
        surfaces,
        evidence,
        streams,
        projection,
        clock,
        episode_progress,
    } = self;
    let dev_id = blueprint.device_id_numeric;

    // Reporting channel 2: the same sink the driver's `DeviceLogFn` writes into (`GazeDeck::device_log`), one operator-facing stream per device.
    let log_to_ui = |events: &EventSink, level: &str, msg: String| {
        events(AppEvent::general(dev_id, level, msg));
    };

    events(AppEvent::DeviceConnected { device_id: dev_id });

    let (gaze_rx, video_rx, mut preview_rx, raw_video_rx, device_stop, _finished) = streams.into_parts();

    // The raw-video forwarder reads the evidence slot per NAL. H.264 SPS/PPS arrive only at stream start, so a session started after activation would record an undecodable bitstream: cache the latest SPS/PPS and replay them before the first timed NAL of each session.
    if let Some(mut rx) = raw_video_rx {
        let ev_slot = evidence.clone();
        tokio::spawn(async move {
            // Types inferred from the `nal.bytes` clones below: no direct `bytes` dependency in the tauri crate.
            let mut last_sps = None;
            let mut last_pps = None;
            let mut primed = false;
            while let Some(nal) = rx.recv().await {
                let bytes = nal.bytes;
                let unix_ts = nal.unix_ts;
                let gap_before = nal.gap_before;
                // NAL type is one byte past the 4-byte Annex B start code.
                match bytes.get(4).map(|b| b & 0x1F) {
                    Some(7) => last_sps = Some(bytes.clone()),
                    Some(8) => last_pps = Some(bytes.clone()),
                    _ => {}
                }
                match ev_slot.read().clone() {
                    Some(ev) => {
                        // Replay on the first timed NAL: parameter sets carry no timestamp, so this fires once per session without duplicating a set that is the current NAL.
                        if !primed && unix_ts.is_some() {
                            primed = true;
                            if let Some(sps) = &last_sps {
                                ev.emit_video(dev_id, sps.clone(), None, false);
                            }
                            if let Some(pps) = &last_pps {
                                ev.emit_video(dev_id, pps.clone(), None, false);
                            }
                        }
                        ev.emit_video(dev_id, bytes, unix_ts, gap_before);
                    }
                    // Session ended (or never started): re-prime the next one.
                    None => primed = false,
                }
            }
        });
    }

    // Raw frame WebSocket server for the live view, started for every client so a CLI-started session can be watched from the desktop app. Bounded latest-wins fan-out, no JPEG encoding (raw grayscale to the renderer's R8 texture); the preview channel is a latest-wins watch, so UI video cannot lag the stream.
    match gazedeck_core::egress::preview_ws::PreviewServer::start().await {
        Ok(fs) => {
            let port = fs.port;
            log_to_ui(&events, "INFO", format!("Frame WS on port {port}"));
            events(AppEvent::FrameServer { device_id: dev_id, port });

            tokio::spawn(async move {
                while preview_rx.changed().await.is_ok() {
                    let frame = preview_rx.borrow_and_update().clone();
                    if let Some(f) = frame {
                        // Refcount handoff, not a copy: the pooled buffer returns to the frame pool once every WS client has drained its `Bytes`.
                        fs.push_encoded_frame(f.wire_bytes());
                    }
                }
            });
        }
        Err(e) => {
            log_to_ui(&events, "WARN", format!("Frame WS failed: {e}"));
            drop(preview_rx);
        }
    };

    log_to_ui(&events, "INFO", "Streaming pipeline started".into());

    // Hand the projection stage and sinks to the headless pipeline (production: `metrics_tx: None`). The evidence slot is shared with the orchestrator. `projection_diag` is for the throughput ticker: refusal counters are `&self` atomics, read under the read lock the gaze path shares.
    let projection_diag = projection.clone();
    // Per-second device-time-binned telemetry for the strip charts; the 1 Hz tick re-sends the newest three bins (`device:window`, upserted by `t`).
    let bins = live::telemetry_bins();

    let mut handle = live::spawn(
        dev_id,
        blueprint.label.clone(),
        surfaces.clone(),
        LiveInputs {
            gaze_rx,
            video_rx,
            device_stop: Some(device_stop),
        },
        projection,
        LiveSinks {
            broadcast,
            metrics_tx: None,
            evidence,
            live_state: live_state.clone(),
            bins: bins.clone(),
            probe_offset: clock.probe_offset(),
        },
    );
    // The probe cell again, for the 1 Hz chip: offset, round trip, age.
    let probe_cell = clock.probe_offset();

    // Client tickers. Live state (gaze dot, tags, pose) at 30 Hz, a cadence exempt from per-packet cost rules, and the ceiling: a client wanting less samples the sink. Throughput counters integrate over 1 s windows.
    let mut emit_timer = tokio::time::interval(std::time::Duration::from_millis(33));
    let mut throughput_timer = tokio::time::interval(std::time::Duration::from_secs(1));
    let gaze_counter = handle.gaze_counter.clone();
    let video_counter = handle.video_counter.clone();
    let video_skip_counter = handle.video_skip_counter.clone();
    // Sustained detection-skip alarm: toast when the detector shed frames for 3 consecutive seconds, at most every 30 s.
    let mut skip_streak: u32 = 0;
    let mut last_skip_warn: Option<std::time::Instant> = None;
    // Cross-stream clock alarm: a refused sample produces no dot, so a gaze-vs-video clock disagreement would look like the surface leaving view. The engine counter is cumulative, so the window value is a delta.
    let mut lead_refusals_seen: u64 = 0;
    let mut lead_streak: u32 = 0;
    let mut last_lead_warn: Option<std::time::Instant> = None;
    // Link roll-up: consecutive 1 s windows with no gaze and no video, fed to `DeviceTelemetry::device_link`. `last_link` makes the silence toast edge-triggered. Reconnects are not toasted here: the supervisor reports every failed attempt.
    let mut silent_secs: u32 = 0;
    // Windows with gaze and every gaze stream up: `DeviceLink` reports gaze still recorded during a video loss only after a streak, so a bursty link cannot flip the operator's headline each second.
    let mut gaze_streak: u32 = 0;
    let streams = gazedeck_core::trackers::spec_for(blueprint.device_type).streams;
    let mut last_link = DeviceLink::Connecting;

    loop {
        tokio::select! {
            _ = &mut stop_rx => {
                handle.stop();
                break;
            }
            _ = throughput_timer.tick() => {
                let detected = video_counter.swap(0, Ordering::Relaxed);
                let skipped = video_skip_counter.swap(0, Ordering::Relaxed);
                let gaze_seen = gaze_counter.swap(0, Ordering::Relaxed);
                // Read under the read lock: atomics on `&self` so this 1 Hz sample never contends with the 200 Hz projector.
                let (lead_total, lead_worst, max_reproj_err_px, max_pose_age_ms) = {
                    let f = projection_diag.read();
                    (
                        f.refused_lead_count(),
                        f.worst_refused_pose_lead_seconds(),
                        // Ceiling for an over-determined fit, which the strip chart's dashed line and red residual chip are drawn against: the gate is two-level, so a six-tag frame is judged at 6.0 px and a chart drawing 2.0 px would paint every accepted frame red. Collapses to one value when the two-level rule is off.
                        gazedeck_core::projection::reproj_ceiling_px(
                            &f.config(),
                            gazedeck_core::projection::OVERDETERMINED_POSE_TAGS,
                        ),
                        f.max_pose_age_seconds() * 1000.0,
                    )
                };
                // Strip-chart bins: newest three of each ring every tick, so a straggler landing in a sent bin is corrected by the re-send. The residual gate rides along: the chart draws the limit in force.
                {
                    let (gaze, pose) = bins.lock().recent(3);
                    let probe = probe_cell.load().map(|r| {
                        gazedeck_core::live::ProbeStatusOut::from_batch(r.offset_s, r.rtt_ms, gazedeck_core::clock::host_wall_s() - r.host_s)
                    });
                    events(AppEvent::Window {
                        device_id: dev_id,
                        gaze,
                        pose,
                        max_reproj_err_px,
                        max_pose_age_ms,
                        probe,
                    });
                }
                let lead_window = lead_total.saturating_sub(lead_refusals_seen);
                lead_refusals_seen = lead_total;
                // A skipped frame was still a decoded frame that arrived.
                let data_seen = gaze_seen > 0 || detected > 0 || skipped > 0;
                // The silence clock runs only once the device has reached Streaming: zero data during connect (mDNS, RTSP SETUP/PLAY) is normal. A drop back to Connecting/Reconnecting/Failed restarts the grace period.
                // Relies on a stream being `Up` at its first anchored packet (`stream_loop::run_stream`), not at PLAY: the Neon takes 3.4-4.9 s to send its first Sender Report, and the link warn line would fire in every activation.
                let established = matches!(last_link, DeviceLink::Streaming | DeviceLink::Silent { .. });
                silent_secs = if established && !data_seen { silent_secs + 1 } else { 0 };
                let link = clock.device_link(gazedeck_core::device::gaze_stream_names(streams), gaze_seen > 0, detected > 0 || skipped > 0, silent_secs, &mut gaze_streak);
                {
                    let mut ls = live_state.lock();
                    ls.gaze_throughput = gaze_seen;
                    ls.detect_throughput = detected;
                    ls.detect_skipped = skipped;
                    ls.pose_lead_refusals = lead_window;
                    ls.pose_lead_worst_ms = lead_worst.map(|s| s * 1000.0);
                    ls.link = link.clone();
                }
                if matches!(link, DeviceLink::Silent { .. })
                    && !matches!(last_link, DeviceLink::Silent { .. })
                {
                    events(silent_link_log(dev_id, &blueprint.label, silent_secs));
                }
                last_link = link;
                skip_streak = if skipped > 0 { skip_streak + 1 } else { 0 };
                let warn_due = last_skip_warn.is_none_or(|t| t.elapsed().as_secs() >= 30);
                if skip_streak >= 3 && warn_due {
                    last_skip_warn = Some(std::time::Instant::now());
                    log_to_ui(&events, "WARN", format!(
                        "AprilTag detection keeping {detected} of {} fps; surface pose rate is reduced. \
                         Consider a profile with cheaper detection (higher quad_decimate, more nthreads).",
                        detected + skipped,
                    ));
                }

                // Same 3 s streak / 30 s throttle as the skip alarm, but on a rate: one refusal a second at 200 Hz (0.5%) is delivery jitter that bracketing absorbs, and warning on noise trains the operator to ignore the toast that matters. Trip point 2% of the window's samples: an order of magnitude above the jitter floor. Against `gaze_seen`, not a nominal rate: the Neon's 200 Hz is handset-dependent.
                let lead_rate_high = gaze_seen > 0
                    && lead_window * 50 > gaze_seen; // > 2%
                lead_streak = if lead_rate_high { lead_streak + 1 } else { 0 };
                let lead_warn_due = last_lead_warn.is_none_or(|t| t.elapsed().as_secs() >= 30);
                if lead_streak >= 3 && lead_warn_due {
                    last_lead_warn = Some(std::time::Instant::now());
                    log_to_ui(&events, "WARN", format!(
                        "Refusing {lead_window} of {gaze_seen} gaze samples this second: no surface \
                         pose at or before them, only one timestamped up to {:.1} ms ahead. Check \
                         that the surface is in view; if it is, the gaze and scene-video clock \
                         mappings may disagree (footer.json `clock_sync` says which).",
                        lead_worst.unwrap_or(0.0) * 1000.0,
                    ));
                }
            }
            _ = emit_timer.tick() => {
                events(crate::session::live_state_event(dev_id, &live_state, &episode_progress, std::time::Instant::now()));
            }
        }
    }

    handle.join().await;

    events(AppEvent::DeviceDisconnected { device_id: dev_id });
    }
}

/// Link: restates `DeviceLink::Silent`, whose banner names the Wi-Fi remedy.
pub(crate) fn silent_link_log(device_id: u32, label: &str, silent_secs: u32) -> AppEvent {
    AppEvent::device_log(
        device_id,
        "WARN",
        format!(
            "{label}: connection open but no gaze or video for {silent_secs} s. \
             Check the device's Wi-Fi; the stream reconnects on its own once \
             data resumes or the link is torn down.",
        ),
        gazedeck_core::logging::LogTopic::Link,
    )
}
