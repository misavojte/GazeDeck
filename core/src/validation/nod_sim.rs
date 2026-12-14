//! `NodSim`: a nodding step with a known lag, rendered into recording rows, for tests.
//!
//! Written apart from the estimator it checks ([`crate::projection::TargetLag`] fits camera angles, linearly).
//! The eye sits apart from the scene camera, turns in Fick angles in the head, and the tracker reports it as
//! the scene pixel of a point at an assumed depth, so parallax is in the data. The head nods irregularly
//! about a neck; eyes look away, break off at their limit, blink (rows stay `valid`, as recorded); scene
//! frames drop while the head turns fast (blur, as recorded). Truth: a pose is stamped `lag_s`
//! late against its exposure, so adding `lag_s` to the gaze stamps anchors them right.

use nalgebra::{Matrix3, Rotation3, Vector3};

use crate::projection::SurfacePose;
use crate::recording::{GazeRow, PoseRow};

/// One simulated condition; change fields from [`NodSim::REFERENCE`].
#[derive(Clone, Copy, Debug)]
pub struct NodSim {
    pub lag_s: f64,
    pub seconds: f64,
    pub seed: u64,
    pub gaze_hz: f64,
    pub scene_hz: f64,
    /// Half-swing amplitude and duration ranges, degrees and seconds.
    pub amp_deg: (f64, f64),
    pub swing_s: (f64, f64),
    /// Chance that a half-swing is followed by a still pause of 0.3–1.5 s.
    pub pause_chance: f64,
    /// The shape of each half-swing.
    pub profile: Swing,
    /// VOR gain on the eye's horizontal and vertical Fick angle, and how late
    /// the eye answers the head. A latency is physiology, not the device lag:
    /// it adds to any VOR estimate one for one.
    pub vor_gain: [f64; 2],
    pub vor_latency_s: f64,
    /// The eye's centre in camera coordinates, mm, and the depth at which the
    /// tracker places gaze for the scene pixel.
    pub eye_mm: [f64; 3],
    pub assumed_depth_mm: f64,
    /// The held point's direction off the camera axis at rest, degrees
    /// (19° and 15° as recorded).
    pub rest_offset_deg: (f64, f64),
    /// Viewing distance at rest, and rotation about a neck 100 mm behind and
    /// 80 mm below the camera.
    pub distance_mm: f64,
    pub neck: bool,
    /// A stable calibration error of the reported gaze, (horizontal,
    /// vertical) degrees: the dot sits beside the point the eyes hold.
    pub calib_offset_deg: (f64, f64),
    /// Gaze noise: an AR(1) part with this time constant, and a white part.
    pub noise_deg: f64,
    pub noise_tau_s: f64,
    pub white_deg: f64,
    /// Share of the step spent holding another world point.
    pub look_away: f64,
    /// Mean interval between blinks, s; 0 for none. While the lid is closed
    /// the reported gaze sinks by `blink_shift_deg`, as recorded.
    pub blink_every_s: f64,
    pub blink_shift_deg: f64,
    /// Eye-in-head eccentricity at which the eye gives up the point and
    /// jumps back toward the middle, degrees.
    pub break_off_deg: f64,
    /// Pose noise per frame, exposure-time jitter against the stamp, and the
    /// head speed above which frames start to drop (all gone 80 °/s above it).
    pub pose_rot_deg: f64,
    pub pose_t_mm: f64,
    /// Pose noise growing with head speed (per °/s), and the share of poses with four times the noise (blurred tags solve worse); measured: see [`NodSim::with_real_poses`].
    pub pose_rot_per_deg_s: f64,
    pub pose_t_per_deg_s: f64,
    pub pose_tail: f64,
    pub jitter_s: f64,
    pub blur_from_deg_s: f64,
    pub drop: f64,
}

