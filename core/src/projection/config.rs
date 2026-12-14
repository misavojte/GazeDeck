//! The projection gates as constants, with the derivation behind each. `ProjectionConfig` gathers them.

use crate::clock::DeviceTime;

/// Accepted poses kept per surface. Anchor is picked by device time, so the ring must
/// reach the pose before `ts + lag`, which sits `−lag + X + one frame` behind the newest
/// pose (`X`: newest pose's stamp minus the projected gaze sample's; Neon p50 +30 / p95
/// +52 ms; G3 lag −20 to −110 ms adds directly).
///
/// Eight poses span 233 ms at 30 Hz, 280 ms at 25 Hz: lag down to about −148 / −188 ms.
/// Measured on three replayed Neon sessions at −70 ms lag: four poses refused 36–42 % as
/// Lead (36–47 % re-detected), eight 0.00 % (0.04–0.13 %), bracketed 96–99 %. The lag grid
/// stops at ±150 ms and a lag within two steps of the edge is never applied, so every
/// live lag lies inside the reach at 30 Hz.
pub(super) const POSE_RING_LEN: usize = 8;

/// Maximum age of the held pose at which `project_gaze` still projects; older is refused
/// (`used_pose_device_ts: null`). At 30 Hz, 50 ms leaves ~17 ms jitter margin and rejects
/// any missed frame. Stale side only; lead is [`MAX_POSE_LEAD_SECONDS`].
pub const MAX_POSE_AGE_SECONDS: f64 = 0.050;

/// Widest pose bracket interpolated whatever the sample's place in it. Up to 400 ms the
/// interpolated anchor measured 1.6-2.0 deg off,
/// under the hold error the 50 ms age gate accepts (p90 5.8 deg above 60 deg/s). Wider is unmeasured: tags gone for seconds usually mean the head turned
/// away, and the chord between the two poses puts that gaze on the surface
/// (spans to 3998.7 ms measured). See [`bracket_admitted`].
pub const MAX_BRACKET_SPAN_SECONDS: f64 = 0.400;

/// Whether `ts` may be interpolated between poses at `before` and `after`: span within
/// [`MAX_BRACKET_SPAN_SECONDS`], or `ts` within `max_pose_age_s` of either endpoint (the
/// sample rests on a measured pose). Inside a bracket only: a hold on a later pose stays
/// under [`MAX_POSE_LEAD_SECONDS`]. Not admitted: the sample is treated as having no later
/// pose. One rule, live and offline. Lag estimators use the stricter [`poses_gap_free`].
#[inline]
#[must_use]
pub fn bracket_admitted(before: DeviceTime, after: DeviceTime, ts: DeviceTime, max_pose_age_s: f64) -> bool {
    after - before <= MAX_BRACKET_SPAN_SECONDS || (ts - before).min(after - ts) <= max_pose_age_s
}

/// Lag estimators' bracket rule over stamps `ts` (sorted): a pose at or before `from`, a pose at or after `to` (both ends inclusive), no consecutive gap over `max_gap_s` between them; false on from > to or NaN. Not [`bracket_admitted`]: the lag fit resolves ~1 ms and shifts stamps over a range, so a 400 ms chord or a near-endpoint reach would land shifted stamps on a chord across a long gap and bias the curve toward lags nearest a pose.
#[inline]
#[must_use]
pub(super) fn poses_gap_free(ts: &[f64], from: f64, to: f64, max_gap_s: f64) -> bool {
    let a = ts.partition_point(|&p| p <= from);
    let b = ts.partition_point(|&p| p < to);
    // `b.max(a - 1)`: duplicate stamps at from == to put a - 1 past b. `a > 0` before `a - 1`: usize underflow.
    from <= to && a > 0 && b < ts.len() && ts[a - 1..=b.max(a - 1)].windows(2).all(|w| w[1] - w[0] <= max_gap_s)
}

