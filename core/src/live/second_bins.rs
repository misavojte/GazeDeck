//! `SecondBins`: one-second bins of gaze fate and latency keyed by device time; feeds `device:window`.

use super::*;
use crate::surface::MAX_SURFACES;

/// Per-second telemetry binned by **device time** for the strip charts; read by the 1 Hz `device:window` ticker, which re-sends the newest few bins (the frontend upserts by `t`).
/// Device time, not arrival: Neon gaze arrives in ~8-sample bursts, so a host-clock window holds +-1 burst (+-4 % jitter); gaze stamps sit on exact 5 ms ticks, so a bin holds the nominal count unless samples are missing. Both rings share the key.
/// A bin is never closed: a straggler changes it and the next tick re-sends it. Bins older than the newest seven are evicted, older stragglers dropped.
/// Locked once per gaze batch and once per frame batch (tasks accumulate into a `BinScratch` first); not part of [`DeviceLiveState`], which is cloned at 30 Hz.
#[derive(Debug, Default)]
pub struct SecondBins {
    pub(super) gaze: BTreeMap<i64, GazeBin>,
    pub(super) pose: BTreeMap<i64, PoseBin>,
}

/// Bins retained per ring, in device seconds.
pub const BIN_RING_LEN: usize = 8;

/// Device-second bin key. `as i64` saturates and maps NaN to 0; NaN cannot reach the pipeline (clock-model invariant 2).
#[inline]
#[must_use]
pub fn bin_key(device_ts: DeviceTime) -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    {
        device_ts.secs().floor() as i64
    }
}

/// Sum, count and max of one latency over a bin. No percentiles: a second holds 200 samples, so a p99 is two of them.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct LatencyAcc {
    pub sum_ms: f64,
    pub n: u64,
    pub max_ms: Option<f64>,
}

impl LatencyAcc {
    #[inline]
    pub(super) fn note(&mut self, ms: f64) {
        self.sum_ms += ms;
        self.n += 1;
        self.max_ms = Some(self.max_ms.map_or(ms, |m| m.max(ms)));
    }

    pub(super) fn merge(&mut self, d: &Self) {
        self.sum_ms += d.sum_ms;
        self.n += d.n;
        self.max_ms = max_opt(self.max_ms, d.max_ms);
    }

    #[allow(clippy::cast_precision_loss)]
    pub(super) fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum_ms / self.n as f64)
    }
}

/// Fate and latency of the gaze samples within one device second.
/// `seen = projected + tracker_invalid + refused_stale + refused_lead + no_pose`.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct GazeBin {
    pub seen: u64,
    pub projected: u64,
    /// The tracker marked the sample invalid: not projected, status 0 on every surface (`gazedeck-gaze/1`).
    pub tracker_invalid: u64,
    pub refused_stale: u64,
    pub refused_lead: u64,
    /// No usable surface plane: [`Refusal::NoAnchor`] plus the rare [`Refusal::OffPlane`]; neither is a temporal gate.
    pub no_pose: u64,
    /// `A`, glasses + phone + network to ingress, ms: `arrival + o - device_ts`, `o` the newest two-way probe batch. Empty while no batch is fresh ([`LIVE_PROBE_MAX_AGE_S`]): a stale offset would draw a queue as a clock.
    pub a_ms: LatencyAcc,
    /// `B`, GazeDeck ingress to emission, ms (Q1, `latency_ms`).
    pub b_ms: LatencyAcc,
    /// Age of the anchor pose each projected sample used, ms (anchor instant incl. scene lag minus pose device time); the number the freshness gate acts on.
    pub pose_age_ms: LatencyAcc,
}

impl GazeBin {
    #[inline]
    pub(super) fn note(&mut self, outcome: &Result<Projection, Refusal>) {
        self.seen += 1;
        match outcome {
            Ok(_) => self.projected += 1,
            Err(Refusal::Invalid) => self.tracker_invalid += 1,
            Err(Refusal::Stale) => self.refused_stale += 1,
            Err(Refusal::Lead) => self.refused_lead += 1,
            Err(Refusal::NoAnchor | Refusal::OffPlane) => self.no_pose += 1,
        }
    }

    /// The three latencies of one sample, each `None` when unmeasurable.
    #[inline]
    pub(super) fn note_latency(&mut self, a_ms: Option<f64>, b_ms: Option<f64>, pose_age_ms: Option<f64>) {
        if let Some(v) = a_ms {
            self.a_ms.note(v);
        }
        if let Some(v) = b_ms {
            self.b_ms.note(v);
        }
        if let Some(v) = pose_age_ms {
            self.pose_age_ms.note(v);
        }
    }

