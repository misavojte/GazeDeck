//! Live episode progress for the operator's checkmarks: points looked at, head shakes and nods seen during the nodding step, the hint to say, and when the nodding step is due. `EpisodeProgress` rides every `device:live_state` event of a device in an episode and the CLI `validation progress` answer.
//! Feedback only: never gates Complete, never feeds the score (`validation::LagScore`).
//!
//! Head rotation = pose `rvec` relative to the nodding step's first pose (translation is not a nod). A swing counts only if it helps the lag estimator: MIN_SWING_DEG..MAX_SWING_DEG turnaround to turnaround, within MIN_SWING_S and MAX_SPEED_DEG_S, surface registered, eyes on the hold point throughout. Best: +-10 deg with 0.35-0.45 s half-swings; faster loses scene frames at 25 Hz, past +-15 deg the eye breaks off.
//! Time = host monotonic ms since the episode's start: UI feedback durations (clock rule 1), never aligned with device time.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use serde::Serialize;

use gazedeck_core::surface::ValidationTargetMm;
use gazedeck_core::validation::matching::MatchingConfig;
use gazedeck_core::validation::{held_target, match_radius_mm, INFERRED_S_PER_TARGET};

use crate::event::AppEvent;
use crate::orchestrator::DeviceLiveState;

/// Qualifying full cycles each direction asks for; counts cap here.
pub const NODS_PER_DIRECTION: u32 = 3;
/// Dwell near a point that ticks it, ms. The backend calls a points step under half of this per target too short (`validation::MIN_POINTS_S_PER_TARGET`): change both together.
const POINT_DWELL_MS: f64 = 1000.0;
/// Majority vote over this many ticks: survives one isolated jump tick, not a sustained look-away.
const NEAR_FILTER_SAMPLES: usize = 3;
const MIN_SWING_DEG: f64 = 8.0;
/// Swings between this and MIN_SWING_DEG earn a "bigger" hint.
const SMALL_SWING_DEG: f64 = 3.0;
/// Swings past this earn a "smaller" hint.
const MAX_SWING_DEG: f64 = 32.0;
const MIN_SWING_S: f64 = 0.3;
const MAX_SPEED_DEG_S: f64 = 100.0;
/// Share of a swing's ticks that must have a registered surface (and eyes on the hold point).
const MIN_POSE_SHARE: f64 = 0.9;
/// A turnaround is confirmed once the head is this far back from it, deg.
const TURN_DEG: f64 = 2.0;
const HINT_HOLD_MS: f64 = 2000.0;
/// A shorter pose gap is not "lost": projection and lag score interpolate over it alike.
const POSE_LOST_GRACE_MS: f64 = 500.0;
/// Ticks kept for a swing's checks; longer than any swing that can qualify.
const SAMPLE_WINDOW_MS: f64 = 5000.0;

/// What the operator says to the wearer; the client words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum NodHint {
    Slower,
    Bigger,
    Smaller,
    Eyes,
    View,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct EpisodeProgress {
    pub episode_id: String,
    pub device_id: u32,
    /// Labels of the points looked at for a second, in the order ticked.
    pub points_seen: Vec<String>,
    /// Qualifying full head shakes (yaw) of the nodding step, capped at `per_direction`.
    pub shakes: u32,
    /// Qualifying full nods (pitch), capped at `per_direction`.
    pub nods: u32,
    pub per_direction: u32,
    /// Held two seconds at a time; `None` when nothing needs saying.
    pub hint: Option<NodHint>,
    /// Target held while nodding (the point the lag score holds).
    pub hold_target: Option<String>,
    /// Target the gaze is on at this tick by the matcher's radius, unfiltered.
    pub gaze_target: Option<String>,
    /// The nodding step is due: every point ticked, or the points step ran its cap (2 x `INFERRED_S_PER_TARGET` per target).
    pub nod_due: bool,
    /// Seconds until the cap makes `nod_due`; 0 once due.
    pub nod_due_in_s: f64,
}

/// Every in-flight episode's tracker by device id. Owned by the session, cloned into each device task at activation: a reactivated device finds its episode again, and the device task never takes the orchestrator lock.
pub type EpisodeProgressSlots = Arc<Mutex<HashMap<u32, EpisodeTracker>>>;