/// Maximum lead of a held pose over a gaze sample before `project_gaze` refuses and counts
/// it ([`ProjectionStage::refused_lead_count`](crate::projection::ProjectionStage::refused_lead_count)).
/// Deliberately **not symmetric** with [`MAX_POSE_AGE_SECONDS`]: that is a sampling budget
/// (a dropped frame); nothing generates a pose from the future. A held future pose costs
/// `|ω|·|Δt|` and marks nothing; the remedy is to bracket the sample, not widen this.
///
/// 5 ms = one tick of the Neon gaze RTP clock (`com.pupillabs.gaze1/200`), the only
/// unavoidable timestamp quantum (video 90 kHz: 0.011 ms). Causally, a pose needs
/// decode + `AprilTag` + `PnP` (4.5 ms Apple Silicon, ~37 ms weak Windows) while gaze
/// arrives within ~1 ms, so steady-state lead is negative.
///
/// Neon gaze delivery is bursty (one session, 43 566 samples: 85.9 % arrive within
/// 0.5 ms of the previous, mean burst 8.1 samples, period p50 52.1 ms, stamps keep
/// 200 Hz spacing); that gave 13.1 % lead refusals with one anchor, max 66 ms ≈ one
/// burst span. Not a clock fault (SR mappings healthy; gaze leads video 28.5 ms at the
/// delay floor). The lead histogram decays monotonically from the first bin (5 ms:1366
/// ... 60:4): no exposure-epoch mode, so the bound stays the quantum. Re-run on a device
/// with non-bursty gaze before concluding anything about the exposure epoch.
///
/// Guards a signed disagreement between the separately fitted gaze and video RTP
/// mappings (Neon: separate RTSP sessions; Tobii: one session, still one `RtpClock` per
/// media). One video frame mapped seconds ahead froze the anchor and made every later
/// age negative, silently.
///
/// Per device: derive from the gaze RTP **clock** rate (G3 90 000 Hz; Companion phone
/// dropping to ~120 Hz keeps a 200 Hz clock), via
/// [`ProjectionStage::with_max_pose_lead_seconds`](crate::projection::ProjectionStage::with_max_pose_lead_seconds).
/// Bounds a hold only; a bracket's own bound is [`MAX_BRACKET_SPAN_SECONDS`]
/// ([`bracket_admitted`]), which never holds a later pose.
/// [`ProjectionStage::worst_refused_pose_lead_seconds`](crate::projection::ProjectionStage::worst_refused_pose_lead_seconds)
/// exists to reveal a stable lead mode.
pub const MAX_POSE_LEAD_SECONDS: f64 = 0.005;

/// Mean per-corner reprojection residual (px) above which a pose is refused as anchor:
/// `PnP` returning a pose is no evidence it is right (weakly constrained homography).
///
/// Calibrated on the degeneracy tier (`tests/surface_truth/tiers/`): 50 400 rendered
/// samples, two cameras, 1–8 markers incl. collinear, 400–1600 mm, noise σ 1–20; "bad" =
/// gaze error > 0.5°. With refined `pnp`, >= 4 tags give no pose worse than 0.055°
/// (10 154 samples); >= 2 tags 0.13 % bad (43 of 33 218).
///
/// | threshold | false rejects (>=4 tags) | false rejects (>=2) | caught (>=2) |
/// |-----------|--------------------------|---------------------|--------------|
/// | 0.75 px   | 1.20%                    | 0.96%               | 51.2%        |
/// | 1.00 px   | 0.64%                    | 0.75%               | 51.2%        |
/// | 2.00 px   | 0.06%                    | 0.23%               | 51.2%        |
/// | 2.50 px   | 0.00%                    | 0.20%               | 18.6%        |
///
/// Loosest threshold with maximum catch: 2.0 px. Insurance only (the estimator is the
/// main defence); stays for failures the grid cannot render (mis-decoded IDs, stale
/// surface definition). Rejection falls back to the previous pose, then a gap:
/// `poses.jsonl.gz` keeps `rvec`, `tvec` and residual for offline re-projection.
///
/// Plain threshold, not χ²: `AprilTag` corner error σ ≈ 0.25–0.31 px with excess
/// kurtosis ≈ +167, so a Gaussian null is false exactly in the deciding tail.
///
/// Conditional on the estimator: re-run the degeneracy tier after any change to the
/// solver, detector or `DetectionConfig` defaults. Unit is scene-camera pixels (did not
/// scale by the 892/800 focal ratio; the floor is corner localisation).
pub const MAX_REPROJ_ERROR_PX: f64 = 2.0;

/// Tags at which [`MAX_REPROJ_ERROR_PX_OVERDETERMINED`] replaces [`MAX_REPROJ_ERROR_PX`].
/// Degeneracy tier break: 1 tag 12.7 % bad, 2 tags 0.3 %, >= 4 tags 0.0 % (0.06° worst).
/// Not a config field: a second knob on one rule invites drift.
pub const OVERDETERMINED_POSE_TAGS: usize = 4;