    #[inline]
    pub(super) fn merge(&mut self, d: &Self) {
        self.seen += d.seen;
        self.projected += d.projected;
        self.tracker_invalid += d.tracker_invalid;
        self.refused_stale += d.refused_stale;
        self.refused_lead += d.refused_lead;
        self.no_pose += d.no_pose;
        self.a_ms.merge(&d.a_ms);
        self.b_ms.merge(&d.b_ms);
        self.pose_age_ms.merge(&d.pose_age_ms);
    }

    pub(super) fn out(&self, t: i64) -> GazeBinOut {
        GazeBinOut {
            t,
            seen: self.seen,
            projected: self.projected,
            tracker_invalid: self.tracker_invalid,
            refused_stale: self.refused_stale,
            refused_lead: self.refused_lead,
            no_pose: self.no_pose,
            a_ms_mean: self.a_ms.mean(),
            a_ms_max: self.a_ms.max_ms,
            b_ms_mean: self.b_ms.mean(),
            b_ms_max: self.b_ms.max_ms,
            pose_age_ms_mean: self.pose_age_ms.mean(),
            pose_age_ms_max: self.pose_age_ms.max_ms,
        }
    }
}

/// A probe batch older than this (seconds) no longer drives the live `A`: six missed batches at default cadence, and a stale offset would mislabel a clock step as latency.
pub const LIVE_PROBE_MAX_AGE_S: f64 = 30.0;

/// One frame's host-side latency, ms: total and the four segments the loop lacks from `observe` (`processing_ms` arrives on the registration).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseSegments {
    pub total: f64,
    pub queue: f64,
    pub decode: f64,
    pub mailbox: f64,
    pub handoff: f64,
}

/// One surface's verdicts on the frames judged within one device second. `judged = accepted + rejected_no_pose + other refusals`; `accepted_tracked` and `accepted_forward_blur` are subsets of `accepted`. Superseded frames are not judged.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
pub struct SurfacePoseCounts {
    pub judged: u64,
    pub accepted: u64,
    pub accepted_tracked: u64,
    pub accepted_forward_blur: u64,
    pub rejected_no_pose: u64,
}

impl SurfacePoseCounts {
    fn merge(&mut self, d: &Self) {
        self.judged += d.judged;
        self.accepted += d.accepted;
        self.accepted_tracked += d.accepted_tracked;
        self.accepted_forward_blur += d.accepted_forward_blur;
        self.rejected_no_pose += d.rejected_no_pose;
    }
}

/// What the scene frames stamped within one device second did.
/// `frames = accepted + rejected_* + superseded`.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PoseBin {
    pub frames: u64,
    pub accepted: u64,
    /// Accepted frames that were bridged via 1-tag 3-DoF planar lock (subset of `accepted`).
    pub accepted_tracked: u64,
    /// Accepted frames that were fitted by forward blur (subset of `accepted`).
    pub accepted_forward_blur: u64,
    pub rejected_no_pose: u64,
    pub rejected_out_of_order: u64,
    pub rejected_high_residual: u64,
    pub rejected_underdetermined: u64,
    /// Drained behind a newer frame in the same wake: installed in the stage, verdict
    /// not counted. Evidence still holds its row.
    pub superseded: u64,
    /// Decoded frames skipped by the detection worker (`source_seq` gaps), attributed to the frame that revealed the gap.
    pub skipped: u64,
    pub residual_max: Option<f64>,
    pub residual_sum: f64,
    pub residual_n: u64,
    pub tags_min: Option<u32>,
    /// Detection cost, ms: the *detect* segment of [`Self::latency_ms`], named `processing_ms` as in the header chip and offline column.
    pub proc_ms_max: Option<f64>,
    pub proc_ms_sum: f64,
    pub proc_ms_n: u64,
    /// `A` for the pose path: capture to host arrival of the access unit's last packet, ms, via the newest probe batch; blank while none is fresh ([`LIVE_PROBE_MAX_AGE_S`]).
    pub a_ms: LatencyAcc,
    /// Host-side total: last packet off the socket to the live flow receiving the registration; the five segments summed.
    pub latency_ms: LatencyAcc,
    pub queue_ms: LatencyAcc,
    pub decode_ms: LatencyAcc,
    pub mailbox_ms: LatencyAcc,
    pub handoff_ms: LatencyAcc,
    /// Each surface's verdict on the judged frame, by `SceneRegistration::surface`. A fixed array keeps the bin `Copy` and the frame path allocation-free.
    pub surfaces: [SurfacePoseCounts; MAX_SURFACES],
    /// Surface count as the frames in this bin showed it (every drained frame sets it). Never above [`MAX_SURFACES`].
    pub n_surfaces: u8,
}

