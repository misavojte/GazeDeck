//! `ProjectionTask`: the per-batch gaze loop: drain, project, broadcast, record.

use super::*;
use crate::egress::broadcaster::{WireHeader, WireRecord};
use crate::projection::GazeProjection;
use crate::surface::MAX_SURFACES;

/// Dedicated 200 Hz gaze task, independent of the video loop so decoding never delays gaze. One `ProjectionStage` read lock per arrival batch (~1-3 µs/sample), released before broadcasting.
/// `surface` is captured by value: part of the session's scientific contract, must not change mid-session.
pub(super) struct ProjectionTask {
    pub(super) dev_id: u32,
    pub(super) gaze_rx: GazeReceiver,
    pub(super) projection: Arc<RwLock<ProjectionStage>>,
    pub(super) live_state: Arc<Mutex<DeviceLiveState>>,
    pub(super) surfaces: SurfaceSet,
    pub(super) broadcast: Current<mpsc::Sender<Outbound>>,
    pub(super) evidence: Current<Arc<Recording>>,
    pub(super) metrics_tx: Option<mpsc::Sender<MetricsEvent>>,
    pub(super) counter: Arc<AtomicU64>,
    pub(super) bins: Arc<Mutex<SecondBins>>,
    /// The newest two-way probe batch for the live `A`: one relaxed load per burst.
    pub(super) probe_offset: Arc<crate::telemetry::ProbeOffsetCell>,
}