/// Residual ceiling once the fit is over-determined: a gross-failure guard, not a quality
/// gate.
///
/// Why not 2.0 px: on real hardware the residual is a head-speed meter. Neon,
/// one participant rotating the head, 559 registrations: 20.9 % refused, 99.1 % of them
/// with all six tags in the solve, held pose error ramped 7 → 75 mm with anchor age.
///
/// | head speed | frames | residual p50 | p90  | refused at 2.0 px |
/// |------------|--------|--------------|------|-------------------|
/// | 0–10 °/s   |    183 | 0.55 px      | 0.76 |   0.0%            |
/// | 10–25 °/s  |     88 | 0.75 px      | 1.11 |   0.0%            |
/// | 25–50 °/s  |     89 | 1.34 px      | 2.38 |  21.3%            |
/// | 50–100 °/s |    153 | 1.96 px      | 3.90 |  48.4%            |
/// | 100–200 °/s|     34 | 2.49 px      | 4.87 |  58.8%            |
///
/// Tightest ceiling with full benefit, end to end against a fixated target:
///
/// | ceiling | projected | err p99 | err > 40 mm | wait p95 |
/// |---------|-----------|---------|-------------|----------|
/// | 2.0 px  | 85.7%     | 45.9 mm | 1.50%       | 100 ms   |
/// | 4.0 px  | 96.6%     | 33.9 mm | 0.59%       | 100 ms   |
/// | 5.0 px  | 97.9%     | 27.3 mm | 0.29%       |  36 ms   |
/// | 6.0 px  | 98.3%     | 27.1 mm | 0.20%       |  29 ms   |
/// | 8.0 px  | 98.3%     | 27.1 mm | 0.20%       |  29 ms   |
///
/// Saturates at 6.0. Risk side: a layout-mismatch session (551 frames, residual p50
/// 13.8 px): 4.0 px admits 0.0 %, 6.0 px 3.8 %, 8.0 px 13.6 %; the blur population maxes
/// at 5.71 px.
///
/// The cause is the **rolling shutter** (25 ms readout of a 33.3 ms frame), not blur
/// variance (`vision::RollingShutter`): correcting it takes mean residual 1.392 → 0.706 px.
/// With it modelled (readout 0.025 s, replayed sessions) this constant is a no-op
/// (2 poses of 550; 6 of 2125 elsewhere). It stays for cameras whose readout is not
/// modelled (`rolling_shutter_readout_s = 0.0`, the G3): there it is worth +112 poses of
/// 550 (411 → 523). Retire it by measuring a camera's readout, not by lowering it.
///
/// Conditional on estimator, detector and `quad_decimate`: re-measure on a recorded
/// session with head motion after changes (the degeneracy tier has no motion blur).
pub const MAX_REPROJ_ERROR_PX_OVERDETERMINED: f64 = 6.0;

/// The residual ceiling in force for a fit of `pose_tag_count` tags.
///
/// The one place the two-level rule is written. Live
/// (`ProjectionStage::update_spatial_truth`) and offline
/// (`analysis::reproject::pose_accepted`) both call it: a recording re-anchored
/// under a different rule is not a re-analysis.
#[must_use]
#[inline]
/// Residual ceiling for a fit of `pose_tag_count` tags. The one place the two-level rule is
/// written: live and `analysis::reproject::pose_accepted` both call it.
pub fn reproj_ceiling_px(cfg: &ProjectionConfig, pose_tag_count: usize) -> f64 {
    match cfg.max_reproj_error_px_overdetermined {
        // `None`: one ceiling at every tag count.
        Some(px) if pose_tag_count >= OVERDETERMINED_POSE_TAGS => px,
        _ => cfg.max_reproj_error_px,
    }
}

/// Minimum tags in the `PnP` solve for a usable anchor. Refused on count, not residual:
/// four coplanar points are exactly determined, and wrong single-tag poses fit perfectly
/// (bad-pose residual p5 0.045 px).
///
/// | tags | poses  | worse than 0.5° | p99 error | max   |
/// |------|--------|-----------------|-----------|-------|
/// | 1    | 11 049 | 12.7%           | 1.82°     | 4.00° |
/// | 2    | 12 605 |  0.3%           | 0.26°     | 1.29° |
/// | >=4  | 10 154 |  0.0%           | 0.03°     | 0.06° |
///
/// Cost: discards 9650 good poses to remove 1399 undetectable bad ones; a gap is honest.
/// `poses.jsonl.gz` still records the refused pose; `with_min_pose_tags(1)` accepts them
/// live.
pub const MIN_POSE_TAGS: usize = 2;

pub use crate::recording_format::ProjectionConfig;

/// The shipping gates as one struct: what a fresh `ProjectionStage` runs on; a profile's
/// gates come from [`ProjectionConfig::for_live`].
impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            max_pose_age_s: MAX_POSE_AGE_SECONDS,
            max_pose_lead_s: MAX_POSE_LEAD_SECONDS,
            max_reproj_error_px: MAX_REPROJ_ERROR_PX,
            max_reproj_error_px_overdetermined: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED),
            min_pose_tags: MIN_POSE_TAGS,
        }
    }
}

impl ProjectionConfig {
    /// The gates the live stage runs and the manifest records: the one place a profile sets a
    /// gate, so offline re-projection runs what the session ran.
    #[must_use]
    pub fn for_live(detection: &crate::vision::DetectionConfig) -> Self {
        Self { max_pose_age_s: f64::from(detection.max_pose_age_ms) / 1000.0, ..Self::default() }
    }
}
