//! Per-device, per-stimulus I2MC fixation classification and the sample-to-row reduction into GazePlotter event rows. The classifier is [`gazedeck_core::validation::i2mc::classify`]; rows cover the whole stimulus timeline (every sample in exactly one row).

use gazedeck_core::validation::gaze_rate::GazeRate;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use gazedeck_core::recording_format::{GazeRow, PoseRow};
use gazedeck_core::surface::{SurfaceMm, SurfaceSize};
use gazedeck_core::validation::i2mc::{classify_runs, measured_distance_mm, I2mcConfig};
use gazedeck_core::validation::{capture_to_samples, nan_median, EpisodeVerdict, Fixation, GazeSampleMm, ValidationArtefact};

use crate::reproject::{reproject, ReprojectGates, ReprojectStats, SurfacePlanes};
use crate::recorded_session::{JournalRow, RecordedDevice, RecordedSession};
use crate::wall_to_device::WallClockSource;
use super::stimuli::{self, OperatorSegment, Stimuli, StimulusKind, SESSION_STIMULUS};
use super::surface_runs::{Mover, SurfaceRuns};

/// The whole classifier config, recorded verbatim in the report. `Default` is glassesValidator parity (`I2mcConfig::default()`), the study-default reference run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct OfflineFixationConfig {
    pub i2mc: I2mcConfig,
    /// Re-anchor each sample against the recorded pose stream before classifying, not the coordinates the live path wrote (`crate::reproject`). Not classifier taste, so it sits beside `i2mc`; the default stays `true` while [`Self::is_reference`] holds because it changes the plane, not the segmentation. `false` reproduces recorded coordinates byte for byte. Ignored without camera calibration in the manifest.
    #[serde(default = "default_true")]
    pub reproject: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for OfflineFixationConfig {
    fn default() -> Self {
        Self { i2mc: I2mcConfig::default(), reproject: true }
    }
}

impl OfflineFixationConfig {
    /// True iff this config is byte-for-byte the study default (glassesValidator parity, no operator tuning).
    #[must_use]
    pub fn is_reference(&self) -> bool {
        *self == Self::default()
    }

    /// Field-wise comparison with a relative epsilon on floats. The derived `PartialEq` is bit-exact, but a round-tripped config can lose a ULP on a derived threshold such as `merge_dist_deg` (`(20.0 / 600.0).atan().to_degrees()`) through `fixations.report.json` read-back or the settings editor's IPC hop; bit-exact, a just-written reference config reads as "custom" and its reports as stale. The epsilon is far below anything the UI can dial in, so a real change still trips it.
    #[must_use]
    pub fn effectively_equals(&self, other: &Self) -> bool {
        fn close(x: f64, y: f64) -> bool {
            (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0)
        }
        // Compared before the shadowing below, which narrows to `i2mc`: a field added outside `i2mc` and left out here would silently stop invalidating a cached report, and `reproject` changes every coordinate in the CSV.
        if self.reproject != other.reproject {
            return false;
        }
        let (a, b) = (&self.i2mc, &other.i2mc);
        close(a.window_ms, b.window_ms)
            && close(a.step_ms, b.step_ms)
            && a.downsample_factors == b.downsample_factors
            && close(a.threshold_n_std, b.threshold_n_std)
            && close(a.merge_gap_ms, b.merge_gap_ms)
            && close(a.merge_dist_deg, b.merge_dist_deg)
            && close(a.min_dur_ms, b.min_dur_ms)
            && close(a.max_interp_gap_ms, b.max_interp_gap_ms)
            && a.interp_edge_samples == b.interp_edge_samples
            && close(a.max_disp_deg, b.max_disp_deg)
            && close(a.onoffset_thresh, b.onoffset_thresh)
    }

    /// The reference config when this one equals it up to [`Self::effectively_equals`], else unchanged. Call on the way in from an editor: `is_reference` is bit-exact, so a config that lost a ULP in the UI would be stored as "custom" for good and "Reset to reference" could not undo it. A tuned config is stored verbatim.
    #[must_use]
    pub fn snapped_to_reference(self) -> Self {
        if self.effectively_equals(&Self::default()) {
            Self::default()
        } else {
            self
        }
    }
}

/// Per-sample / per-row classification in the Q3 priority order (tracker, then freshness/registration, then I2MC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EyeMovementType {
    Fixation,
    NotClassified,
    TrackingLoss,
    SurfaceLoss,
}

impl EyeMovementType {
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Fixation => "Fixation",
            Self::NotClassified => "NotClassified",
            Self::TrackingLoss => "TrackingLoss",
            Self::SurfaceLoss => "SurfaceLoss",
        }
    }
}

/// One row of `fixations.csv`: a maximal run of consecutive samples sharing the same [`EyeMovementType`] (adjacent different fixations never merge).
#[derive(Clone, Debug)]
pub struct EventRow {
    pub stimulus: String,
    pub participant: String,
    pub timestamp_ms: f64,
    pub duration_ms: f64,
    /// Row end, ms from the same origin: bit-equal to the next row's `timestamp_ms` (same expression on the same instant), so `fixations.csv` prints duration from it and rows tile.
    pub end_ms: f64,
    pub kind: EyeMovementType,
    pub x_mm: Option<f64>,
    pub y_mm: Option<f64>,
    /// `fixations.csv` `fixation_id`: 1..n per participant over `Fixation` rows in file order, across the device's stimuli; `None` on other rows.
    pub fixation_id: Option<u32>,
    /// The row's surface name (`Fixation`, `NotClassified`); `None` on loss rows.
    pub surface: Option<String>,
    /// A `Fixation` row's samples the inside rule counts, time order (`fixation_samples.csv`); empty on other rows.
    pub samples: Vec<FixationSample>,
}

