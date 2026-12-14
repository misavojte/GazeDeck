//! Offline re-projection: recover the anchor a sample should have had.
//!
//! Live, the anchor comes from an eight-deep ring of poses computed by the time the sample arrived (a host constraint). Offline the whole pose stream is on disk, so every sample's temporal neighbours are available:
//!
//! * Samples the live path refused come back: a burst-delivered sample whose only in-ring pose sat in its future was refused for lead; offline the pose before it is there. Measured: 13.1% of all samples.
//! * Samples the live path held become interpolated: live only 16.6% had a pose on both sides in the ring; offline every interior sample does.
//!
//! Unchanged on purpose:
//!
//! The gates. `max_pose_age` on a backward hold and `max_pose_lead` on a future-pose hold are physics (`|w|*|dt|`, the head rotation a zero-order-hold anchor cannot see; `projection::ProjectionStage`), not availability: a sample outside the budget stays lost. Neither gate shrinks a bracket; a bracket has its own bound (`projection::bracket_admitted`: span or near endpoint), here and live. Mid-gap of a long bracket is lost offline where live may have carried it by image motion: no carry here.
//!
//! The acceptance policy is the live one (`ProjectionStage::update_spatial_truth`) under the gates the manifest recorded ([`ReprojectGates::from_manifest`]): a solve, at least `min_pose_tags` tags or one tag the 1-tag planar lock answered (`poses.tracked`), and a residual within the ceiling for its tag count. The count is `poses.pose_tag_count`, the one the live gate judged ([`pose_tag_count`]). A pose fitted by `vision::forward_blur` has no residual and faces the count gate alone ([`ReprojectGates::accept_forward_blur`]).
//!
//! The arithmetic is `projection::SurfacePose`'s, not a copy: a drifted offline interpolator would answer differently from the same recording.

use nalgebra::{Matrix3, Vector3};
use gazedeck_core::clock::DeviceTime;

use gazedeck_core::recording_format::{GazeRefusalReason, GazeRow, PoseRow};
use gazedeck_core::surface::{SurfaceMm, SurfaceSize};
use gazedeck_core::projection::{
    bracket_admitted, reproj_ceiling_px, ProjectionConfig, SurfacePose, SurfaceRank, MAX_POSE_AGE_SECONDS, MAX_POSE_LEAD_SECONDS,
    MAX_REPROJ_ERROR_PX, MAX_REPROJ_ERROR_PX_OVERDETERMINED, MIN_POSE_TAGS,
};
use gazedeck_core::validation::GazeSampleMm;

/// The gates re-projection applies: the session's own ([`Self::from_manifest`]), else the live constants. Not classifier taste: widening them would stop reproducing the session's policy. A struct so a test can vary them.
#[derive(Clone, Debug)]
pub struct ReprojectGates {
    pub max_pose_age_seconds: f64,
    pub max_pose_lead_seconds: f64,
    pub max_reproj_error_px: f64,
    pub max_reproj_error_px_overdetermined: Option<f64>,
    pub min_pose_tags: usize,
    /// Whether a pose fitted by `vision::forward_blur` (`poses.forward_blur`) may anchor a sample. A switch, not a threshold: that pose has no detected corners (`detected_tag_ids` short or empty, `reproj_err_px` absent) and passed a photometric gate live against pixels this layer lacks.
    ///
    /// `true` by default: live anchored on these poses, and dropping them would re-project a session that did not happen. `false` asks what the detector alone was worth and keeps an accuracy statistic from mixing a sub-millimetre population with an ~8 mm one.
    pub accept_forward_blur: bool,
    /// Gaze-to-scene lag added to every gaze stamp before its anchor is chosen, and its source: the value a validation episode measured and live applied (`JournalEvent::SceneLagApplied`, [`scene_lag_for`]), copied into [`ReprojectStats`]. Zero (source `none`) reproduces a session recorded without one.
    pub scene_lag: SceneLagEstimate,
    pub source: GateSource,
}