impl ProjectionTask {
    pub(super) async fn run(self) {
        let Self {
            dev_id,
            mut gaze_rx,
            projection,
            live_state,
            surfaces,
            broadcast,
            evidence,
            metrics_tx,
            counter,
            bins,
            probe_offset,
        } = self;

        // Arrival batches: Neon gaze reaches the host in bursts (measured: median 8 samples over ~35 ms, ~52 ms apart). Every sample is projected; the pose ring picks each anchor by the sample's own device timestamp. Projecting only the newest lost 97% of samples (measured).
        // The queue is drained in one call (`GAZE_CAPACITY`, sized from the measured burst distribution; an 8-slot mpsc lost most bursts' tails), then sorted by device time: newest means newest by device clock, never arrival.
        let mut batch: Vec<GazeSample> = Vec::with_capacity(GAZE_CAPACITY);
        // Every surface's answer per sample, not only the rank's (`gazedeck-gaze/1`).
        let mut answers: Vec<GazeProjection> = Vec::with_capacity(GAZE_CAPACITY);
        let mut projections: Vec<Result<Projection, Refusal>> = Vec::with_capacity(GAZE_CAPACITY);
        // The same samples on the validation surface where the rank chose another; read only by a validation capture.
        let mut on_validation: Vec<Option<Projection>> = Vec::with_capacity(GAZE_CAPACITY);
        let multi_surface = surfaces.len() > 1;
        let validation_surface = surfaces.validation_surface().map(|(i, _)| i);
        let mut gaze_scratch: BinScratch<GazeBin> = BinScratch::new();

        loop {
            batch.clear();
            if !gaze_rx.recv_batch(&mut batch).await {
                break;
            }
            batch.sort_unstable_by(|a, b| a.timestamp.0.total_cmp(&b.timestamp.0));

            // Snapshot the evidence slot once per batch so all its rows land in one session.
            let ev_now = evidence.read().clone();

            // One read lock per burst, each refusal carries its own `Refusal`. Never one `has_pose` flag per batch: the ring is never cleared, so it latches true and mislabels later refusals as freshness drops (measured: 8 642 registration / 301 gate).
            answers.clear();
            projections.clear();
            on_validation.clear();
            // Lag for the strip's anchor age. The stage reads the same atomic per sample, so in the burst a validation episode changes it the strip may use the old lag.
            let scene_lag_s;
            {
                let engine = projection.read();
                scene_lag_s = engine.scene_lag_s();
                answers.extend(batch.iter().map(|g| engine.project_all(g)));
                projections.extend(answers.iter().map(|a| a.chosen));
                if multi_surface && ev_now.is_some() {
                    on_validation.extend(batch.iter().zip(&projections).map(|(g, p)| match (p, validation_surface) {
                        (Ok(p), Some(v)) if p.surface != v => engine.project_on_surface(g, v),
                        _ => None,
                    }));
                }
            }

            // Emission instant, stamped once before the fan-out so `wall_ts` never postdates the socket write a consumer's echo is measured against.
            let emitted_wall = crate::clock::host_wall_s();

            // Newest probe batch, once per burst; the live `A` goes blank past `LIVE_PROBE_MAX_AGE_S`.
            let probe_offset_s = probe_offset
                .load()
                .filter(|r| emitted_wall - r.host_s <= LIVE_PROBE_MAX_AGE_S)
                .map(|r| r.offset_s);

            counter.fetch_add(batch.len() as u64, Ordering::Relaxed);

            // Pixel/valid from the newest sample; surface point from the newest projected one, keeping the dot alive when only the burst's tail was refused.
            {
                let newest = batch.last().expect("batch holds at least `first`");
                let newest_proj = projections.iter().rev().find_map(|p| p.as_ref().ok());
                let mut ls = live_state.lock();
                ls.gaze_px = Some((newest.x, newest.y));
                ls.gaze_raw_norm = Some((newest.raw_x_norm, newest.raw_y_norm));
                ls.gaze_valid = newest.valid.unwrap_or(false);
                if let Some(p) = newest_proj {
                    let SurfaceNorm { x: x_norm, y: y_norm } = normalise(&surfaces, p);
                    ls.gaze_mm = Some((p.x_mm, p.y_mm));
                    ls.gaze_norm = Some((x_norm, y_norm));
                    ls.gaze_surface = Some(p.surface);
                } else {
                    ls.gaze_mm = None;
                    ls.gaze_norm = None;
                    ls.gaze_surface = None;
                }
            }

            gaze_scratch.clear();
            // One read guard per burst: the slot cannot change mid-loop. Borrowed, not cloned (200x/s per device).
            let sink = broadcast.read();
            let sink = sink.as_ref();
            for (i, (gaze, projected)) in batch.iter().zip(projections.iter()).enumerate() {
                // Q1 platform-pipeline latency: F1 ingress to this emission point, host-monotonic.
                let latency_ms = gaze
                    .host_ingress
                    .map(|t| t.elapsed().as_secs_f64() * 1000.0);

                // Strip latencies: `A` from ingress instant and probe offset, anchor age from device time alone.
                let a_ms = match (latency_ms, probe_offset_s) {
                    (Some(lat), Some(o)) => {
                        Some((emitted_wall - lat / 1000.0 + o - gaze.timestamp.secs()) * 1000.0)
                    }
                    _ => None,
                };
                let pose_age_ms = projected
                    .as_ref()
                    .ok()
                    .map(|p| (gaze.timestamp - p.used_pose_device_ts + scene_lag_s) * 1000.0);
                {
                    let bin = gaze_scratch.bin(bin_key(gaze.timestamp));
                    bin.note(projected);
                    bin.note_latency(a_ms, latency_ms, pose_age_ms);
                }

                // Every sample goes out, refused ones included: silence never means "no pose". `try_send` never awaits.
                if let Some(tx) = sink {
                    let sent = tx.try_send(Outbound::Frame(frame(dev_id, gaze, &answers[i], &surfaces, emitted_wall)));
                    // A stalled fan-out task: this sample never reaches a consumer. Counted.
                    if let (Err(mpsc::error::TrySendError::Full(_)), Some(ev)) = (sent, &ev_now) {
                        ev.note_broadcast_fanin_drop(dev_id);
                    }
                }

                if let Ok(p) = projected {
                    let SurfaceNorm { x: x_norm, y: y_norm } = normalise(&surfaces, p);
                    if let Some(ref ev) = ev_now {
                        let on_v = on_validation.get(i).copied().flatten().map(|pv| {
                            let n = normalise(&surfaces, &pv);
                            gaze_row_projected(gaze, &pv, &answers[i], n.x, n.y, latency_ms)
                        });
                        ev.emit_gaze_with_validation_at(
                            dev_id,
                            emitted_wall,
                            gaze_row_projected(gaze, p, &answers[i], x_norm, y_norm, latency_ms),
                            on_v,
                        );
                    }
                    if let Some(ref tx) = metrics_tx {
                        let _ = tx.try_send(MetricsEvent::F2GazeEgress {
                            device_id: dev_id,
                            seq: gaze.source_seq.unwrap_or(0),
                            t: std::time::Instant::now(),
                            x_mm: p.x_mm,
                            y_mm: p.y_mm,
                            ok: true,
                        });
                    }
                } else {
                    if let Some(ref ev) = ev_now {
                        let refusal = projected.as_ref().err().copied().unwrap_or(Refusal::NoAnchor);
                        ev.emit_gaze_at(
                            dev_id,
                            emitted_wall,
                            gaze_row_unprojected(gaze, refusal, &answers[i], latency_ms),
                        );
                    }
                    if let Some(ref tx) = metrics_tx {
                        // Registration failure / freshness refusal: still emit so analysis flags drops.
                        let _ = tx.try_send(MetricsEvent::F2GazeEgress {
                            device_id: dev_id,
                            seq: gaze.source_seq.unwrap_or(0),
                            t: std::time::Instant::now(),
                            x_mm: 0.0,
                            y_mm: 0.0,
                            ok: false,
                        });
                    }
                }
            }

            // Telemetry bins: the whole burst under one lock, after the read lock is released.
            {
                let mut b = bins.lock();
                for (key, delta) in &gaze_scratch.bins {
                    b.merge_gaze(*key, delta);
                }
            }
        }
    }
}