impl PoseBin {
    /// A frame of `n` registrations (one per surface) landed in this bin.
    pub(super) fn cover_surfaces(&mut self, n: usize) {
        let n = u8::try_from(n.min(MAX_SURFACES)).unwrap_or(u8::MAX);
        self.n_surfaces = self.n_surfaces.max(n);
    }

    /// Surface `idx`'s own verdict on the judged frame. An index past
    /// [`MAX_SURFACES`] is ignored: the live task is not a panic catch site.
    pub(super) fn surface_outcome(&mut self, idx: usize, u: &PoseUpdate, tracked: bool, forward_blurred: bool) {
        let Some(c) = self.surfaces.get_mut(idx) else { return };
        c.judged += 1;
        match u {
            PoseUpdate::Accepted => {
                c.accepted += 1;
                if tracked {
                    c.accepted_tracked += 1;
                } else if forward_blurred {
                    c.accepted_forward_blur += 1;
                }
            }
            PoseUpdate::NoPose => c.rejected_no_pose += 1,
            _ => {}
        }
        self.cover_surfaces(idx + 1);
    }

    /// Every drained frame, judged or not; `n_surfaces` is its registration count.
    pub(super) fn observe(&mut self, v: &SceneRegistration, n_surfaces: usize) {
        self.frames += 1;
        self.cover_surfaces(n_surfaces);
        if let Some(r) = v.reprojection_error_px {
            self.residual_max = Some(self.residual_max.map_or(r, |m| m.max(r)));
            self.residual_sum += r;
            self.residual_n += 1;
        }
        let tags = u32::try_from(v.detected_tags.len()).unwrap_or(u32::MAX);
        self.tags_min = Some(self.tags_min.map_or(tags, |m| m.min(tags)));
        if let Some(ms) = v.processing_duration_ms {
            self.proc_ms_max = Some(self.proc_ms_max.map_or(ms, |m| m.max(ms)));
            self.proc_ms_sum += ms;
            self.proc_ms_n += 1;
        }
    }

    /// A second surface's residual on a frame already observed: the frame is counted once, every surface's residual is.
    pub(super) fn note_residual(&mut self, r: Option<f64>) {
        if let Some(r) = r {
            self.residual_max = Some(self.residual_max.map_or(r, |m| m.max(r)));
            self.residual_sum += r;
            self.residual_n += 1;
        }
    }

    /// One frame's latency decomposition. `a_ms` is `None` while no probe batch is
    /// fresh; the rest are `None` together for a frame with no timing chain.
    #[inline]
    pub(super) fn note_latency(&mut self, a_ms: Option<f64>, timing: Option<PoseSegments>) {
        if let Some(v) = a_ms {
            self.a_ms.note(v);
        }
        if let Some(t) = timing {
            self.latency_ms.note(t.total);
            self.queue_ms.note(t.queue);
            self.decode_ms.note(t.decode);
            self.mailbox_ms.note(t.mailbox);
            self.handoff_ms.note(t.handoff);
        }
    }

    /// The projection stage's verdict on the one frame per wake it judges.
    pub(super) fn outcome(&mut self, u: &PoseUpdate, tracked: bool, forward_blurred: bool) {
        match u {
            PoseUpdate::Accepted => {
                self.accepted += 1;
                if tracked {
                    self.accepted_tracked += 1;
                } else if forward_blurred {
                    self.accepted_forward_blur += 1;
                }
            }
            PoseUpdate::NoPose => self.rejected_no_pose += 1,
            PoseUpdate::OutOfOrder => self.rejected_out_of_order += 1,
            PoseUpdate::HighResidual { .. } => self.rejected_high_residual += 1,
            PoseUpdate::UnderdeterminedFit { .. } => self.rejected_underdetermined += 1,
        }
    }