type Mat3 = [f64; 9];

fn rodrigues(r: [f64; 3]) -> Mat3 {
    let th = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    if th < 1e-12 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    }
    let (x, y, z) = (r[0] / th, r[1] / th, r[2] / th);
    let (s, c) = th.sin_cos();
    let v = 1.0 - c;
    [
        c + x * x * v, x * y * v - z * s, x * z * v + y * s,
        y * x * v + z * s, c + y * y * v, y * z * v - x * s,
        z * x * v - y * s, z * y * v + x * s, c + z * z * v,
    ]
}

/// Camera rotation from `r0` to `r` as (yaw, pitch) degrees about the camera's y and x axes.
fn head_yaw_pitch(r0: &Mat3, r: &Mat3) -> (f64, f64) {
    // D = R . R0^T: its small-angle vector is the head's rotation, sign flipped (irrelevant to swing counting).
    let d = |i: usize, j: usize| r[i * 3] * r0[j * 3] + r[i * 3 + 1] * r0[j * 3 + 1] + r[i * 3 + 2] * r0[j * 3 + 2];
    let k = 180.0 / std::f64::consts::PI / 2.0;
    ((d(0, 2) - d(2, 0)) * k, (d(2, 1) - d(1, 2)) * k)
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    t: f64,
    yaw: f64,
    pitch: f64,
    ok: bool,
    eyes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Yaw,
    Pitch,
}

impl Axis {
    fn of(self, s: &Sample) -> f64 {
        match self {
            Self::Yaw => s.yaw,
            Self::Pitch => s.pitch,
        }
    }
}

/// One axis's turnaround tracker: a swing runs turnaround to turnaround.
#[derive(Debug)]
struct SwingAxis {
    axis: Axis,
    extreme: Option<Sample>,
    last: Option<Sample>,
    dir: f64,
    /// Qualifying half-swings.
    halves: u32,
}

impl SwingAxis {
    fn new(axis: Axis) -> Self {
        Self { axis, extreme: None, last: None, dir: 0.0, halves: 0 }
    }

    /// The swing this sample closed, if any.
    fn push(&mut self, s: Sample) -> Option<(Sample, Sample)> {
        let v = self.axis.of(&s);
        let Some(extreme) = self.extreme else {
            self.extreme = Some(s);
            return None;
        };
        let e = self.axis.of(&extreme);
        if self.dir == 0.0 {
            if (v - e).abs() >= TURN_DEG {
                // Rest to the first turnaround is half a swing: not scored.
                self.dir = (v - e).signum();
                self.extreme = Some(s);
            }
            return None;
        }
        if (v - e) * self.dir > 0.0 {
            self.extreme = Some(s);
            return None;
        }
        if (e - v) * self.dir < TURN_DEG {
            return None;
        }
        let closed = self.last.map(|from| (from, extreme));
        self.last = Some(extreme);
        self.extreme = Some(s);
        self.dir = -self.dir;
        closed
    }
}

/// One episode's progress, pushed one live state per emit tick.
#[derive(Debug)]
pub struct EpisodeTracker {
    episode_id: String,
    device_id: u32,
    surface_index: u8,
    targets: Vec<ValidationTargetMm>,
    hold: Option<String>,
    matching: MatchingConfig,
    start: Instant,
    nodding: bool,
    /// Ticked labels in tick order.
    seen: Vec<String>,
    near_since: Option<(String, f64)>,
    /// Last NEAR_FILTER_SAMPLES raw labels, newest last.
    near_buf: VecDeque<Option<String>>,
    gaze_target: Option<String>,
    r0: Option<Mat3>,
    samples: VecDeque<Sample>,
    yaw: SwingAxis,
    pitch: SwingAxis,
    hint: Option<(NodHint, f64)>,
    /// Since when the pose has been missing; `None` while it is there.
    pose_lost_since: Option<f64>,
}