impl NodSim {
    /// A nodding step as recorded (200 Hz gaze, 30 Hz scene).
    pub const REFERENCE: Self = Self {
        lag_s: 0.034,
        seconds: 10.0,
        seed: 1,
        gaze_hz: 200.0,
        scene_hz: 30.0,
        amp_deg: (6.0, 18.0),
        swing_s: (0.45, 1.1),
        pause_chance: 0.15,
        profile: Swing::MinJerk,
        vor_gain: [0.95, 0.92],
        vor_latency_s: 0.0,
        eye_mm: [-32.0, 18.0, -20.0],
        assumed_depth_mm: 1000.0,
        rest_offset_deg: (-19.0, -15.0),
        distance_mm: 600.0,
        neck: true,
        calib_offset_deg: (0.0, 0.0),
        noise_deg: 0.5,
        noise_tau_s: 0.15,
        white_deg: 0.15,
        look_away: 0.15,
        blink_every_s: 4.0,
        blink_shift_deg: 14.0,
        break_off_deg: 38.0,
        pose_rot_deg: 0.08,
        pose_t_mm: 0.8,
        pose_rot_per_deg_s: 0.0,
        pose_t_per_deg_s: 0.0,
        pose_tail: 0.0,
        jitter_s: 0.002,
        blur_from_deg_s: 90.0,
        drop: 0.02,
    };

    /// A slower tracker: 50 Hz gaze, 25 Hz scene, no eyelid opening.
    pub const LOW_RATE: Self = Self { gaze_hz: 50.0, scene_hz: 25.0, lag_s: -0.070, blink_every_s: 0.0, rest_offset_deg: (0.0, -8.0), ..Self::REFERENCE };
}

#[derive(Clone)]
pub struct NodEpisode {
    pub gazes: Vec<GazeRow>,
    pub poses: Vec<PoseRow>,
    pub camera_matrix: [f64; 9],
    pub surface_mm: (f64, f64),
    pub hold_mm: (f64, f64),
    /// Share of gaze samples with the eyes on the held point.
    pub on_point: f64,
}

pub const SIM_SURFACE: (f64, f64) = (345.0, 188.4);
const FX: f64 = 890.0;
const CX: f64 = 800.0;
const CY: f64 = 600.0;