    pub(super) fn merge(&mut self, d: &Self) {
        self.frames += d.frames;
        self.accepted += d.accepted;
        self.accepted_tracked += d.accepted_tracked;
        self.accepted_forward_blur += d.accepted_forward_blur;
        self.rejected_no_pose += d.rejected_no_pose;
        self.rejected_out_of_order += d.rejected_out_of_order;
        self.rejected_high_residual += d.rejected_high_residual;
        self.rejected_underdetermined += d.rejected_underdetermined;
        self.superseded += d.superseded;
        self.skipped += d.skipped;
        self.residual_max = max_opt(self.residual_max, d.residual_max);
        self.residual_sum += d.residual_sum;
        self.residual_n += d.residual_n;
        self.tags_min = match (self.tags_min, d.tags_min) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.proc_ms_max = max_opt(self.proc_ms_max, d.proc_ms_max);
        self.proc_ms_sum += d.proc_ms_sum;
        self.proc_ms_n += d.proc_ms_n;
        self.a_ms.merge(&d.a_ms);
        self.latency_ms.merge(&d.latency_ms);
        self.queue_ms.merge(&d.queue_ms);
        self.decode_ms.merge(&d.decode_ms);
        self.mailbox_ms.merge(&d.mailbox_ms);
        self.handoff_ms.merge(&d.handoff_ms);
        for (c, dc) in self.surfaces.iter_mut().zip(&d.surfaces) {
            c.merge(dc);
        }
        self.n_surfaces = self.n_surfaces.max(d.n_surfaces);
    }

    pub(super) fn out(&self, t: i64) -> PoseBinOut {
        #[allow(clippy::cast_precision_loss)]
        let mean = |sum: f64, n: u64| (n > 0).then(|| sum / n as f64);
        PoseBinOut {
            t,
            frames: self.frames,
            accepted: self.accepted,
            accepted_tracked: self.accepted_tracked,
            accepted_forward_blur: self.accepted_forward_blur,
            rejected_no_pose: self.rejected_no_pose,
            rejected_out_of_order: self.rejected_out_of_order,
            rejected_high_residual: self.rejected_high_residual,
            rejected_underdetermined: self.rejected_underdetermined,
            superseded: self.superseded,
            skipped: self.skipped,
            residual_max: self.residual_max,
            residual_mean: mean(self.residual_sum, self.residual_n),
            tags_min: self.tags_min,
            proc_ms_max: self.proc_ms_max,
            proc_ms_mean: mean(self.proc_ms_sum, self.proc_ms_n),
            a_ms_mean: self.a_ms.mean(),
            a_ms_max: self.a_ms.max_ms,
            latency_ms_mean: self.latency_ms.mean(),
            latency_ms_max: self.latency_ms.max_ms,
            queue_ms_mean: self.queue_ms.mean(),
            queue_ms_max: self.queue_ms.max_ms,
            decode_ms_mean: self.decode_ms.mean(),
            decode_ms_max: self.decode_ms.max_ms,
            mailbox_ms_mean: self.mailbox_ms.mean(),
            mailbox_ms_max: self.mailbox_ms.max_ms,
            handoff_ms_mean: self.handoff_ms.mean(),
            handoff_ms_max: self.handoff_ms.max_ms,
            surfaces: self.surfaces[..usize::from(self.n_surfaces).min(MAX_SURFACES)].to_vec(),
        }
    }
}

pub(super) fn max_opt(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}

/// Wire form of one gaze bin (`device:window`). `t` is the bin's device second.
/// Latency means and maxima are `None` when the bin holds no such measurement
/// (`a_ms_*` while no probe batch is fresh, `pose_age_ms_*` when nothing projected).
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct GazeBinOut {
    pub t: i64,
    pub seen: u64,
    pub projected: u64,
    pub tracker_invalid: u64,
    pub refused_stale: u64,
    pub refused_lead: u64,
    pub no_pose: u64,
    pub a_ms_mean: Option<f64>,
    pub a_ms_max: Option<f64>,
    pub b_ms_mean: Option<f64>,
    pub b_ms_max: Option<f64>,
    pub pose_age_ms_mean: Option<f64>,
    pub pose_age_ms_max: Option<f64>,
}

/// Wire form of the newest two-way probe batch (`device:window`): what the live `A` rests on, and its age.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct ProbeStatusOut {
    /// Device − host, ms.
    pub offset_ms: f64,
    /// The batch's smallest round trip, ms; half bounds the offset's error.
    pub rtt_ms: f64,
    /// Seconds since the batch completed, host clock.
    pub age_s: f64,
    /// `age_s <= LIVE_PROBE_MAX_AGE_S`: the live `A` rests on this batch; false = `A` blank.
    pub fresh: bool,
}

impl ProbeStatusOut {
    /// `age_s` clamped at 0 (host clock step back); freshness uses the live pipeline's own inclusive cutoff.
    pub fn from_batch(offset_s: f64, rtt_ms: f64, age_s: f64) -> Self {
        let age_s = age_s.max(0.0);
        Self { offset_ms: offset_s * 1000.0, rtt_ms, age_s, fresh: age_s <= LIVE_PROBE_MAX_AGE_S }
    }
}

#[cfg(test)]
mod probe_status_tests {
    use super::*;