impl Default for ReprojectGates {
    fn default() -> Self {
        Self {
            max_pose_age_seconds: MAX_POSE_AGE_SECONDS,
            max_pose_lead_seconds: MAX_POSE_LEAD_SECONDS,
            max_reproj_error_px: MAX_REPROJ_ERROR_PX,
            max_reproj_error_px_overdetermined: Some(MAX_REPROJ_ERROR_PX_OVERDETERMINED),
            min_pose_tags: MIN_POSE_TAGS,
            accept_forward_blur: true,
            scene_lag: SceneLagEstimate::NONE,
            source: GateSource::Defaults,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateSource {
    ManifestLive,
    #[default]
    Defaults,
}

impl ReprojectGates {
    /// The gates the session ran under (manifest `pipeline.live.projection`), else [`Self::default`].
    #[must_use]
    pub fn from_manifest(pipeline: Option<&gazedeck_core::recording_format::ManifestPipeline>) -> Self {
        let Some(pr) = pipeline.and_then(|p| p.live.as_ref()).map(|l| &l.projection) else { return Self::default() };
        Self {
            max_pose_age_seconds: pr.max_pose_age_s,
            max_pose_lead_seconds: pr.max_pose_lead_s,
            max_reproj_error_px: pr.max_reproj_error_px,
            max_reproj_error_px_overdetermined: pr.max_reproj_error_px_overdetermined,
            min_pose_tags: pr.min_pose_tags,
            source: GateSource::ManifestLive,
            ..Self::default()
        }
    }

    fn projection_config(&self) -> ProjectionConfig {
        ProjectionConfig {
            max_pose_age_s: self.max_pose_age_seconds,
            max_pose_lead_s: self.max_pose_lead_seconds,
            max_reproj_error_px: self.max_reproj_error_px,
            max_reproj_error_px_overdetermined: self.max_reproj_error_px_overdetermined,
            min_pose_tags: self.min_pose_tags,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneLagSource {
    /// The latest value measured in this recording at or before the stimulus start (`SceneLagApplied`).
    MeasuredBefore,
    /// Nothing measured before the stimulus start: the first value measured after it, applied backwards (the lag belongs to the session).
    FirstMeasuredLater,
    /// Measured in an earlier recording on the same activation (`SceneLagInForce` naming its episode), used only when this recording measured none: that episode is not in this recording, and the headset may have been refitted.
    Carried,
    None,
    /// Set by the caller (a bench override); the fixation path never writes it.
    Given,
}

/// A scene lag, where it came from, and what it left out ([`scene_lag_for`]), copied by [`reproject`] into [`ReprojectStats`].
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLagEstimate {
    /// Added to every gaze device time before its anchor is chosen, ms, as journalled.
    pub lag_ms: f64,
    pub source: SceneLagSource,
    pub episode_id: Option<String>,
    /// Measured rows of this device in the window with a value other than `lag_ms`: newer measurements one lag per stimulus did not use.
    pub unused_rows: usize,
}

impl SceneLagEstimate {
    pub const NONE: Self = Self { lag_ms: 0.0, source: SceneLagSource::None, episode_id: None, unused_rows: 0 };

    #[must_use]
    pub fn given(lag_ms: f64) -> Self {
        Self { lag_ms, source: SceneLagSource::Given, episode_id: None, unused_rows: 0 }
    }

    #[must_use]
    pub fn lag_s(&self) -> f64 {
        self.lag_ms / 1000.0
    }
}

/// The best estimate of `device_id`'s scene lag at host time `wall_ts`, seconds ([`scene_lag_for`]'s value).
#[must_use]
pub fn scene_lag_at(journal: &[crate::recorded_session::JournalRow], device_id: u32, wall_ts: f64) -> f64 {
    scene_lag_for(journal, device_id, wall_ts, wall_ts).lag_s()
}

/// The best estimate of `device_id`'s scene lag for a window starting at host time `wall_start` (non-finite values skipped). Pool = this recording's `SceneLagApplied` rows, or, only when it has none, the `SceneLagInForce` rows naming an earlier episode (`Carried`). In the pool: the latest at or before `wall_start`, else the first after (retroactive), else zero; the source says which. Pool rows in `[wall_start, wall_end)` with another value count as unused. For fixations (every stimulus).
#[must_use]
pub fn scene_lag_for(
    journal: &[crate::recorded_session::JournalRow],
    device_id: u32,
    wall_start: f64,
    wall_end: f64,
) -> SceneLagEstimate {
    use gazedeck_core::recording_format::JournalEvent;
    let rows = |carried: bool| -> Vec<(f64, f64, &str)> {
        journal
            .iter()
            .filter_map(|row| match &row.row {
                JournalEvent::SceneLagApplied { device_id: d, lag_ms, episode_id, .. } if !carried && *d == device_id => {
                    Some((row.wall_ts, *lag_ms, episode_id.as_str()))
                }
                JournalEvent::SceneLagInForce { device_id: d, lag_ms, episode_id: Some(e) } if carried && *d == device_id => {
                    Some((row.wall_ts, *lag_ms, e.as_str()))
                }
                _ => None,
            })
            .filter(|m| m.1.is_finite())
            .collect()
    };
    // A carried lag is older than any measured here, and the headset may have been refitted since.
    let own = rows(false);
    let (pool, carried) = if own.is_empty() { (rows(true), true) } else { (own, false) };
    let before = pool.iter().rev().find(|m| m.0 <= wall_start);
    let (chosen, source_if_own) = match before {
        Some(m) => (Some(m), SceneLagSource::MeasuredBefore),
        None => (pool.first(), SceneLagSource::FirstMeasuredLater),
    };
    let Some(&(_, lag_ms, episode)) = chosen else { return SceneLagEstimate::NONE };
    let unused_rows =
        pool.iter().filter(|m| m.0 >= wall_start && m.0 < wall_end && m.1.to_bits() != lag_ms.to_bits()).count();
    SceneLagEstimate {
        lag_ms,
        source: if carried { SceneLagSource::Carried } else { source_if_own },
        episode_id: Some(episode.to_string()),
        unused_rows,
    }
}

/// The lag `device_id`'s live projection was adding at host time `wall_ts`, seconds: the latest `SceneLagInForce` or `SceneLagApplied` at or before it, else zero (what live ran at before any row). Reproduces the recorded rows' anchors, not the best estimate; for bench controls, the delivery report and exports.
#[must_use]
pub fn scene_lag_in_force_at(
    journal: &[crate::recorded_session::JournalRow],
    device_id: u32,
    wall_ts: f64,
) -> f64 {
    use gazedeck_core::recording_format::JournalEvent;
    let mut in_force = 0.0;
    for row in journal.iter().filter(|r| r.wall_ts <= wall_ts) {
        match &row.row {
            JournalEvent::SceneLagApplied { device_id: d, lag_ms, .. }
            | JournalEvent::SceneLagInForce { device_id: d, lag_ms, .. }
                if *d == device_id && lag_ms.is_finite() =>
            {
                in_force = *lag_ms;
            }
            _ => {}
        }
    }
    in_force / 1000.0
}

/// How a re-projected run differed from the recording it started from; written to `fixations.report.json`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReprojectStats {
    /// Gaze rows eligible for re-anchoring: each falls in exactly one outcome below, so `rows == interpolated + held + unanchored`. Tracker-invalid rows are excluded (`tracker_invalid`): they were never candidates, and counting them would inflate any interpolated-anchor ratio; `footer.json`'s `anchor.interpolated_rate` excludes them too.
    pub rows: usize,
    /// Tracker-invalid rows in the window (not-valid, or NaN raw gaze); `rows + tracker_invalid` is the total.
    pub tracker_invalid: usize,
    pub interpolated: usize,
    pub held: usize,
    /// Samples with no pose inside the gates: still lost, as live.
    pub unanchored: usize,
    /// Samples the live path did not project but this one did.
    pub recovered: usize,
    /// Samples the live path projected but this one refused. Offline sees a superset of poses, but has no motion carry: a sample live carried through a tag gap, more than `max_pose_age` from both ends of a bracket wider than `MAX_BRACKET_SPAN_SECONDS`, lands here (expected; offline carry is the remedy, not a wider span). Otherwise non-zero means the pose stream on disk disagrees with what the stage held.
    pub lost_vs_live: usize,
    /// Samples the live path put on one surface and re-analysis on another. Zero with one surface. Re-analysis has no motion carry, so non-zero at surface edges is expected; a large count means the anchor populations disagree. Recordings made before the true-angle rank (`FIXATIONS_REVISION` 22) also count rank-rule flips at oblique-surface edges (desk, table, floor beside a monitor).
    pub surface_changed_vs_live: usize,
    #[serde(default)]
    pub gate_source: GateSource,
    /// Pose rows, over the whole pose stream handed in, accepted only by the 1-tag planar lock (`poses.tracked`).
    #[serde(default)]
    pub poses_admitted_by_tracked: usize,
    #[serde(default)]
    pub scene_lag_ms: Option<f64>,
    #[serde(default)]
    pub scene_lag_source: Option<SceneLagSource>,
    /// The episode that measured it, `None` for source `none`; a `carried` episode is not in this recording.
    #[serde(default)]
    pub scene_lag_episode_id: Option<String>,
    /// Measured rows of this device inside the stimulus with another value than the one applied.
    #[serde(default)]
    pub scene_lag_unused_rows: Option<usize>,
}

pub struct Reprojected {
    /// The gaze rows with `x_mm`/`y_mm`, the two pose foreign keys and `dropped_by_freshness` rewritten (`refusal` cleared on a re-anchored row, set to the offline reason on an unanchored one); fed to `build_rows`.
    pub rows: Vec<GazeRow>,
    /// Classifier input carrying the interpolated pose geometry, so angular conversion and coordinate describe the same plane.
    pub samples: Vec<GazeSampleMm>,
    pub stats: ReprojectStats,
    /// Every surface's anchors, for placing a sample on a surface the rank did not pick.
    pub planes: SurfacePlanes,
}

/// Re-anchor `gazes` against `poses`, both sorted by `device_ts`.
///
/// `k_inv` is the recorded inverse camera matrix (gaze pixels are `GazeRow.x_px`/`y_px`, already undistorted: [`ManifestCalibration`](super::recorded_session::ManifestCalibration)). `sizes` is each surface's extent in manifest order; every surface is anchored on its own poses and the sample goes to the one [`SurfaceRank`] picks (the live rule). Empty when the manifest names no surface: one surface, index 0.
#[must_use]
pub fn reproject(
    gazes: &[GazeRow],
    poses: &[PoseRow],
    k_inv: &Matrix3<f64>,
    sizes: &[SurfaceSize],
    gates: &ReprojectGates,
) -> Reprojected {
    // Accepted poses only, per surface, in timestamp order: the population each live ring would have held, minus the depth limit.
    let n_surfaces = poses
        .iter()
        .map(|p| usize::from(p.surface) + 1)
        .max()
        .unwrap_or(1)
        .max(sizes.len())
        .max(1);
    let mut stats = ReprojectStats {
        gate_source: gates.source,
        scene_lag_ms: Some(gates.scene_lag.lag_ms),
        scene_lag_source: Some(gates.scene_lag.source),
        scene_lag_episode_id: gates.scene_lag.episode_id.clone(),
        scene_lag_unused_rows: Some(gates.scene_lag.unused_rows),
        ..ReprojectStats::default()
    };
    let mut planes = SurfacePlanes { k_inv: *k_inv, per_surface: Vec::new(), gates: gates.clone() };
    planes.per_surface = (0..n_surfaces).map(|_| (Vec::new(), Vec::new())).collect();
    for p in poses {
        let s = usize::from(p.surface);
        let count = pose_tag_count(p);
        let unlocked = accept_with(p, gates, count, false);
        let accepted = accept_with(p, gates, count, true);
        stats.poses_admitted_by_tracked += usize::from(accepted && !unlocked);
        let (true, Some(r), Some(t), Some((anchors, ts))) = (accepted, p.rvec, p.tvec, planes.per_surface.get_mut(s))
        else {
            continue;
        };
        let pose = SurfacePose::new(Vector3::new(r[0], r[1], r[2]), Vector3::new(t[0], t[1], t[2]), p.device_ts);
        ts.push(pose.device_ts());
        anchors.push(pose);
    }

    let mut rows = Vec::with_capacity(gazes.len());
    let mut samples = Vec::with_capacity(gazes.len());

    // Per gaze: every surface's rank and hit, cleared each gaze so no hit leaks into the next.
    let mut ranks: Vec<Option<SurfaceRank>> = vec![None; planes.per_surface.len()];
    let mut ons: Vec<Option<OnSurface>> = (0..planes.per_surface.len()).map(|_| None).collect();
    for g in gazes {
        let was_projected = g.x_mm.is_some() && g.y_mm.is_some();
        let tracker_invalid = g.tracker_invalid();
        if tracker_invalid {
            stats.tracker_invalid += 1;
        } else {
            stats.rows += 1;
        }

        // Tracker-invalid: no gaze direction, lost for a reason no anchor fixes. Passed through so `build_rows` still calls it TrackingLoss, not SurfaceLoss.
        ranks.fill(None);
        ons.iter_mut().for_each(|o| *o = None);
        if !tracker_invalid {
            for (s, (rank, slot)) in ranks.iter_mut().zip(ons.iter_mut()).enumerate() {
                let Some(on) = planes.project(s, g) else { continue };
                *rank = Some(SurfaceRank::new(sizes.get(s), &on.anchor.pose, on.x_mm, on.y_mm));
                *slot = Some(on);
            }
        }
        // Everything below from the winner's own hit, never another surface's.
        let projected = SurfaceRank::pick(&ranks)
            .and_then(|w| Some((u8::try_from(w).unwrap_or(u8::MAX), ons.get_mut(w)?.take()?)));

        match projected {
            Some((surface, OnSurface { anchor: a, x_mm, y_mm, metric, .. })) => {
                if a.interpolated_to.is_some() {
                    stats.interpolated += 1;
                } else {
                    stats.held += 1;
                }
                if !was_projected {
                    stats.recovered += 1;
                } else if g.surface.unwrap_or(0) != surface {
                    stats.surface_changed_vs_live += 1;
                }
                let mut row = g.clone();
                row.surface = Some(surface);
                row.x_mm = Some(x_mm);
                row.y_mm = Some(y_mm);
                // The live row used the surface it chose; this one may differ, so redo 0-1. An unknown extent (0 or negative side) has no 0-1 space: None, never inf, NaN, a flipped sign, or the live row's value (maybe another surface's).
                let norm = sizes
                    .get(usize::from(surface))
                    .filter(|z| z.is_known())
                    .map(|z| SurfaceMm::new(x_mm, y_mm).normalised(*z));
                row.x_norm = norm.map(|n| n.x);
                row.y_norm = norm.map(|n| n.y);
                row.used_pose_device_ts = Some(a.used_ts);
                row.interpolated_to_device_ts = a.interpolated_to;
                // Metric of the plane this row now rests on. `surface_status` and `surface_mm` stay: live evidence, what the wire frame carried.
                row.metric = Some(metric).filter(|m| m.iter().all(|v| v.is_finite()));
                // Anchored now, so no longer a freshness drop; the flag would make `build_rows` call a row with coordinates a gap.
                row.dropped_by_freshness = false;
                row.refusal = None;
                rows.push(row);
                samples.push(SurfacePlanes::sample(g, surface, &a, x_mm, y_mm));
            }
            None => {
                if !tracker_invalid {
                    stats.unanchored += 1;
                }
                if was_projected {
                    stats.lost_vs_live += 1;
                }
                let mut row = g.clone();
                row.surface = None;
                row.x_mm = None;
                row.y_mm = None;
                row.x_norm = None;
                row.y_norm = None;
                // The offline reason, as live would record it; an empty reason would hide why re-analysis lost a live row.
                if !tracker_invalid {
                    let reason = planes.refusal(g);
                    row.refusal = Some(reason);
                    row.dropped_by_freshness = reason == GazeRefusalReason::Lead;
                }
                row.used_pose_device_ts = None;
                row.interpolated_to_device_ts = None;
                row.metric = None;
                rows.push(row);
                samples.push(GazeSampleMm {
                    device_ts: g.device_ts,
                    x_mm: f64::NAN,
                    y_mm: f64::NAN,
                    distance_mm: f64::NAN,
                    r_obj_to_cam: [0.0; 9],
                    t_obj_to_cam: [0.0; 3],
                    lost: true,
                    surface: 0,
                });
            }
        }
    }

    Reprojected { rows, samples, stats, planes }
}

/// Every surface's accepted anchors for one device, with the gates, scene lag and camera they were chosen under. The classifier asks it for a sample's place on a surface the rank did not pick (a seam); the answer is what `reproject` would have written had the rank picked it: same anchor at the same lag-shifted time, no pose borrowed from another sample.
pub struct SurfacePlanes {
    k_inv: Matrix3<f64>,
    per_surface: Vec<(Vec<SurfacePose>, Vec<DeviceTime>)>,
    gates: ReprojectGates,
}

/// One sample on one surface: the anchor, surface mm and the plane's local metric.
struct OnSurface {
    anchor: AnchorChoice,
    x_mm: f64,
    y_mm: f64,
    metric: [f64; 3],
}

impl SurfacePlanes {
    /// Sample instant shifted by the scene lag: the time its anchor is looked up at.
    fn at(&self, g: &GazeRow) -> DeviceTime {
        DeviceTime(g.device_ts.secs() + self.gates.scene_lag.lag_s())
    }

    /// `g` on surface `s`: anchor, surface mm and metric. `None` when the surface has no anchor at the sample's time under the gates, or the ray does not meet its plane in front of the camera.
    fn project(&self, s: usize, g: &GazeRow) -> Option<OnSurface> {
        let (anchors, anchor_ts) = self.per_surface.get(s)?;
        let at = self.at(g);
        let anchor = choose_anchor(anchors, anchor_ts, at, &self.gates)?;
        let (x_mm, y_mm, _, metric) = anchor.pose.project_metric(&self.k_inv, g.x_px, g.y_px)?;
        Some(OnSurface { anchor, x_mm, y_mm, metric })
    }

    /// Why no surface anchored `g`: the first reason other than `NoAnchor`, as live. A surface with an anchor in reach but no answer is `OffPlane`; one with a pose at or before the instant, `Stale`; only later poses, `Lead`.
    fn refusal(&self, g: &GazeRow) -> GazeRefusalReason {
        let at = self.at(g);
        self.per_surface
            .iter()
            .map(|(anchors, anchor_ts)| {
                if choose_anchor(anchors, anchor_ts, at, &self.gates).is_some() {
                    GazeRefusalReason::OffPlane
                } else if anchor_ts.first().is_some_and(|&t| t <= at) {
                    GazeRefusalReason::Stale
                } else if anchor_ts.is_empty() {
                    GazeRefusalReason::NoAnchor
                } else {
                    GazeRefusalReason::Lead
                }
            })
            .find(|r| *r != GazeRefusalReason::NoAnchor)
            .unwrap_or(GazeRefusalReason::NoAnchor)
    }

    /// The classifier sample of `g` on `surface`, carrying that surface's anchor pose and distance, coordinates unclamped. `None` for a tracker-invalid sample and where `Self::project` has no answer.
    #[must_use]
    pub fn sample_on(&self, surface: u8, g: &GazeRow) -> Option<GazeSampleMm> {
        if g.tracker_invalid() {
            return None;
        }
        let on = self.project(usize::from(surface), g)?;
        Some(Self::sample(g, surface, &on.anchor, on.x_mm, on.y_mm))
    }

    fn sample(g: &GazeRow, surface: u8, a: &AnchorChoice, x_mm: f64, y_mm: f64) -> GazeSampleMm {
        GazeSampleMm {
            device_ts: g.device_ts,
            x_mm,
            y_mm,
            distance_mm: a.pose.orthogonal_distance_mm(),
            r_obj_to_cam: a.pose.r_row_major(),
            t_obj_to_cam: a.pose.t_array(),
            lost: false,
            surface,
        }
    }
}

/// The anchor chosen for one sample, plus the provenance the row records. Public because [`choose_anchor`] is: a bench reads the provenance and never carries its own copy of the rule.
#[derive(Clone, Copy, Debug)]
pub struct AnchorChoice {
    pub pose: SurfacePose,
    pub used_ts: DeviceTime,
    pub interpolated_to: Option<DeviceTime>,
}

/// Pick the anchor for `ts` as `ProjectionStage::project_gaze` does (by device time, preferring a bracket), over the whole pose stream rather than an eight-deep ring.
///
/// `anchors` sorted by device time, `anchor_ts` its timestamps (binary search). A caller may pass a prefix of the accepted stream to simulate a bounded delivery-delay budget without a second copy of this rule.
#[must_use]
pub fn choose_anchor(
    anchors: &[SurfacePose],
    anchor_ts: &[DeviceTime],
    ts: DeviceTime,
    gates: &ReprojectGates,
) -> Option<AnchorChoice> {
    // `partition_point`: the first index whose timestamp is past `ts` (the ring's linear scan, offline).
    let split = anchor_ts.partition_point(|&p| p <= ts);
    let before = (split > 0).then(|| &anchors[split - 1]);
    let after = anchors.get(split);

    match (before, after) {
        // Bracketed, as live: interpolated if admitted (span bound or near an endpoint). Not admitted falls to the hold arm below, whose age gate refuses it (`ts - b` exceeds the age); never a hold on `a`. The 1e-9 guard: the stream on disk, unlike the ring, may repeat a stamp.
        (Some(b), Some(a))
            if a.device_ts() - b.device_ts() > 1e-9
                && bracket_admitted(b.device_ts(), a.device_ts(), ts, gates.max_pose_age_seconds) =>
        {
            Some(AnchorChoice {
                pose: b.interpolate(a, ts),
                used_ts: b.device_ts(),
                interpolated_to: Some(a.device_ts()),
            })
        }
        (Some(b), _) => (ts - b.device_ts() <= gates.max_pose_age_seconds).then(|| AnchorChoice {
            pose: *b,
            used_ts: b.device_ts(),
            interpolated_to: None,
        }),
        // Nothing at or before the sample: a future pose can still hold, under the lead bound, not the age budget, as live.
        (None, _) => after
            .filter(|p| p.device_ts() - ts <= gates.max_pose_lead_seconds)
            .map(|a| AnchorChoice { pose: *a, used_ts: a.device_ts(), interpolated_to: None }),
    }
}

/// The live pose-acceptance policy applied to a recorded row. Public like [`choose_anchor`]: a bench using another rule would answer about a pipeline GazeDeck does not have.
#[must_use]
pub fn pose_accepted(p: &PoseRow, gates: &ReprojectGates) -> bool {
    accept_with(p, gates, pose_tag_count(p), true)
}

/// The tag count the live gate judged `p` on: `poses.pose_tag_count`, written on every row; absent is 0 (refused as live).
#[must_use]
pub fn pose_tag_count(p: &PoseRow) -> usize {
    p.pose_tag_count.map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX))
}

/// `update_spatial_truth`'s gates on a recorded row, on `count` tags; `lock_bypass` admits a 1-tag pose the planar lock answered, as live.
fn accept_with(p: &PoseRow, gates: &ReprojectGates, count: usize, lock_bypass: bool) -> bool {
    if p.rvec.is_none() || p.tvec.is_none() {
        return false;
    }
    let forward_blur = p.forward_blur == Some(true);
    if forward_blur && !gates.accept_forward_blur {
        return false;
    }
    // Live: `tracked && pose_tag_count == 1` passes the count gate and meets the ceiling for one tag.
    let tracked_single_tag = lock_bypass && p.tracked == Some(true) && count == 1;
    if gates.min_pose_tags > 0 && count < gates.min_pose_tags && !tracked_single_tag {
        return false;
    }
    // A fitted pose has no residual; it passed a photometric gate instead.
    if forward_blur {
        return true;
    }
    // The ceiling is decided by the shared rule the live stage calls, on the same count.
    let ceiling = reproj_ceiling_px(&gates.projection_config(), count);
    if ceiling.is_finite() && ceiling > 0.0 {
        // `None` is a degenerate solve, refused like an over-threshold residual.
        return matches!(p.reproj_err_px, Some(e) if e <= ceiling);
    }
    true
}

#[cfg(test)]
#[path = "reproject_tests.rs"]
mod tests;