impl EpisodeTracker {
    /// `targets` in surface mm on surface `surface_index` of `surface_mm`; `matching` = the scorer's config (`validation_config`), so ticks use the matcher's radius.
    #[must_use]
    pub fn new(
        episode_id: String,
        device_id: u32,
        surface_index: u8,
        targets: Vec<ValidationTargetMm>,
        surface_mm: (f64, f64),
        matching: MatchingConfig,
        start: Instant,
    ) -> Self {
        let hold = held_target(&targets, surface_mm).map(|t| t.label.clone());
        Self {
            episode_id,
            device_id,
            surface_index,
            targets,
            hold,
            matching,
            start,
            nodding: false,
            seen: Vec::new(),
            near_since: None,
            near_buf: VecDeque::with_capacity(NEAR_FILTER_SAMPLES + 1),
            gaze_target: None,
            r0: None,
            samples: VecDeque::new(),
            yaw: SwingAxis::new(Axis::Yaw),
            pitch: SwingAxis::new(Axis::Pitch),
            hint: None,
            pose_lost_since: None,
        }
    }

    pub fn set_nodding(&mut self) {
        self.nodding = true;
    }

    /// Host ms since the episode started, the tracker's clock.
    #[must_use]
    pub fn ms_at(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.start).as_secs_f64() * 1000.0
    }

    /// Radius in surface mm within which the gaze is on a target, at the pose's viewing distance.
    #[must_use]
    pub fn radius_mm(&self, distance_mm: f64) -> f64 {
        match_radius_mm(&self.matching, &self.targets, distance_mm)
    }

    fn target_under_gaze(&self, gm: Option<(f64, f64)>, radius_mm: f64) -> Option<String> {
        let (gx, gy) = gm?;
        let mut best = None;
        let mut best_d = radius_mm;
        for t in &self.targets {
            let d = (gx - t.x_mm).hypot(gy - t.y_mm);
            if d < best_d {
                best = Some(&t.label);
                best_d = d;
            }
        }
        best.cloned()
    }

    /// One live tick at `now` ms since the episode started.
    pub fn push(&mut self, now: f64, ls: &DeviceLiveState) {
        let surf = ls.surfaces.get(usize::from(self.surface_index));
        let gm = if ls.gaze_surface == Some(self.surface_index) { ls.gaze_mm } else { None };
        let radius = self.radius_mm(surf.map_or(f64::NAN, |s| s.distance_mm));
        let raw_near = self.target_under_gaze(gm, radius);
        self.gaze_target.clone_from(&raw_near);
        self.near_buf.push_back(raw_near);
        if self.near_buf.len() > NEAR_FILTER_SAMPLES {
            self.near_buf.pop_front();
        }
        // First seen wins a tie, oldest first.
        let mut counts: Vec<(&String, usize)> = Vec::new();
        for label in self.near_buf.iter().flatten() {
            match counts.iter_mut().find(|(l, _)| *l == label) {
                Some((_, c)) => *c += 1,
                None => counts.push((label, 1)),
            }
        }
        let mut near: Option<String> = None;
        let mut best_count = 0;
        for (label, count) in counts {
            if count > best_count {
                near = Some(label.clone());
                best_count = count;
            }
        }
        if best_count < self.near_buf.len().div_ceil(2) {
            near = None;
        }

        if !self.nodding {
            match (&near, &self.near_since) {
                (Some(n), Some((label, t))) if label == n => {
                    if now - t >= POINT_DWELL_MS && !self.seen.contains(n) {
                        self.seen.push(n.clone());
                    }
                }
                _ => self.near_since = near.map(|n| (n, now)),
            }
            return;
        }

        let rvec = surf.filter(|s| s.pose_valid).and_then(|s| s.rvec);
        let Some(rvec) = rvec else {
            let since = *self.pose_lost_since.get_or_insert(now);
            if self.r0.is_some() && now - since >= POSE_LOST_GRACE_MS {
                self.say(NodHint::View, now);
            }
            return;
        };
        self.pose_lost_since = None;
        let r = rodrigues(rvec);
        let r0 = *self.r0.get_or_insert(r);
        let (yaw, pitch) = head_yaw_pitch(&r0, &r);
        let eyes = self.hold.is_some() && near == self.hold;
        let s = Sample { t: now, yaw, pitch, ok: true, eyes };
        self.samples.push_back(s);
        self.samples.retain(|x| now - x.t < SAMPLE_WINDOW_MS);

        for axis in [Axis::Yaw, Axis::Pitch] {
            let swing = match axis {
                Axis::Yaw => self.yaw.push(s),
                Axis::Pitch => self.pitch.push(s),
            };
            let Some((from, to)) = swing else { continue };
            let other = if axis == Axis::Yaw { Axis::Pitch } else { Axis::Yaw };
            let amp = (axis.of(&to) - axis.of(&from)).abs();
            let off = (other.of(&to) - other.of(&from)).abs();
            if amp < SMALL_SWING_DEG || off > amp {
                continue; // not this direction
            }
            let dt = (to.t - from.t) / 1000.0;
            let in_swing: Vec<&Sample> = self.samples.iter().filter(|x| x.t >= from.t && x.t <= to.t).collect();
            let share = |f: fn(&Sample) -> bool| {
                if in_swing.is_empty() {
                    0.0
                } else {
                    in_swing.iter().filter(|x| f(x)).count() as f64 / in_swing.len() as f64
                }
            };
            let pose_share = share(|x| x.ok);
            let eyes_share = share(|x| x.eyes);
            let mut peak: f64 = 0.0;
            for w in in_swing.windows(2) {
                let h = (w[1].t - w[0].t) / 1000.0;
                if h > 0.0 {
                    peak = peak.max((axis.of(w[1]) - axis.of(w[0])).abs() / h);
                }
            }
            if dt < MIN_SWING_S || peak > MAX_SPEED_DEG_S {
                self.say(NodHint::Slower, now);
            } else if amp < MIN_SWING_DEG {
                self.say(NodHint::Bigger, now);
            } else if amp > MAX_SWING_DEG {
                self.say(NodHint::Smaller, now);
            } else if pose_share < MIN_POSE_SHARE {
                self.say(NodHint::View, now);
            } else if eyes_share < MIN_POSE_SHARE {
                self.say(NodHint::Eyes, now);
            } else {
                match axis {
                    Axis::Yaw => self.yaw.halves += 1,
                    Axis::Pitch => self.pitch.halves += 1,
                }
            }
        }
        if self.hold.is_some() && !eyes {
            self.say(NodHint::Eyes, now);
        }
    }

    fn say(&mut self, h: NodHint, now: f64) {
        if self.hint.is_some_and(|(_, until)| until > now) {
            return; // one hint at a time
        }
        self.hint = Some((h, now + HINT_HOLD_MS));
    }

    /// Progress at `now` ms since the episode started.
    #[must_use]
    pub fn snapshot(&self, now: f64) -> EpisodeProgress {
        let n = self.targets.len();
        let cap_s = 2.0 * INFERRED_S_PER_TARGET * n as f64;
        let nod_due_in_s = (cap_s - now / 1000.0).max(0.0);
        let all_seen = n > 0 && self.seen.len() >= n;
        EpisodeProgress {
            episode_id: self.episode_id.clone(),
            device_id: self.device_id,
            points_seen: self.seen.clone(),
            shakes: (self.yaw.halves / 2).min(NODS_PER_DIRECTION),
            nods: (self.pitch.halves / 2).min(NODS_PER_DIRECTION),
            per_direction: NODS_PER_DIRECTION,
            hint: self.hint.filter(|&(_, until)| until > now).map(|(h, _)| h),
            hold_target: self.hold.clone(),
            gaze_target: self.gaze_target.clone(),
            nod_due: self.nodding || all_seen || nod_due_in_s <= 0.0,
            nod_due_in_s: if self.nodding || all_seen { 0.0 } else { nod_due_in_s },
        }
    }
}

/// The 30 Hz `device:live_state` event of `device_id`: its live state, and its episode's progress after pushing that state when one is in flight. One function for the device task's emit tick and tests.
pub(crate) fn live_state_event(
    device_id: u32,
    live_state: &parking_lot::Mutex<DeviceLiveState>,
    slots: &EpisodeProgressSlots,
    now: Instant,
) -> AppEvent {
    let state = live_state.lock().clone();
    let episode = slots.lock().get_mut(&device_id).map(|t| {
        let ms = t.ms_at(now);
        t.push(ms, &state);
        Box::new(t.snapshot(ms))
    });
    AppEvent::LiveState { device_id, state: Box::new(state), episode }
}