struct Rng(u64);
impl Rng {
    fn u(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, r: (f64, f64)) -> f64 {
        r.0 + (r.1 - r.0) * self.u()
    }
    fn n(&mut self) -> f64 {
        let (a, b) = (self.u().max(1e-12), self.u());
        (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swing {
    /// Minimum jerk: still at both ends, the acceleration spread over the swing.
    MinJerk,
    /// Half a cosine: back-and-forth sinusoidal nodding, the largest
    /// acceleration at the turnarounds.
    Sine,
    /// Constant speed with a sharp reversal: the head stops and turns back
    /// within `reversal_s` (half at each end of a half-swing). Between two
    /// scene frames it can turn one way and then the other.
    Bounce { reversal_s: f64 },
}

impl Swing {
    fn at(self, x: f64, dur: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Swing::MinJerk => min_jerk(x),
            Swing::Sine => 0.5 * (1.0 - (std::f64::consts::PI * x).cos()),
            Swing::Bounce { reversal_s } => {
                // Trapezoidal speed: ramps of `tau` (as a fraction) at each end.
                let tau = (0.5 * reversal_s / dur).clamp(1e-6, 0.5);
                let v = 1.0 / (1.0 - tau);
                if x < tau {
                    0.5 * v * x * x / tau
                } else if x > 1.0 - tau {
                    1.0 - 0.5 * v * (1.0 - x) * (1.0 - x) / tau
                } else {
                    0.5 * v * tau + v * (x - tau)
                }
            }
        }
    }
}

fn min_jerk(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * x * (10.0 - 15.0 * x + 6.0 * x * x)
}

/// Fick angles of a direction in camera axes (x right, y down, z ahead):
/// horizontal first, then elevation off the horizontal plane.
fn fick(v: &Vector3<f64>) -> (f64, f64) {
    (v.x.atan2(v.z), v.y.atan2(v.x.hypot(v.z)))
}

fn from_fick(h: f64, e: f64) -> Vector3<f64> {
    Vector3::new(e.cos() * h.sin(), e.sin(), e.cos() * h.cos())
}

struct Head {
    /// (start time, from, to, duration, axis 0 yaw / 1 pitch).
    swings: Vec<(f64, f64, f64, f64, usize)>,
    bob: (f64, f64),
    profile: Swing,
}

impl Head {
    fn new(s: &NodSim, rng: &mut Rng) -> Self {
        let mut swings = Vec::new();
        let mut t = 0.3;
        let mut angle = [0.0_f64; 2];
        let mut axis = 0;
        let mut sign = 1.0;
        let mut in_block = 0;
        while t < s.seconds + 1.0 {
            let amp = rng.range(s.amp_deg).to_radians();
            let dur = rng.range(s.swing_s);
            let to = sign * amp;
            swings.push((t, angle[axis], to, dur, axis));
            angle[axis] = to;
            t += dur;
            sign = -sign;
            in_block += 1;
            if rng.u() < s.pause_chance {
                t += rng.range((0.3, 1.5));
            }
            // Three to five half-swings a direction, then the other.
            if in_block >= 3 + (rng.u() * 3.0) as usize {
                swings.push((t, angle[axis], 0.0, 0.4, axis));
                angle[axis] = 0.0;
                t += 0.4;
                axis = 1 - axis;
                in_block = 0;
            }
        }
        Self { swings, bob: (rng.u() * 6.0, rng.u() * 6.0), profile: s.profile }
    }

    fn at(&self, t: f64) -> (f64, f64) {
        let mut a = [0.0_f64; 2];
        for &(t0, from, to, dur, axis) in &self.swings {
            if t >= t0 {
                a[axis] = from + (to - from) * self.profile.at((t - t0) / dur, dur);
            }
        }
        let b = 0.3_f64.to_radians();
        (a[0] + b * (std::f64::consts::TAU * 1.3 * t + self.bob.0).sin(), a[1] + 0.6 * b * (std::f64::consts::TAU * 2.1 * t + self.bob.1).sin())
    }
}

#[derive(Clone, Copy)]
enum Gaze {
    /// Holding a world point, VOR referred to the eye-in-head angles at `since`.
    Hold { point: Vector3<f64>, since: f64, rest: (f64, f64) },
    /// A saccade from eye-in-head angles `from` to the hold that follows.
    Saccade { from: (f64, f64), t0: f64, dur: f64, next: Vector3<f64> },
}

impl NodSim {
    #[must_use]
    pub fn generate(&self) -> NodEpisode {
        let mut rng = Rng(self.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5EED);
        let head = Head::new(self, &mut rng);
        let hold = Vector3::new(SIM_SURFACE.0 / 2.0, SIM_SURFACE.1 / 2.0, 0.0);
        let c0 = Vector3::new(hold.x, hold.y, -self.distance_mm);
        let neck = Vector3::new(0.0, 80.0, -100.0);
        // The camera is mounted so the held point sits at `rest_offset_deg` in its image when the head faces it.
        let mount = Rotation3::from_axis_angle(&Vector3::x_axis(), self.rest_offset_deg.1.to_radians())
            * Rotation3::from_axis_angle(&Vector3::y_axis(), -self.rest_offset_deg.0.to_radians());
        let camera = |t: f64| {
            let (yaw, pitch) = head.at(t);
            let r_head = Rotation3::from_axis_angle(&Vector3::y_axis(), yaw) * Rotation3::from_axis_angle(&Vector3::x_axis(), -pitch);
            let c = if self.neck { (c0 + neck) - r_head * neck } else { c0 };
            (r_head * mount, c)
        };
        let frames: Vec<f64> = (0..).map(|k| -0.4 + f64::from(k) / self.scene_hz).take_while(|&t| t <= self.seconds + 0.4).collect();
        self.render(&camera, &mut rng, &frames, 1000.0, hold, SIM_SURFACE, [FX, 0.0, CX, 0.0, FX, CY, 0.0, 0.0, 1.0], true)
    }

    /// Render the step on a recorded head: `truth` the recorded poses of the surface carrying `hold_mm`, re-emitted at their own stamps (gaps and drops as recorded) with this condition's noise and lag. `seconds` and the drop model are ignored.
    #[must_use]
    pub fn replay(&self, truth: &[SurfacePose], camera_matrix: [f64; 9], surface_mm: (f64, f64), hold_mm: (f64, f64)) -> NodEpisode {
        let mut rng = Rng(self.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5EED);
        let ts: Vec<f64> = truth.iter().map(|p| p.device_ts().secs()).collect();
        let base = ts[0] + 0.4;
        let camera = |t: f64| {
            let t = base + t;
            let k = ts.partition_point(|&p| p <= t).clamp(1, ts.len() - 1);
            let pose = truth[k - 1].interpolate(&truth[k], crate::clock::DeviceTime(t));
            let r_sc = Matrix3::from_row_slice(&pose.r_row_major());
            let r_cw = Rotation3::from_matrix_unchecked(r_sc.transpose());
            (r_cw, -(r_cw * Vector3::from(pose.t_array())))
        };
        let sim = Self { seconds: ts[ts.len() - 1] - 0.4 - base, ..*self };
        let frames: Vec<f64> = ts.iter().map(|t| t - base).collect();
        sim.render(&camera, &mut rng, &frames, base, Vector3::new(hold_mm.0, hold_mm.1, 0.0), surface_mm, camera_matrix, false)
    }

    /// The eyes and the tracker over `camera(t)` (camera-to-world rotation
    /// and centre at true time `base + t`); a pose for each of `frames`.
    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        camera: &dyn Fn(f64) -> (Rotation3<f64>, Vector3<f64>),
        rng: &mut Rng,
        frames: &[f64],
        base: f64,
        hold: Vector3<f64>,
        surface_mm: (f64, f64),
        k: [f64; 9],
        blur_drops: bool,
    ) -> NodEpisode {
        let (fx, cx, fy, cy) = (k[0], k[2], k[4], k[5]);
        // Eye-in-head (camera axes) direction that fixates `p` at `t`.
        let need = |t: f64, p: &Vector3<f64>| {
            let (r, c) = camera(t);
            let eye = c + r * Vector3::from(self.eye_mm);
            fick(&(r.inverse() * (p - eye)).normalize())
        };

        let dt = 1.0 / self.gaze_hz;
        let mut gazes = Vec::new();
        let rng = &mut *rng;
        let mut state = Gaze::Hold { point: hold, since: 0.0, rest: need(0.0, &hold) };
        let mut away_until = f64::NEG_INFINITY;
        let mut next_away = rng.range((0.5, 3.0));
        let mut next_blink = if self.blink_every_s > 0.0 { rng.range((0.5, 2.0 * self.blink_every_s)) } else { f64::INFINITY };
        let mut blink_until = f64::NEG_INFINITY;
        let (mut ar, a) = ([0.0_f64; 2], (-dt / self.noise_tau_s.max(1e-6)).exp());
        let mut on_point = 0usize;
        let mut t = 0.0;
        while t < self.seconds {
            let eye_now = match state {
                Gaze::Hold { point, since, rest } => {
                    let n = need((t - self.vor_latency_s).max(since), &point);
                    (rest.0 + self.vor_gain[0] * (n.0 - rest.0), rest.1 + self.vor_gain[1] * (n.1 - rest.1))
                }
                Gaze::Saccade { from, t0, dur, next } => {
                    let to = need(t, &next);
                    let x = min_jerk((t - t0) / dur);
                    (from.0 + (to.0 - from.0) * x, from.1 + (to.1 - from.1) * x)
                }
            };
            // Main sequence: 2.2 ms per degree plus 21 ms.
            let saccade_to = |p: Vector3<f64>| {
                let to = need(t, &p);
                let amp = (to.0 - eye_now.0).hypot(to.1 - eye_now.1).to_degrees();
                Gaze::Saccade { from: eye_now, t0: t, dur: (0.0022 * amp + 0.021).min(0.1), next: p }
            };
            match state {
                Gaze::Saccade { t0, dur, next, .. } if t >= t0 + dur => {
                    state = Gaze::Hold { point: next, since: t, rest: need(t, &next) };
                }
                Gaze::Hold { point, .. } if point == hold => {
                    let ecc = eye_now.0.hypot(eye_now.1).to_degrees();
                    if ecc > self.break_off_deg {
                        // Give up the point: jump halfway back toward the
                        // head's front and hold what is there.
                        let (r, c) = camera(t);
                        let dir = r * from_fick(0.5 * eye_now.0, 0.5 * eye_now.1);
                        let p = c + dir * self.distance_mm;
                        away_until = t + rng.range((0.3, 0.9));
                        state = saccade_to(p);
                    } else if t >= next_away && self.look_away > 0.0 {
                        let (r, c) = camera(t);
                        let off = from_fick(eye_now.0 + rng.range((-0.5, 0.5)), eye_now.1 + rng.range((-0.3, 0.3)));
                        let p = c + r * off * self.distance_mm * rng.range((0.8, 1.6));
                        let dur = rng.range((0.3, 1.5));
                        away_until = t + dur;
                        next_away = t + dur + dur * (1.0 - self.look_away) / self.look_away * rng.range((0.5, 1.5));
                        state = saccade_to(p);
                    }
                }
                Gaze::Hold { point, .. } if point != hold && t >= away_until => {
                    state = saccade_to(hold);
                }
                _ => {}
            }
            if matches!(state, Gaze::Hold { point, .. } if point == hold) {
                on_point += 1;
            }
            // The tracker's report: the eye's ray to the assumed depth, in the
            // scene image, with noise.
            for x in &mut ar {
                *x = a * *x + (1.0 - a * a).sqrt() * rng.n() * self.noise_deg.to_radians();
            }
            let (mut h, mut e) = (
                eye_now.0 + ar[0] + rng.n() * self.white_deg.to_radians() + self.calib_offset_deg.0.to_radians(),
                eye_now.1 + ar[1] + rng.n() * self.white_deg.to_radians() + self.calib_offset_deg.1.to_radians(),
            );
            let mut lid = 10.5_f32;
            if t >= next_blink {
                blink_until = t + rng.range((0.15, 0.3));
                next_blink = blink_until + rng.range((0.5, 2.0 * self.blink_every_s));
            }
            if t < blink_until {
                lid = 0.4;
                e += self.blink_shift_deg.to_radians();
                h += 0.2 * self.blink_shift_deg.to_radians() * rng.n();
            }
            let v = from_fick(h, e);
            let q = Vector3::from(self.eye_mm) + v * (self.assumed_depth_mm / v.z.max(1e-3));
            let mut row = serde_json::json!({
                "device_ts": base + t, "x_px": fx * q.x / q.z + cx, "y_px": fy * q.y / q.z + cy,
                "valid": true, "raw_x_norm": 0.5, "raw_y_norm": 0.5, "dropped_by_freshness": false,
            });
            if self.blink_every_s > 0.0 {
                row["eyelid_aperture_mm"] = serde_json::json!([lid, lid]);
            }
            gazes.push(serde_json::from_value::<GazeRow>(row).expect("a gaze row"));
            t += dt;
        }

        let mut poses = Vec::new();
        for &nominal in frames {
            let expo = nominal + rng.n() * self.jitter_s;
            let (r, c) = camera(expo);
            let (r2, _) = camera(expo + 0.01);
            let speed = r.angle_to(&r2).to_degrees() / 0.01;
            let p_drop = self.drop + ((speed - self.blur_from_deg_s) / 80.0).clamp(0.0, 0.8);
            if blur_drops && rng.u() < p_drop {
                continue;
            }
            let tail = if rng.u() < self.pose_tail { 4.0 } else { 1.0 };
            let rot_sd = tail * (self.pose_rot_deg + self.pose_rot_per_deg_s * speed);
            let t_sd = tail * (self.pose_t_mm + self.pose_t_per_deg_s * speed);
            let noise = Rotation3::from_scaled_axis(Vector3::new(rng.n(), rng.n(), rng.n()) * rot_sd.to_radians());
            let r_cs = noise * r.inverse();
            let tv = -(r_cs * c) + Vector3::new(rng.n(), rng.n(), rng.n()) * t_sd;
            let rv = r_cs.scaled_axis();
            poses.push(
                serde_json::from_value::<PoseRow>(serde_json::json!({
                    "device_ts": base + nominal + self.lag_s, "rvec": [rv.x, rv.y, rv.z], "tvec": [tv.x, tv.y, tv.z],
                    "distance_mm": self.distance_mm, "surface": 0, "detected_tag_ids": [1, 2, 3, 4], "pose_tag_count": 4, "reproj_err_px": 0.8,
                }))
                .expect("a pose row"),
            );
        }
        NodEpisode {
            on_point: on_point as f64 / gazes.len().max(1) as f64,
            gazes,
            poses,
            camera_matrix: k,
            surface_mm,
            hold_mm: (hold.x, hold.y),
        }
    }
}

#[cfg(test)]
#[path = "nod_sim_tests.rs"]
mod tests;