/// One sample of a `Fixation` row on that row's surface: a row of `fixation_samples.csv`, one of the N of the inside rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixationSample {
    /// NTP-aligned Unix seconds.
    pub device_ts: f64,
    pub x_mm: f64,
    pub y_mm: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MsByType {
    pub fixation: f64,
    pub not_classified: f64,
    pub tracking_loss: f64,
    pub surface_loss: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SurfaceResult {
    pub surface: u8,
    pub name: String,
    /// The exact `fixations.csv` `stimulus` of this device's rows on this surface, e.g. `Session (Left map)`.
    pub csv_stimulus: String,
    /// Median perpendicular viewing distance over this surface's non-lost samples, mm. Stated, not used: thresholds are visual angles under each sample's pose. `None` when none carried a finite distance, or with `n_samples_usable` 0 (only rows the classifier saw as lost are here).
    pub viewing_distance_mm: Option<f64>,
    /// Usable samples: the classifier's non-lost ones (tracker-valid, anchored to a pose). Not the result's `n_samples`, which counts every sample including lost.
    pub n_samples_usable: usize,
    /// I2MC fixations "on" this surface: the rank chose it, for any look however far it misses the extent.
    pub n_fixations: usize,
    #[serde(default)]
    pub fixation_ms: Option<f64>,
    /// `Fixation` rows on this surface that are inside it: at least half their projected samples within `[0, width] x [0, height]` mm, no margin. `None` when the extent is unknown. Counted from rows, so never above `n_fixations`.
    #[serde(default)]
    pub n_fixations_inside: Option<usize>,
    #[serde(default)]
    pub fixation_ms_inside: Option<f64>,
    /// Of `n_samples_usable`, those the rank put on another surface that the classifier placed on this one (seam noise inside a run, or a fixation's samples put on the surface most were ranked on); `None`: not counted.
    #[serde(default)]
    pub n_samples_moved: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StimulusResult {
    pub device: String,
    /// The `fixations.csv` `participant` of this result's rows, the join key with `csv_stimulus`.
    pub participant: String,
    pub stimulus: String,
    #[serde(default)]
    pub episode_id: Option<String>,
    /// The `n` of a `Validation n` stimulus (completion order on this device, also when rejected); `None` on `Session`. What [`stimulus_names`] orders by, so no reader parses `stimulus`.
    #[serde(default)]
    pub validation_number: Option<u32>,
    /// The episode artefact's verdict by this build's rule; `None` on `Session` and when the artefact is missing or unreadable.
    #[serde(default)]
    pub verdict: Option<EpisodeVerdict>,
    /// Stimulus bounds on the host wall clock (journal stamps); never compare with the device-clock fields below.
    #[serde(default)]
    pub wall_start: Option<f64>,
    #[serde(default)]
    pub wall_end: Option<f64>,
    /// The clock that carried a `Validation n` window's journal stamps onto device time (`two_way_probe`, `gaze_arrival`); `None` on `Session` (every row) and on a window with an unmappable bound (no sample).
    #[serde(default)]
    pub window_clock: Option<WallClockSource>,
    /// Device time of the stimulus's first and last gaze sample, lost ones included (NTP-aligned Unix seconds, the clock of `source[].time_origin_device_ts`).
    #[serde(default)]
    pub device_start: Option<f64>,
    #[serde(default)]
    pub device_end: Option<f64>,
    #[serde(default)]
    pub surfaces: Vec<SurfaceResult>,
    /// Every sample of the stimulus, lost included; a surface's share of the non-lost ones is its `n_samples_usable`.
    pub n_samples: usize,
    pub n_fixations: usize,
    pub ms_by_type: MsByType,
    /// How this stimulus's samples were re-anchored, `None` when not (no recorded intrinsics, or opted out). A re-projected trace is not the one live emitted, so the report must say which it is and by how much they differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproject: Option<ReprojectStats>,
    /// One entry per fixation, ms: the values `ms_by_type.fixation` sums to, so a client can show the distribution without re-parsing the CSV.
    #[serde(default)]
    pub fixation_durations_ms: Vec<f64>,
    /// Parallel to `fixation_durations_ms`: whether that fixation is inside its surface (`SurfaceResult::n_fixations_inside`), `None` when the extent is unknown.
    #[serde(default)]
    pub fixation_inside: Vec<Option<bool>>,
}

impl StimulusResult {
    /// Whether this is a device's whole-session result. A `Validation n` result is a slice of it, classified again, so a total over results counts only these ([`whole_session_fixations`]). Keyed on the name, not `episode_id`.
    #[must_use]
    pub fn is_whole_session(&self) -> bool {
        self.stimulus == SESSION_STIMULUS
    }

    /// Fixations inside their surface, summed over surfaces; `None` when any surface's count is unknown, or when a report lists no surfaces but has fixations.
    #[must_use]
    pub fn n_fixations_inside(&self) -> Option<usize> {
        if self.surfaces.is_empty() {
            return (self.n_fixations == 0).then_some(0);
        }
        self.surfaces.iter().map(|s| s.n_fixations_inside).sum()
    }
}

/// The fixation total of a recording: each device's whole-session count, summed over devices (a validation episode's fixations are inside its device's `Session`, not added again). Every reader of a total goes through this.
#[must_use]
pub fn whole_session_fixations(results: &[StimulusResult]) -> usize {
    results.iter().filter(|r| r.is_whole_session()).map(|r| r.n_fixations).sum()
}

/// How many of [`whole_session_fixations`] are inside their surface, summed the same way; `None` when any result has an unknown inside count.
#[must_use]
pub fn whole_session_fixations_inside(results: &[StimulusResult]) -> Option<usize> {
    results.iter().filter(|r| r.is_whole_session()).map(StimulusResult::n_fixations_inside).sum()
}

/// Classified output for a whole session: every device's rows (device order, then stimulus order, `Session` first), the per-device per-stimulus summaries, and the operator segments for the report.
pub struct SessionFixations {
    rows: Vec<EventRow>,
    results: Vec<StimulusResult>,
    operator_segments: Vec<OperatorSegment>,
    /// Each device's rate, the one its classifier used, one per device in manifest order (also a device without gaze): the report states it, never re-measures.
    gaze_rates: Vec<GazeRate>,
    /// The session classified: `Report::build` refuses another's rates.
    session_id: String,
}

impl SessionFixations {
    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The rate each device was classified at, parallel to `RecordedSession::devices`.
    #[must_use]
    pub(crate) fn gaze_rates(&self) -> &[GazeRate] {
        &self.gaze_rates
    }

    pub fn rows(&self) -> &[EventRow] {
        &self.rows
    }

    pub fn results(&self) -> &[StimulusResult] {
        &self.results
    }

    #[must_use]
    pub fn n_fixations(&self) -> usize {
        whole_session_fixations(&self.results)
    }

    #[must_use]
    pub fn n_fixations_inside(&self) -> Option<usize> {
        whole_session_fixations_inside(&self.results)
    }

    pub(crate) fn operator_segments(&self) -> &[OperatorSegment] {
        &self.operator_segments
    }
}

/// The distinct stimulus names of `results` across devices: `Session`, then validations by carried `validation_number` (a rejected one in its number's place, names sharing a number in first-seen order), then anything else in first-seen order. Never parses a name.
#[must_use]
pub fn stimulus_names(results: &[StimulusResult]) -> Vec<String> {
    let rank = |r: &StimulusResult| -> (u8, u32) {
        if r.is_whole_session() {
            return (0, 0);
        }
        r.validation_number.map_or((2, 0), |n| (1, n))
    };
    // Each name once, ranked by its first-seen result; the first-seen index breaks ties, so equal ranks keep order without leaning on sort stability.
    let mut ranked: Vec<((u8, u32, usize), &str)> = Vec::new();
    for r in results {
        if !ranked.iter().any(|(_, name)| *name == r.stimulus) {
            let (class, number) = rank(r);
            ranked.push(((class, number, ranked.len()), &r.stimulus));
        }
    }
    ranked.sort_unstable_by_key(|(key, _)| *key);
    ranked.into_iter().map(|(_, name)| name.to_string()).collect()
}

/// Classify every device's gaze trace against every stimulus it spans. Devices run in parallel (`std::thread::scope`); each device's rows stay in stimulus/time order and devices are flattened in manifest order.
pub fn classify_session(
    session: &RecordedSession,
    config: &OfflineFixationConfig,
) -> SessionFixations {
    let devices = session.devices();
    let journal = session.journal();
    let gates = &ReprojectGates::from_manifest(session.manifest().pipeline.as_ref());
    let session_dir = session.dir();

    let per_device: Vec<(Vec<EventRow>, Vec<StimulusResult>, GazeRate)> = std::thread::scope(|scope| {
        let handles: Vec<_> = devices
            .iter()
            .map(|device| {
                let participant = device.participant();
                scope.spawn(move || classify_device(device, participant, session_dir, journal, config, gates))
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("analysis worker panicked")).collect()
    });

    let mut rows = Vec::new();
    let mut results = Vec::new();
    let mut gaze_rates = Vec::with_capacity(devices.len());
    for (device_rows, device_results, rate) in per_device {
        rows.extend(device_rows);
        results.extend(device_results);
        gaze_rates.push(rate);
    }

    // Operator segments are session-wide journal rows on wall time; only an unclosed one's end depends on a device (the first device's last gaze row). Stimuli are per device and live on each result.
    let operator_segments = devices
        .first()
        .map(|d| stimuli::operator_segments(journal, d.wall_span().unwrap_or((0.0, 0.0)).1))
        .unwrap_or_default();

    SessionFixations { rows, results, operator_segments, gaze_rates, session_id: session.manifest().session_id.clone() }
}

fn classify_device(
    device: &RecordedDevice,
    participant: &str,
    session_dir: &std::path::Path,
    journal: &[JournalRow],
    config: &OfflineFixationConfig,
    gates: &ReprojectGates,
) -> (Vec<EventRow>, Vec<StimulusResult>, GazeRate) {
    let mut rows = Vec::new();
    let mut results = Vec::new();
    // One rate per device, before any return (the report states it for every device): a stimulus or surface run is too short to measure its own.
    let rate = GazeRate::of(device.gazes().iter().map(|e| e.row.device_ts.secs()));

    let wall_span = match device.wall_span() {
        Some(span) => span,
        None => return (rows, results, rate), // no gaze rows at all
    };
    let stimuli = Stimuli::build(journal, device.device_id(), wall_span, &device.wall_to_device());

    let Some(device_origin_ts) = time_origin_device_ts(device) else {
        return (rows, results, rate); // no gaze row with a finite device time
    };
    let all_poses: Vec<PoseRow> = device.poses().iter().map(|e| e.row.clone()).collect();
    // Re-anchor offline where the session recorded intrinsics and the caller has not opted out; `None` falls back to the live coordinates.
    let k_inv = config.reproject.then(|| device.k_inverse().copied()).flatten();
    let surface_names: Vec<String> = device.surfaces().iter().map(|s| s.name.clone()).collect();
    let sizes = device.surface_sizes();
    let mut fixations_before = 0usize;

    for stim in stimuli.stimuli() {
        let mut sorted_gazes: Vec<GazeRow> = device
            .gazes()
            .iter()
            .filter(|e| stim.contains_device(e.row.device_ts.secs()))
            .map(|e| e.row.clone())
            .collect();
        sorted_gazes.sort_by(|a, b| a.device_ts.partial_cmp(&b.device_ts).unwrap_or(std::cmp::Ordering::Equal));

        // The pose stream handed to the re-anchorer is the whole device's, not the stimulus's: clipping anchors to the window would refuse exactly the edge samples, an artefact of the windowing.
        let (samples, reproject_stats, planes): (_, _, Option<SurfacePlanes>) = match &k_inv {
            Some(k) => {
                let gates = ReprojectGates {
                    scene_lag: crate::reproject::scene_lag_for(
                        journal,
                        device.device_id(),
                        stim.wall_start(),
                        stim.wall_end(),
                    ),
                    ..gates.clone()
                };
                let out = reproject(&sorted_gazes, &all_poses, k, &sizes, &gates);
                sorted_gazes = out.rows;
                (out.samples, Some(out.stats), Some(out.planes))
            }
            None => (capture_to_samples(sorted_gazes.clone(), all_poses.clone()).0, None, None),
        };
        // A sample's place on a surface the rank did not pick, by the rule `reproject` ranked with; without re-projection nothing is placed.
        let place_on = planes.as_ref().map(|p| {
            let gazes = &sorted_gazes;
            move |i: usize, surface: u8| gazes.get(i).and_then(|g| p.sample_on(surface, g))
        });
        let mover: Option<Mover<'_>> = place_on.as_ref().map(|f| f as Mover<'_>);
        let classified = classify_per_surface(&samples, &config.i2mc, &rate, mover);

        let built = build_rows(
            RowContext {
                participant,
                stimulus_name: stim.name(),
                surface_names: &surface_names,
                sizes: &sizes,
                device_origin_ts,
                rate,
                fixations_before,
            },
            &sorted_gazes,
            &classified,
        );
        let BuiltRows { rows: stim_rows, ms, surfaces: row_surfaces, fixation_inside } = built;
        fixations_before += fixation_inside.len();
        let fixations = &classified.fixations;

        let fixation_durations_ms: Vec<f64> =
            stim_rows.iter().filter(|r| r.kind == EyeMovementType::Fixation).map(|r| r.duration_ms).collect();


        // Every surface a row is on has an entry, so a reader's join never misses: a surface only lost rows are on (live coordinates, no pose on disk) gets one with no samples or distance.
        let surface_result = |k: u8, distance_mm: Option<f64>, n_usable: usize, n_moved: usize, n_fixations: usize| {
            let totals = row_surfaces.get(&k).copied().unwrap_or_default();
            let known = known_extent(&sizes, k).is_some();
            SurfaceResult {
                surface: k,
                name: surface_names.get(usize::from(k)).cloned().unwrap_or_default(),
                csv_stimulus: csv_stimulus(stim.name(), &surface_names, Some(k)),
                viewing_distance_mm: distance_mm,
                n_samples_usable: n_usable,
                n_fixations,
                fixation_ms: Some(totals.fixation_ms),
                n_fixations_inside: known.then_some(totals.n_inside),
                fixation_ms_inside: known.then_some(totals.ms_inside),
                n_samples_moved: Some(n_moved),
            }
        };
        let mut surfaces: Vec<SurfaceResult> = classified
            .surfaces
            .iter()
            .map(|s| surface_result(s.surface, s.distance_mm, s.n_samples_usable, s.n_moved, s.n_fixations))
            .collect();
        let missing: Vec<u8> =
            row_surfaces.keys().copied().filter(|k| !surfaces.iter().any(|s| s.surface == *k)).collect();
        for k in missing {
            surfaces.push(surface_result(k, None, 0, 0, 0));
        }
        surfaces.sort_by_key(|s| s.surface);
        results.push(StimulusResult {
            device: device.label().to_string(),
            participant: participant.to_string(),
            stimulus: stim.name().to_string(),
            episode_id: match stim.kind() {
                StimulusKind::Validation { episode_id, .. } => Some(episode_id.clone()),
                StimulusKind::Session => None,
            },
            validation_number: stim.validation_number(),
            // The fixations stand on the gaze alone, verdict or not.
            verdict: match stim.kind() {
                StimulusKind::Validation { episode_id, .. } => {
                    ValidationArtefact::verdict_of(&ValidationArtefact::read(session_dir, episode_id))
                }
                StimulusKind::Session => None,
            },
            wall_start: Some(stim.wall_start()),
            wall_end: Some(stim.wall_end()),
            window_clock: stim.window_clock(),
            device_start: samples.first().map(|s| s.device_ts.secs()),
            device_end: samples.last().map(|s| s.device_ts.secs()),
            surfaces,
            n_samples: samples.len(),
            n_fixations: fixations.len(),
            ms_by_type: ms,
            reproject: reproject_stats,
            fixation_durations_ms,
            fixation_inside,
        });
        rows.extend(stim_rows);
    }

    (rows, results, rate)
}

/// The zero of a device's `fixations.csv` `timestamp`: the earliest gaze-row device time (NTP-aligned Unix seconds), `None` without gaze rows. In the report as `source[].time_origin_device_ts`: a row's device time is `origin + timestamp / 1000`.
#[must_use]
pub fn time_origin_device_ts(device: &RecordedDevice) -> Option<f64> {
    device.gazes().iter().map(|e| e.row.device_ts.secs()).filter(|t| t.is_finite()).reduce(f64::min)
}

/// The `fixations.csv` `stimulus` of a row on `surface`: the bare name with one surface or none, else `"{stimulus} ({surface name})"`, so GazePlotter draws one plot per monitor. The report's `surfaces[].csv_stimulus` is this string; no reader parses it.
fn csv_stimulus(stimulus: &str, surface_names: &[String], surface: Option<u8>) -> String {
    match surface.and_then(|k| surface_names.get(usize::from(k))) {
        Some(name) if surface_names.len() > 1 => format!("{stimulus} ({name})"),
        _ => stimulus.to_string(),
    }
}

/// Which contiguous run a sample's interval belongs to. Adjacent `Fixation` samples merge into one row only within the same I2MC fixation. Any run also ends where its surface changes (loss types have none), so no row holds samples of two surfaces.
#[derive(Clone, Copy, PartialEq)]
enum RunKey {
    Fixation(usize),
    Other(EyeMovementType, Option<u8>),
}

struct SurfaceClassification {
    surface: u8,
    /// Median perpendicular distance over this surface's non-lost samples, stated in the report; `None` when none is finite.
    distance_mm: Option<f64>,
    n_samples_usable: usize,
    n_moved: usize,
    n_fixations: usize,
}

struct Classified {
    fixations: Vec<Fixation>,
    fixation_surface: Vec<Option<u8>>,
    surfaces: Vec<SurfaceClassification>,
    /// The classifier's view, parallel to the input: a fixation's non-lost samples on its surface's plane, every other sample as ranked.
    samples: Vec<GazeSampleMm>,
}

struct Interval {
    key: RunKey,
    kind: EyeMovementType,
    start: f64,
    end: f64,
    /// Index into `samples`/`sorted_gazes`; `None` for a gap-derived `TrackingLoss` interval with no backing row.
    sample_idx: Option<usize>,
}

/// I2MC once per run of samples on one plane (`SurfaceRuns`): a surface change cuts the stream unless the stretch on the other surface is too short to hold a fixation and `mover` can place it on the run's surface (seam noise). No fixation averages mm of two planes, and a real glance elsewhere, placed on the run's plane, is a saccade away and back, not bridged. Each fixation then goes to the surface most of its samples were ranked on. Without a mover every surface change cuts. One surface: one run, the whole stream.
///
/// Angular thresholds are compared as visual angles under each sample's own pose (`i2mc::classify`), so no distance enters a run and a change of posture does not move them. The median distance per surface is stated in the report, not used. I2MC's saccade-weight cutoff is one per stimulus over every run's weights (`i2mc::classify_runs`), as the reference's per trial: a glance run's own noise-only cutoff split its one fixation.
fn classify_per_surface(samples: &[GazeSampleMm], cfg: &I2mcConfig, rate: &GazeRate, mover: Option<Mover<'_>>) -> Classified {
    let runs = SurfaceRuns::split(samples, cfg, rate, mover);
    let ranges: Vec<std::ops::Range<usize>> = runs.runs().iter().map(|(r, _)| r.clone()).collect();
    let mut fixations = classify_runs(runs.samples(), &ranges, cfg, rate);
    // Runs are contiguous and in order: a fixation's run is the last one starting at or before it.
    let mut fixation_surface: Vec<Option<u8>> = fixations
        .iter()
        .map(|f| runs.runs()[ranges.partition_point(|r| r.start <= f.start_idx) - 1].1)
        .collect();
    let view = runs.settle(samples, &mut fixations, &mut fixation_surface, mover);

    let mut surfaces: Vec<SurfaceClassification> = Vec::new();
    for (s, ranked) in view.iter().zip(samples).filter(|(s, _)| !s.lost) {
        let moved = usize::from(s.surface != ranked.surface);
        match surfaces.iter_mut().find(|c| c.surface == s.surface) {
            Some(c) => {
                c.n_samples_usable += 1;
                c.n_moved += moved;
            }
            None => surfaces.push(SurfaceClassification {
                surface: s.surface,
                distance_mm: None,
                n_samples_usable: 1,
                n_moved: moved,
                n_fixations: 0,
            }),
        }
    }
    surfaces.sort_by_key(|c| c.surface);
    for c in &mut surfaces {
        c.distance_mm = measured_distance_mm(view.iter().filter(|s| s.surface == c.surface));
        c.n_fixations = fixation_surface.iter().filter(|k| **k == Some(c.surface)).count();
    }
    Classified { fixations, fixation_surface, surfaces, samples: view }
}

/// What [`build_rows`] needs about the device and stimulus besides the samples.
struct RowContext<'a> {
    participant: &'a str,
    stimulus_name: &'a str,
    surface_names: &'a [String],
    sizes: &'a [SurfaceSize],
    device_origin_ts: f64,
    /// The device's, as classified: holes are typed on its interval.
    rate: GazeRate,
    /// `Fixation` rows of this device in earlier stimuli: this stimulus numbers from `fixations_before + 1`.
    fixations_before: usize,
}

#[derive(Clone, Copy, Default)]
struct RowTotals {
    fixation_ms: f64,
    n_inside: usize,
    ms_inside: f64,
}

#[derive(Default)]
struct BuiltRows {
    rows: Vec<EventRow>,
    ms: MsByType,
    surfaces: BTreeMap<u8, RowTotals>,
    /// One entry per `Fixation` row, in row order: inside its surface, `None` when the extent is unknown.
    fixation_inside: Vec<Option<bool>>,
}

fn known_extent(sizes: &[SurfaceSize], k: u8) -> Option<SurfaceSize> {
    sizes.get(usize::from(k)).copied().filter(|s| s.is_known())
}

/// Reduce one device's classified samples for one stimulus into GazePlotter event rows covering the whole stimulus timeline.
///
/// Each sample owns `[device_ts_i, device_ts_{i+1})`; the last owns one interval of the device rate. A hole (step over 1.5 intervals, [`GazeRate::is_hole`]) is cut unless both rows are in one fixation: the owning sample keeps `[device_ts_i, device_ts_i + interval)` and the remainder becomes a `TrackingLoss` interval with no backing sample. The classifier's grid gives a fixation followed by a hole the same one interval, so a Fixation row lasts its I2MC duration; a hole inside a fixation is classifier time and stays in its row.
fn build_rows(
    ctx: RowContext<'_>,
    sorted_gazes: &[GazeRow],
    classified: &Classified,
) -> BuiltRows {
    let RowContext { participant, stimulus_name, surface_names, sizes, device_origin_ts, rate, fixations_before } = ctx;
    let samples = &classified.samples;
    let n = samples.len();
    let mut out = BuiltRows::default();
    if n == 0 {
        return out;
    }
    let BuiltRows { rows, ms, surfaces: row_surfaces, fixation_inside } = &mut out;
    let fixations = &classified.fixations;

    let mut fixation_of: Vec<Option<usize>> = vec![None; n];
    for (fi, fx) in fixations.iter().enumerate() {
        let hi = fx.end_idx.min(n.saturating_sub(1));
        if fx.start_idx <= hi {
            for slot in &mut fixation_of[fx.start_idx..=hi] {
                *slot = Some(fi);
            }
        }
    }

    let types: Vec<EyeMovementType> = (0..n)
        .map(|i| {
            let g = &sorted_gazes[i];
            if g.tracker_invalid() {
                EyeMovementType::TrackingLoss
            } else if g.x_mm.is_none() || g.y_mm.is_none() {
                EyeMovementType::SurfaceLoss
            } else if fixation_of[i].is_some() {
                EyeMovementType::Fixation
            } else {
                EyeMovementType::NotClassified
            }
        })
        .collect();

    let interval = rate.interval_s();

    let mut intervals: Vec<Interval> = Vec::with_capacity(n + 1);
    for i in 0..n {
        // A `NotClassified` sample has projected coordinates, so its surface is the one they are on, even when the classifier saw it as lost (no re-projection: live coordinates, no pose on disk).
        let key = match (fixation_of[i], types[i]) {
            (Some(fi), _) => RunKey::Fixation(fi),
            (None, EyeMovementType::NotClassified) => RunKey::Other(EyeMovementType::NotClassified, Some(samples[i].surface)),
            (None, kind) => RunKey::Other(kind, None),
        };
        let start = samples[i].device_ts.secs();
        if i + 1 < n {
            let next = samples[i + 1].device_ts.secs();
            let inside_one_fixation = matches!((fixation_of[i], fixation_of[i + 1]), (Some(a), Some(b)) if a == b);
            if rate.is_hole(next - start) && !inside_one_fixation {
                intervals.push(Interval { key, kind: types[i], start, end: start + interval, sample_idx: Some(i) });
                intervals.push(Interval {
                    key: RunKey::Other(EyeMovementType::TrackingLoss, None),
                    kind: EyeMovementType::TrackingLoss,
                    start: start + interval,
                    end: next,
                    sample_idx: None,
                });
            } else {
                intervals.push(Interval { key, kind: types[i], start, end: next, sample_idx: Some(i) });
            }
        } else {
            intervals.push(Interval { key, kind: types[i], start, end: start + interval, sample_idx: Some(i) });
        }
    }

    let mut idx = 0;
    while idx < intervals.len() {
        let key = intervals[idx].key;
        let kind = intervals[idx].kind;
        let start = intervals[idx].start;
        let mut end = intervals[idx].end;
        let mut j = idx;
        while j + 1 < intervals.len() && intervals[j + 1].key == key {
            j += 1;
            end = intervals[j].end;
        }

        let duration_ms = (end - start) * 1000.0;
        let timestamp_ms = super::csv::timestamp_ms(start, device_origin_ts);
        let end_ms = super::csv::timestamp_ms(end, device_origin_ts);
        debug_assert!((duration_ms - (end_ms - timestamp_ms)).abs() < 1e-6, "row length has two sources");

        let (x_mm, y_mm) = match kind {
            EyeMovementType::Fixation => match key {
                RunKey::Fixation(fi) => (Some(fixations[fi].pos_x_mm), Some(fixations[fi].pos_y_mm)),
                RunKey::Other(..) => (None, None),
            },
            EyeMovementType::NotClassified => {
                let xs: Vec<f64> = (idx..=j)
                    .filter_map(|k| intervals[k].sample_idx)
                    .filter_map(|si| sorted_gazes[si].x_mm)
                    .collect();
                let ys: Vec<f64> = (idx..=j)
                    .filter_map(|k| intervals[k].sample_idx)
                    .filter_map(|si| sorted_gazes[si].y_mm)
                    .collect();
                let mx = nan_median(&xs);
                let my = nan_median(&ys);
                (mx.is_finite().then_some(mx), my.is_finite().then_some(my))
            }
            EyeMovementType::TrackingLoss | EyeMovementType::SurfaceLoss => (None, None),
        };

        match kind {
            EyeMovementType::Fixation => ms.fixation += duration_ms,
            EyeMovementType::NotClassified => ms.not_classified += duration_ms,
            EyeMovementType::TrackingLoss => ms.tracking_loss += duration_ms,
            EyeMovementType::SurfaceLoss => ms.surface_loss += duration_ms,
        }

        // The row's surface, exact by construction: a fixation's (most of its samples'), a `NotClassified` run's key; loss rows are on none.
        let row_surface = match key {
            RunKey::Fixation(fi) => classified.fixation_surface[fi],
            RunKey::Other(_, surface) => surface,
        };
        if let Some(k) = row_surface {
            row_surfaces.entry(k).or_default();
        }

        // Only a fixation is judged inside its surface: at least half of its projected samples on its own surface within the extent (areas of interest are edited in GazePlotter, from these rows and their samples).
        let mut fixation_id = None;
        let mut row_samples = Vec::new();
        if kind == EyeMovementType::Fixation {
            let extent = row_surface.and_then(|k| known_extent(sizes, k));
            row_samples =
                fixation_samples((idx..=j).filter_map(|k| intervals[k].sample_idx), samples, sorted_gazes, row_surface);
            let projected = row_samples.len();
            let inside = extent.map_or(0, |e| {
                row_samples.iter().filter(|s| e.contains(SurfaceMm::new(s.x_mm, s.y_mm))).count()
            });
            let is_inside = extent.map(|_| projected > 0 && 2 * inside >= projected);
            // Numbered where the inside verdict is pushed: ids follow Fixation rows, not I2MC fixations (a run starting surface-lost is a SurfaceLoss row).
            fixation_id = Some(u32::try_from(fixations_before + fixation_inside.len() + 1).unwrap_or(u32::MAX));
            fixation_inside.push(is_inside);
            if let Some(k) = row_surface {
                let totals = row_surfaces.entry(k).or_default();
                totals.fixation_ms += duration_ms;
                if is_inside == Some(true) {
                    totals.n_inside += 1;
                    totals.ms_inside += duration_ms;
                }
            }
        }

        let stimulus = csv_stimulus(stimulus_name, surface_names, row_surface);
        let surface = match kind {
            EyeMovementType::Fixation | EyeMovementType::NotClassified => {
                row_surface.and_then(|k| surface_names.get(usize::from(k))).cloned()
            }
            EyeMovementType::TrackingLoss | EyeMovementType::SurfaceLoss => None,
        };

        rows.push(EventRow {
            stimulus,
            participant: participant.to_string(),
            timestamp_ms,
            duration_ms,
            end_ms,
            kind,
            x_mm,
            y_mm,
            fixation_id,
            surface,
            samples: row_samples,
        });

        idx = j + 1;
    }

    out
}

/// A Fixation row's samples on `row_surface`, time order: the N of the inside rule and the rows of `fixation_samples.csv`.
fn fixation_samples(
    sample_idx: impl Iterator<Item = usize>,
    samples: &[GazeSampleMm],
    sorted_gazes: &[GazeRow],
    row_surface: Option<u8>,
) -> Vec<FixationSample> {
    sample_idx
        .filter_map(|si| {
            // The classifier's coordinates: on the fixation's plane, also for a sample the rank put on another surface. A lost sample inside the span can keep live mm of another surface; with one surface none is skipped.
            let s = &samples[si];
            // A tracker-invalid row may still carry mm (G3 projects it at the image centre): never fixation data.
            if sorted_gazes[si].tracker_invalid() {
                return None;
            }
            let (Some(x), Some(y)) =
                (if s.lost { (sorted_gazes[si].x_mm, sorted_gazes[si].y_mm) } else { (Some(s.x_mm), Some(s.y_mm)) })
            else {
                return None;
            };
            (Some(s.surface) == row_surface).then_some(FixationSample { device_ts: s.device_ts.secs(), x_mm: x, y_mm: y })
        })
        .collect()
}

#[cfg(test)]
#[path = "classify_surface_tests.rs"]
mod surface_tests;

#[cfg(test)]
mod tests {
    use gazedeck_core::clock::DeviceTime;
    use super::*;
    use crate::fixations::surface_runs::coplanar;
    use gazedeck_core::recording_format::JournalEvent;
    use gazedeck_core::validation::i2mc::classify as i2mc_classify;

    use crate::recorded_session::{JournalRow, RecordedDevice, RecordedSession};

    fn gaze(device_ts: f64, x_mm: Option<f64>, y_mm: Option<f64>, valid: Option<bool>, pose_ts: f64) -> GazeRow {
        let (raw_x, raw_y) = if matches!(valid, Some(false)) { (f64::NAN, f64::NAN) } else { (0.5, 0.5) };
        GazeRow {
            surface: None,
            surface_status: None, surface_mm: None, eye_deg: None, metric: None,
            device_ts: DeviceTime(device_ts),
            x_px: 0.0,
            y_px: 0.0,
            valid,
            source_seq: None,
            raw_x_norm: raw_x,
            raw_y_norm: raw_y,
            eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
            used_pose_device_ts: Some(DeviceTime(pose_ts)),
            interpolated_to_device_ts: None,
            x_norm: x_mm.map(|_| 0.5),
            y_norm: y_mm.map(|_| 0.5),
            x_mm,
            y_mm,
            dropped_by_freshness: false, refusal: None,
            carried_deg: None,
            latency_ms: Some(1.0),
        }
    }

    fn pose(device_ts: f64) -> PoseRow {
        PoseRow {
            surface: 0,
            device_ts: DeviceTime(device_ts),
            rvec: Some([0.0, 0.0, 0.0]),
            tvec: Some([0.0, 0.0, 600.0]),
            distance_mm: 600.0,
            detected_tag_ids: vec![0, 1, 2, 3],
            reproj_err_px: Some(0.1),
            processing_ms: Some(1.0),
            latency_ms: None, queue_ms: None, decode_ms: None, mailbox_ms: None, handoff_ms: None,
            tracked: None,
            forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
        }
    }

    fn jitter(i: usize, scale: f64) -> (f64, f64) {
        let a = ((i as f64 * 12.9898).sin() * 43758.5453).fract();
        let b = ((i as f64 * 78.233).sin() * 12345.6789).fract();
        ((a - 0.5) * scale, (b - 0.5) * scale)
    }

    /// Three planted fixations separated by 20 ms saccades, 200 Hz, 600 mm (the parity-test trace).
    fn three_fixation_trace() -> (Vec<GazeRow>, Vec<PoseRow>) {
        let mut gazes = Vec::new();
        let mut t = 0.0;
        let dt = 1.0 / 200.0;
        let mut i = 0usize;
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            gazes.push(gaze(t, Some(10.0 + jx), Some(10.0 + jy), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        for k in 1..=4 {
            let alpha = f64::from(k) / 5.0;
            gazes.push(gaze(t, Some(10.0 + alpha * 40.0), Some(10.0 + alpha * 40.0), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            gazes.push(gaze(t, Some(50.0 + jx), Some(50.0 + jy), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        for k in 1..=4 {
            let alpha = f64::from(k) / 5.0;
            gazes.push(gaze(t, Some(50.0 + alpha * 50.0), Some(50.0 - alpha * 40.0), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            gazes.push(gaze(t, Some(100.0 + jx), Some(10.0 + jy), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        (gazes, vec![pose(0.0)])
    }

    /// Jittered 200 Hz: a fixation, a 400 ms disconnect (over `max_interp_gap_ms`), 100 ms of rows (under one window: no weights). The row before the gap has no I2MC weight (windows end before a segment's last sample), so the fixation ends one row earlier and I2MC extends it to that row's time, as its `fixations.csv` row: never a jittered step or an interval past the gap's edge.
    #[test]
    fn a_fixation_ending_at_a_hard_gap_lasts_as_its_row() {
        let t0 = 1000.0;
        let hash = |k: usize, a: f64| ((k as f64 * a).sin() * 43758.5453).fract();
        let ts: Vec<f64> = (0..120).map(|k| t0 + k as f64 / 200.0 + if k >= 100 { 0.4 } else { 0.0 } + 0.0003 * hash(k, 12.9898)).collect();
        let gazes: Vec<GazeRow> = ts
            .iter()
            .enumerate()
            .map(|(k, &t)| {
                let at = if k < 100 { 10.0 } else { 60.0 };
                gaze(t, Some(at + 0.5 * hash(k, 78.233)), Some(at + 0.5 * hash(k, 39.346)), Some(true), t0)
            })
            .collect();
        let session = RecordedSession::synthetic(vec![RecordedDevice::synthetic("Neon", gazes.clone(), vec![pose(t0)])], Vec::new());
        let config = OfflineFixationConfig::default();
        let classified = classify_session(&session, &config);
        let (samples, _) = capture_to_samples(gazes, vec![pose(t0)]);
        let rate = GazeRate::of_samples(&samples);
        let fx = i2mc_classify(&samples, &config.i2mc, &rate);
        assert_eq!(fx.first().map(|f| f.end_idx), Some(98), "the row before the gap ends the fixation: {fx:?}");
        assert!((ts[99] - ts[98] - rate.interval_s()).abs() > 1e-5, "fixture: a jittered last step");
        assert_eq!(fx[0].duration_ms, (ts[99] - ts[0]) * 1000.0);
        let rows: Vec<&EventRow> = classified.rows().iter().filter(|r| r.kind == EyeMovementType::Fixation).collect();
        assert_eq!((rows.len(), fx.len()), (1, 1));
        assert!((rows[0].duration_ms - fx[0].duration_ms).abs() < 1e-9, "row {} ms, I2MC {} ms", rows[0].duration_ms, fx[0].duration_ms);
    }

    #[test]
    fn parity_with_direct_i2mc_classify() {
        let (gazes, poses) = three_fixation_trace();
        let device = RecordedDevice::synthetic("Neon", gazes.clone(), poses.clone());
        let journal: Vec<JournalRow> = vec![
            JournalRow {
                seq: 0,
                wall_ts: gazes.first().unwrap().device_ts.secs(),
                row: JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 0 },
            },
            JournalRow {
                seq: 1,
                wall_ts: gazes.last().unwrap().device_ts.secs() + 1.0,
                row: JournalEvent::ValidationComplete { episode_id: "ep-1".into() },
            },
        ];
        // The synthetic device's wall_ts mirrors device_ts, so wall_ts spans match.
        let session = RecordedSession::synthetic(vec![device], journal);

        let config = OfflineFixationConfig::default();
        let classified = classify_session(&session, &config);

        let (samples, _loss) = capture_to_samples(gazes, poses);
        let direct = i2mc_classify(&samples, &config.i2mc, &GazeRate::of_samples(&samples));

        let validation_result = classified
            .results()
            .iter()
            .find(|r| r.stimulus == "Validation 1")
            .expect("Validation 1 result present");
        assert_eq!(validation_result.n_fixations, direct.len());
        assert_eq!(validation_result.surfaces.len(), 1);
        let surface = &validation_result.surfaces[0];
        assert_eq!(surface.csv_stimulus, "Validation 1");
        assert_eq!(surface.viewing_distance_mm, Some(gazedeck_core::validation::i2mc::episode_distance_mm(&samples)));
        assert_eq!(surface.n_fixations, direct.len());

        // Cross-check fixation positions via the rows: one Fixation row per fixation, in order.
        let fixation_rows: Vec<&EventRow> = classified
            .rows()
            .iter()
            .filter(|r| r.stimulus == "Validation 1" && r.kind == EyeMovementType::Fixation)
            .collect();
        assert_eq!(fixation_rows.len(), direct.len());
        for (row, fx) in fixation_rows.iter().zip(direct.iter()) {
            assert!((row.x_mm.unwrap() - fx.pos_x_mm).abs() < 1e-9);
            assert!((row.y_mm.unwrap() - fx.pos_y_mm).abs() < 1e-9);
        }
    }

    #[test]
    fn gap_sequence_yields_expected_row_types_and_contiguous_timestamps() {
        // fixation -> saccade (valid, moving) -> gap (invalid) -> saccade -> fixation: the shape of `i2mc.rs`'s `three_fixation_trace` with the transition's two middle samples a blink (`valid = false`), so only per-sample typing changes.
        let mut gazes = Vec::new();
        let mut t = 0.0;
        let dt = 1.0 / 200.0;
        let mut i = 0usize;
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            gazes.push(gaze(t, Some(10.0 + jx), Some(10.0 + jy), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        for k in 1..=4 {
            let alpha = f64::from(k) / 5.0;
            if k == 2 || k == 3 {
                gazes.push(gaze(t, None, None, Some(false), 0.0));
            } else {
                gazes.push(gaze(t, Some(10.0 + alpha * 40.0), Some(10.0 + alpha * 40.0), Some(true), 0.0));
            }
            t += dt;
            i += 1;
        }
        for _ in 0..200 {
            let (jx, jy) = jitter(i, 4.0);
            gazes.push(gaze(t, Some(50.0 + jx), Some(50.0 + jy), Some(true), 0.0));
            t += dt;
            i += 1;
        }
        let poses = vec![pose(0.0)];
        // Wrapped in a wide Validation episode.
        let journal: Vec<JournalRow> = vec![
            JournalRow {
                seq: 0,
                wall_ts: gazes.first().unwrap().device_ts.secs(),
                row: JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 0 },
            },
            JournalRow {
                seq: 1,
                wall_ts: gazes.last().unwrap().device_ts.secs() + 1.0,
                row: JournalEvent::ValidationComplete { episode_id: "ep-1".into() },
            },
        ];
        let device = RecordedDevice::synthetic("Neon", gazes.clone(), poses);
        let session = RecordedSession::synthetic(vec![device], journal);

        let config = OfflineFixationConfig::default();
        let classified = classify_session(&session, &config);
        let rows: Vec<&EventRow> = classified.rows().iter().filter(|r| r.stimulus == "Validation 1").collect();

        // I2MC's boundary walk needs data both sides of a fixation edge, so the last fixation can fall a few samples short of the block end, leaving a short trailing `NotClassified` (as `i2mc.rs` tests). Assert the five-type transition exactly, allow only a `NotClassified` tail.
        let kinds: Vec<EyeMovementType> = rows.iter().map(|r| r.kind).collect();
        let expected_core = [
            EyeMovementType::Fixation,
            EyeMovementType::NotClassified,
            EyeMovementType::TrackingLoss,
            EyeMovementType::NotClassified,
            EyeMovementType::Fixation,
        ];
        assert!(kinds.len() >= expected_core.len(), "too few rows: {kinds:?}");
        assert_eq!(&kinds[..expected_core.len()], &expected_core, "unexpected row-type sequence: {kinds:?}");
        assert!(
            kinds[expected_core.len()..].iter().all(|k| *k == EyeMovementType::NotClassified),
            "trailing rows after the final fixation must be boundary NotClassified, got: {kinds:?}"
        );

        for w in rows.windows(2) {
            let prev_end = w[0].timestamp_ms + w[0].duration_ms;
            assert!((prev_end - w[1].timestamp_ms).abs() < 1e-6, "gap/overlap between rows: {prev_end} vs {}", w[1].timestamp_ms);
        }

        // Durations sum to the stimulus span (first sample to last + one median interval).
        let total: f64 = rows.iter().map(|r| r.duration_ms).sum();
        let expected = (gazes.last().unwrap().device_ts - gazes.first().unwrap().device_ts) * 1000.0 + dt * 1000.0;
        assert!((total - expected).abs() < 1e-6, "total {total} vs expected {expected}");
    }

    #[test]
    fn stream_gap_beyond_threshold_yields_tracking_loss_row_of_right_length() {
        let dt = 1.0 / 200.0;
        let mut gazes = Vec::new();
        for i in 0..20 {
            gazes.push(gaze(f64::from(i) * dt, Some(10.0), Some(10.0), Some(true), 0.0));
        }
        // A stream gap: the next sample arrives 500 ms after the last (>> the 250 ms default max_interp_gap_ms), the device otherwise tracking fine.
        let gap_s = 0.5;
        let jump_from = 19.0 * dt; // the last pre-gap sample's device_ts
        for i in 0..20 {
            gazes.push(gaze(jump_from + gap_s + f64::from(i) * dt, Some(10.0), Some(10.0), Some(true), 0.0));
        }
        let poses = vec![pose(0.0)];
        // Through a Validation stimulus to avoid `Session`'s half-open boundary.
        let journal: Vec<JournalRow> = vec![
            JournalRow {
                seq: 0,
                wall_ts: gazes.first().unwrap().device_ts.secs(),
                row: JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 0 },
            },
            JournalRow {
                seq: 1,
                wall_ts: gazes.last().unwrap().device_ts.secs() + 1.0,
                row: JournalEvent::ValidationComplete { episode_id: "ep-1".into() },
            },
        ];
        let device = RecordedDevice::synthetic("Neon", gazes, poses);
        let session = RecordedSession::synthetic(vec![device], journal);

        let config = OfflineFixationConfig::default();
        let classified = classify_session(&session, &config);
        let rows: Vec<&EventRow> = classified.rows().iter().filter(|r| r.stimulus == "Validation 1").collect();

        let gap_row = rows
            .iter()
            .find(|r| r.kind == EyeMovementType::TrackingLoss)
            .expect("a TrackingLoss row must appear at the stream gap");

        let expected_len_ms = (gap_s - dt) * 1000.0;
        assert!(
            (gap_row.duration_ms - expected_len_ms).abs() < 1e-6,
            "gap row duration {} vs expected {expected_len_ms}",
            gap_row.duration_ms
        );
        assert!(gap_row.x_mm.is_none() && gap_row.y_mm.is_none());
        let _ = jump_from;
    }

    /// `gazes` through one Validation stimulus (no half-open `Session` edge): its rows, and I2MC run directly on the same samples at the device rate.
    fn validation_rows(gazes: Vec<GazeRow>) -> (Vec<EventRow>, Vec<gazedeck_core::validation::Fixation>) {
        let poses = vec![pose(0.0)];
        let journal: Vec<JournalRow> = vec![
            JournalRow {
                seq: 0,
                wall_ts: gazes.first().unwrap().device_ts.secs(),
                row: JournalEvent::ValidationStart { episode_id: "ep-1".into(), device_id: 0 },
            },
            JournalRow {
                seq: 1,
                wall_ts: gazes.last().unwrap().device_ts.secs() + 1.0,
                row: JournalEvent::ValidationComplete { episode_id: "ep-1".into() },
            },
        ];
        let config = OfflineFixationConfig::default();
        let (samples, _) = capture_to_samples(gazes.clone(), poses.clone());
        let direct = i2mc_classify(&samples, &config.i2mc, &GazeRate::of_samples(&samples));
        let session = RecordedSession::synthetic(vec![RecordedDevice::synthetic("Neon", gazes, poses)], journal);
        let rows = classify_session(&session, &config).rows().iter().filter(|r| r.stimulus == "Validation 1").cloned().collect();
        (rows, direct)
    }

    fn of_kind(rows: &[EventRow], kind: EyeMovementType) -> Vec<&EventRow> {
        rows.iter().filter(|r| r.kind == kind).collect()
    }

    /// A 10 ms hole in the saccade (outside any fixation) at 200 Hz is a 5 ms `TrackingLoss` row; the row before keeps one interval. 1 % duplicate stamps leave the interval at 5 ms. At 100 Hz (G3: I2MC snaps to 90 Hz windows, the grid stays at 10 ms), a hole right after a fixation's last row leaves its Fixation row exactly as long as I2MC's fixation.
    #[test]
    fn short_hole_outside_a_fixation_is_tracking_loss() {
        let (mut gazes, _) = three_fixation_trace();
        for k in (50..gazes.len()).step_by(100).rev() {
            let dup = gazes[k].clone();
            gazes.insert(k, dup);
        }
        let rate = GazeRate::of(gazes.iter().map(|g| g.device_ts.secs()));
        assert!((rate.interval_s() - 0.005).abs() < 1e-9, "duplicates are not intervals: {rate:?}");
        assert!(rate.is_hole(0.010));
        let mid_saccade = gazes.iter().position(|g| g.x_mm.is_some_and(|x| (x - 26.0).abs() < 1e-9)).expect("saccade sample");
        let hole_from = gazes[mid_saccade - 1].device_ts.secs();
        gazes.remove(mid_saccade);
        let (rows, _) = validation_rows(gazes);
        let loss = of_kind(&rows, EyeMovementType::TrackingLoss);
        assert_eq!(loss.len(), 1, "{:?}", rows.iter().map(|r| (r.kind, r.timestamp_ms, r.duration_ms)).collect::<Vec<_>>());
        assert!((loss[0].duration_ms - 5.0).abs() < 1e-6, "{}", loss[0].duration_ms);
        assert!((loss[0].timestamp_ms - (hole_from + 0.005) * 1000.0).abs() < 1e-6);
        let ms_loss: f64 = loss.iter().map(|r| r.duration_ms).sum();
        assert!((ms_loss - 5.0).abs() < 1e-6);

        // 100 Hz, rows right after each fixation's last row dropped.
        let (gazes, _) = three_fixation_trace();
        let slow: Vec<GazeRow> =
            gazes.into_iter().map(|g| GazeRow { device_ts: DeviceTime(g.device_ts.secs() * 2.0), ..g }).collect();
        let (_, lossless) = validation_rows(slow.clone());
        let mut drop: Vec<usize> = lossless.iter().flat_map(|f| [f.end_idx + 1, f.end_idx + 2]).filter(|&k| k < slow.len()).collect();
        drop.sort_unstable();
        let holed: Vec<GazeRow> = slow.into_iter().enumerate().filter(|(k, _)| drop.binary_search(k).is_err()).map(|(_, g)| g).collect();
        let (rows, fixations) = validation_rows(holed.clone());
        let rate = GazeRate::of(holed.iter().map(|g| g.device_ts.secs()));
        assert_eq!((rate.classifier_hz, (rate.interval_s() - 0.010).abs() < 1e-9), (90.0, true));
        let followed_by_hole =
            fixations.iter().filter(|f| holed.get(f.end_idx + 1).is_some_and(|n| rate.is_hole(n.device_ts - holed[f.end_idx].device_ts))).count();
        assert!(followed_by_hole >= 1, "fixture: a hole right after a fixation");
        let fix_rows = of_kind(&rows, EyeMovementType::Fixation);
        assert_eq!(fix_rows.len(), fixations.len());
        for (row, fx) in fix_rows.iter().zip(&fixations) {
            assert!((row.duration_ms - fx.duration_ms).abs() < 1e-6, "row {} ms vs I2MC {} ms", row.duration_ms, fx.duration_ms);
        }
    }

    /// A 10 ms hole inside a fixation is classifier time: still three Fixation rows, no `TrackingLoss`.
    #[test]
    fn hole_inside_a_fixation_keeps_one_fixation_row() {
        let (mut gazes, _) = three_fixation_trace();
        gazes.remove(300);
        let (rows, fixations) = validation_rows(gazes);
        assert_eq!(fixations.len(), 3);
        assert!(fixations[1].start_idx < 300 && fixations[1].end_idx >= 300, "fixture: hole inside fixation 2");
        assert_eq!(of_kind(&rows, EyeMovementType::Fixation).len(), 3);
        assert!(of_kind(&rows, EyeMovementType::TrackingLoss).is_empty());
    }

    /// A 200 ms tracker-invalid stretch inside fixation 2 (under `max_interp_gap_ms` 250): I2MC interpolates it, the row follows I2MC (one Fixation row, no TrackingLoss), and no stretch sample is fixation data, also when the invalid rows carry mm (G3 image centre).
    #[test]
    fn invalid_stretch_inside_a_fixation_is_fixation_time() {
        for mm in [None, Some(200.0)] {
            let (mut gazes, _) = three_fixation_trace();
            for g in &mut gazes[290..330] {
                *g = gaze(g.device_ts.secs(), mm, mm, Some(false), 0.0);
            }
            let (from, to) = (gazes[290].device_ts.secs(), gazes[329].device_ts.secs());
            let (rows, fixations) = validation_rows(gazes);
            assert_eq!(fixations.len(), 3, "I2MC bridges the stretch ({mm:?})");
            assert!(fixations[1].start_idx < 290 && fixations[1].end_idx >= 329, "fixture: stretch inside fixation 2");
            let fix_rows = of_kind(&rows, EyeMovementType::Fixation);
            assert_eq!(fix_rows.len(), 3, "{mm:?}");
            assert!(of_kind(&rows, EyeMovementType::TrackingLoss).is_empty(), "{mm:?}");
            assert!((fix_rows[1].duration_ms - fixations[1].duration_ms).abs() < 1e-6, "{} vs {}", fix_rows[1].duration_ms, fixations[1].duration_ms);
            assert!(!fix_rows[1].samples.is_empty());
            assert!(fix_rows[1].samples.iter().all(|s| s.device_ts < from || s.device_ts > to), "stretch sample in fixation_samples ({mm:?})");
        }
    }

    /// A 300 ms tracker-invalid stretch (over `max_interp_gap_ms` 250) inside fixation 2 ends it: one TrackingLoss row from the stretch's first sample to the first valid sample after it, Fixation rows on both sides, none over the stretch.
    #[test]
    fn invalid_stretch_over_max_interp_gap_ends_the_fixation() {
        let (mut gazes, _) = three_fixation_trace();
        for g in &mut gazes[270..330] {
            *g = gaze(g.device_ts.secs(), None, None, Some(false), 0.0);
        }
        let (from, after) = (gazes[270].device_ts.secs() * 1000.0, gazes[330].device_ts.secs() * 1000.0);
        let (rows, _) = validation_rows(gazes);
        let shape = || rows.iter().map(|r| (r.kind, r.timestamp_ms, r.end_ms)).collect::<Vec<_>>();
        let loss = of_kind(&rows, EyeMovementType::TrackingLoss);
        assert_eq!(loss.len(), 1, "{:?}", shape());
        assert!((loss[0].timestamp_ms - from).abs() < 1e-6 && (loss[0].end_ms - after).abs() < 1e-6, "{:?}", shape());
        let fix_rows = of_kind(&rows, EyeMovementType::Fixation);
        assert!(fix_rows.iter().any(|r| r.end_ms <= from + 1e-6) && fix_rows.iter().any(|r| r.timestamp_ms >= after - 1e-6), "{:?}", shape());
        assert!(fix_rows.iter().all(|r| r.end_ms <= from + 1e-6 || r.timestamp_ms >= after - 1e-6), "{:?}", shape());
    }

    /// One gaze row: no rate, one row of finite bounds, no `TrackingLoss`; the report states the rate as null.
    #[test]
    fn a_single_row_stimulus_has_no_rate() {
        let gazes = vec![gaze(0.0, Some(10.0), Some(10.0), Some(true), 0.0)];
        let (rows, _) = validation_rows(gazes.clone());
        assert_eq!(rows.len(), 1);
        assert!(rows[0].timestamp_ms.is_finite() && rows[0].duration_ms.is_finite());
        assert!(of_kind(&rows, EyeMovementType::TrackingLoss).is_empty());
        let session = RecordedSession::synthetic(vec![RecordedDevice::synthetic("Neon", gazes, vec![pose(0.0)])], Vec::new());
        let config = OfflineFixationConfig::default();
        let report = super::super::report::Report::build(&session, &config, &classify_session(&session, &config));
        assert_eq!(report.source[0].gaze_rate_hz, None);
        assert_eq!((report.source[0].n_expected_samples, report.source[0].n_missing_samples), (1, 0));
    }

    /// A session whose manifest carried intrinsics re-anchors before classifying: samples the live path left unprojected come back as classifiable data, not SurfaceLoss rows.
    #[test]
    fn a_session_with_intrinsics_reanchors_and_recovers_refused_samples() {
        // 30 Hz poses across the trace, 200 Hz gaze: every interior sample is bracketed.
        let poses: Vec<PoseRow> = (0..40).map(|i| pose(f64::from(i) * 0.0333)).collect();
        let mut gazes = Vec::new();
        for i in 0..240 {
            let ts = f64::from(i) * 0.005;
            let mut g = gaze(ts, Some(50.0), Some(50.0), Some(true), 0.0);
            // Gaze pixels the re-projector uses: identity camera, pose at z = 600 mm, x_mm = x_px * 600.
            g.x_px = 0.1;
            g.y_px = 0.05;
            // Every third sample is one the live path refused (the burst-delivery population).
            if i % 3 == 0 {
                g.x_mm = None;
                g.y_mm = None;
                g.used_pose_device_ts = None;
                g.dropped_by_freshness = true;
            }
            gazes.push(g);
        }
        let journal: Vec<JournalRow> = Vec::new();
        let device = RecordedDevice::synthetic("Neon", gazes.clone(), poses)
            .with_k_inverse(nalgebra::Matrix3::identity());
        let session = RecordedSession::synthetic(vec![device], journal);

        let classified = classify_session(&session, &OfflineFixationConfig::default());
        let result = classified.results().first().expect("one stimulus");
        let stats = result.reproject.clone().expect("re-projection ran");

        assert_eq!(stats.rows, result.n_samples);
        assert_eq!(stats.recovered, stats.rows.div_ceil(3), "every third sample was refused live");
        assert_eq!(stats.unanchored, 0);
        assert_eq!(stats.lost_vs_live, 0, "offline sees a superset of the poses");
        assert_eq!(
            stats.interpolated, stats.rows,
            "30 Hz poses across a 200 Hz trace bracket every sample"
        );
        assert_eq!(stats.interpolated + stats.held + stats.unanchored, stats.rows);

        // No SurfaceLoss survives: every sample now has an anchor.
        assert!(
            !classified.rows().iter().any(|r| r.kind == EyeMovementType::SurfaceLoss),
            "recovered samples must stop reading as surface loss"
        );
    }

    /// Opting out reproduces the recorded coordinates: refused samples stay refused and the run says it was not re-projected.
    #[test]
    fn opting_out_of_reprojection_keeps_the_recorded_coordinates() {
        let poses: Vec<PoseRow> = (0..40).map(|i| pose(f64::from(i) * 0.0333)).collect();
        let mut gazes = Vec::new();
        for i in 0..240 {
            let mut g = gaze(f64::from(i) * 0.005, Some(50.0), Some(50.0), Some(true), 0.0);
            g.x_px = 0.1;
            if i % 3 == 0 {
                g.x_mm = None;
                g.y_mm = None;
                g.used_pose_device_ts = None;
                g.dropped_by_freshness = true;
            }
            gazes.push(g);
        }
        let device = RecordedDevice::synthetic("Neon", gazes, poses)
            .with_k_inverse(nalgebra::Matrix3::identity());
        let session = RecordedSession::synthetic(vec![device], Vec::new());

        let config = OfflineFixationConfig { reproject: false, ..Default::default() };
        let classified = classify_session(&session, &config);
        assert!(classified.results()[0].reproject.is_none());
        // Live coordinates carry live's lag in force: the report claims no re-anchoring lag for them.
        let report = super::super::report::Report::build(&session, &config, &classified);
        let json = serde_json::to_value(&report).unwrap();
        assert!(json["results"][0].get("reproject").is_none(), "no reproject block, so no scene_lag_*");
        assert!(
            classified.rows().iter().any(|r| r.kind == EyeMovementType::SurfaceLoss),
            "without re-projection the refused samples stay gaps"
        );
    }

    /// A reference config that lost a ULP in an editor is stored as the reference, so `is_reference` (bit-exact) and report freshness hold; without the snap, Save flipped a study to "custom" for good.
    #[test]
    fn a_reference_config_that_lost_a_ulp_snaps_back_to_the_reference() {
        let mut drifted = OfflineFixationConfig::default();
        drifted.i2mc.merge_dist_deg = f64::from_bits(drifted.i2mc.merge_dist_deg.to_bits() + 1);

        assert!(!drifted.is_reference(), "one ULP is enough to fail the bit-exact test");
        assert!(drifted.effectively_equals(&OfflineFixationConfig::default()));
        assert!(drifted.clone().snapped_to_reference().is_reference());
    }

    /// The snap must not swallow a real edit: 50 ms to 60 ms, the smallest change the panel can express, is fourteen orders above the epsilon.
    #[test]
    fn a_tuned_config_is_stored_verbatim() {
        let mut tuned = OfflineFixationConfig::default();
        tuned.i2mc.min_dur_ms = 60.0;

        assert!(!tuned.effectively_equals(&OfflineFixationConfig::default()));
        let stored = tuned.clone().snapped_to_reference();
        assert_eq!(stored, tuned);
        assert!(!stored.is_reference());
    }

    /// `reproject` sits outside `i2mc` and changes every CSV coordinate, so it must not fall through the float comparison.
    #[test]
    fn turning_reprojection_off_is_never_effectively_the_reference() {
        let opted_out = OfflineFixationConfig { reproject: false, ..Default::default() };
        assert!(!opted_out.effectively_equals(&OfflineFixationConfig::default()));
        assert!(!opted_out.clone().snapped_to_reference().is_reference());
    }

    /// A 60 ms glance to another surface (long enough to hold a fixation) ends a fixation instead of being interpolated across, also with a mover: masking it as lost would let I2MC bridge it.
    #[test]
    fn a_glance_to_another_surface_splits_the_fixation() {
        let sample = |i: usize, surface: u8| GazeSampleMm {
            surface,
            device_ts: DeviceTime(1.0 + i as f64 * 0.005),
            // Sub-millimetre fixational jitter; I2MC needs a signal to cluster.
            x_mm: 100.0 + 0.3 * (i as f64 * 1.7).sin(),
            y_mm: 100.0 + 0.3 * (i as f64 * 2.3).cos(),
            distance_mm: 600.0,
            r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: false,
        };
        let samples: Vec<GazeSampleMm> = (0..212)
            .map(|i| sample(i, if (100..112).contains(&i) { 1 } else { 0 }))
            .collect();
        let fixations = classify_per_surface(&samples, &I2mcConfig::default(), &GazeRate::of_samples(&samples), Some(&coplanar(&samples))).fixations;
        assert!(!fixations.is_empty());
        for f in &fixations {
            let on: std::collections::BTreeSet<u8> =
                samples[f.start_idx..=f.end_idx].iter().map(|s| s.surface).collect();
            assert_eq!(on.len(), 1, "fixation {}..={} spans surfaces {on:?}", f.start_idx, f.end_idx);
        }
        for w in fixations.windows(2) {
            assert!(w[0].end_idx < w[1].start_idx, "fixations overlap");
        }
    }
}