    #[test]
    fn probe_status_fresh_matches_live_cutoff() {
        for (age_s, fresh) in [(29.9, true), (30.0, true), (30.1, false)] {
            assert_eq!(ProbeStatusOut::from_batch(0.0, 1.0, age_s).fresh, fresh, "age {age_s} s");
        }
    }
}

/// Wire form of one pose bin (`device:window`). Means are `None` when the
/// bin holds no measurement of that kind.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct PoseBinOut {
    pub t: i64,
    pub frames: u64,
    pub accepted: u64,
    pub accepted_tracked: u64,
    pub accepted_forward_blur: u64,
    pub rejected_no_pose: u64,
    pub rejected_out_of_order: u64,
    pub rejected_high_residual: u64,
    pub rejected_underdetermined: u64,
    pub superseded: u64,
    pub skipped: u64,
    pub residual_max: Option<f64>,
    pub residual_mean: Option<f64>,
    pub tags_min: Option<u32>,
    pub proc_ms_max: Option<f64>,
    pub proc_ms_mean: Option<f64>,
    /// The pose path's latency decomposition, ms. The means are additive (`queue + decode + mailbox + proc + handoff = latency`) and stack; the maxima peak in different segments, so draw them as lines.
    pub a_ms_mean: Option<f64>,
    pub a_ms_max: Option<f64>,
    pub latency_ms_mean: Option<f64>,
    pub latency_ms_max: Option<f64>,
    pub queue_ms_mean: Option<f64>,
    pub queue_ms_max: Option<f64>,
    pub decode_ms_mean: Option<f64>,
    pub decode_ms_max: Option<f64>,
    pub mailbox_ms_mean: Option<f64>,
    pub mailbox_ms_max: Option<f64>,
    pub handoff_ms_mean: Option<f64>,
    pub handoff_ms_max: Option<f64>,
    /// One entry per study surface, in profile order: that surface's own verdicts.
    /// The frame-level counts above say "accepted when any surface was".
    pub surfaces: Vec<SurfacePoseCounts>,
}

impl SecondBins {
    pub fn merge_gaze(&mut self, key: i64, delta: &GazeBin) {
        Self::merge_into(&mut self.gaze, key, delta, GazeBin::merge);
    }

    pub fn merge_pose(&mut self, key: i64, delta: &PoseBin) {
        Self::merge_into(&mut self.pose, key, delta, PoseBin::merge);
    }

    pub(super) fn merge_into<B: Default>(
        ring: &mut BTreeMap<i64, B>,
        key: i64,
        delta: &B,
        merge: fn(&mut B, &B),
    ) {
        #[allow(clippy::cast_possible_wrap)]
        const SPAN: i64 = BIN_RING_LEN as i64 - 1;
        if let Some((&newest, _)) = ring.iter().next_back() {
            if key < newest - SPAN {
                // A straggler older than the ring: too late to display.
                return;
            }
        }
        merge(ring.entry(key).or_default(), delta);
        let newest = *ring.keys().next_back().expect("non-empty after insert");
        ring.retain(|k, _| *k >= newest - SPAN);
    }

    /// The newest `n` bins of each ring, ascending by `t`.
    #[must_use]
    pub fn recent(&self, n: usize) -> (Vec<GazeBinOut>, Vec<PoseBinOut>) {
        let mut g: Vec<_> = self.gaze.iter().rev().take(n).map(|(&t, b)| b.out(t)).collect();
        let mut p: Vec<_> = self.pose.iter().rev().take(n).map(|(&t, b)| b.out(t)).collect();
        g.reverse();
        p.reverse();
        (g, p)
    }
}

#[must_use]
pub fn telemetry_bins() -> Arc<Mutex<SecondBins>> {
    Arc::new(Mutex::new(SecondBins::default()))
}

/// Per-batch accumulator: the bins one arrival batch touches, merged into [`SecondBins`] under one lock. Stamps are near-monotone, so a reverse linear scan beats hashing. Reuses its allocation.
pub(super) struct BinScratch<B> {
    pub(super) bins: Vec<(i64, B)>,
}

impl<B: Default> BinScratch<B> {
    pub(super) fn new() -> Self {
        Self { bins: Vec::with_capacity(4) }
    }

    #[inline]
    pub(super) fn bin(&mut self, key: i64) -> &mut B {
        if let Some(i) = self.bins.iter().rposition(|(k, _)| *k == key) {
            return &mut self.bins[i].1;
        }
        self.bins.push((key, B::default()));
        &mut self.bins.last_mut().expect("just pushed").1
    }

    pub(super) fn clear(&mut self) {
        self.bins.clear();
    }
}