/// One `gazedeck-gaze/1` frame: header, then every surface's record in profile order.
#[inline]
pub(crate) fn frame(dev_id: u32, gaze: &GazeSample, a: &GazeProjection, surfaces: &SurfaceSet, emitted_wall_s: f64) -> BroadcastPacket {
    let mut records = [WireRecord::refused(Refusal::NoAnchor.wire_status()); MAX_SURFACES];
    for (r, answer) in records.iter_mut().zip(a.surfaces()) {
        *r = match answer {
            Ok(p) => {
                let n = normalise(surfaces, p);
                WireRecord::projected(n.x, n.y, p.metric)
            }
            Err(refusal) => WireRecord::refused(refusal.wire_status()),
        };
    }
    BroadcastPacket {
        header: WireHeader {
            device_id: f64::from(dev_id),
            device_ts: gaze.timestamp.secs(),
            gaze_surface: on_surface(a, surfaces).map_or(-1.0, f64::from),
            eye_h_deg: a.eye_deg[0],
            eye_v_deg: a.eye_deg[1],
        },
        records,
        // Bounded by MAX_SURFACES through SurfaceSet::validate.
        #[allow(clippy::cast_possible_truncation)]
        surfaces: a.surfaces().len() as u8,
        emitted_wall_s,
    }
}

/// The surface the gaze is on: the rank's choice when the point lies on it (edges included), else `None`.
#[inline]
fn on_surface(a: &GazeProjection, surfaces: &SurfaceSet) -> Option<u8> {
    let p = a.chosen.as_ref().ok()?;
    let n = normalise(surfaces, p);
    ((0.0..=1.0).contains(&n.x) && (0.0..=1.0).contains(&n.y)).then_some(p.surface)
}

/// A projection's 0–1 coordinates on its surface. Stage and set come from one profile,
/// so the index is in range; the first-surface fallback only stops a harness panicking.
#[inline]
fn normalise(surfaces: &SurfaceSet, p: &Projection) -> SurfaceNorm {
    let s = surfaces.get(p.surface).or_else(|| surfaces.as_slice().first());
    s.map_or(SurfaceNorm { x: f64::NAN, y: f64::NAN }, |s| s.normalize_point(SurfaceMm::new(p.x_mm, p.y_mm)))
}
