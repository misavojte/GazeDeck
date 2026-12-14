//! `MotionCarry`: carries a held anchor forward by the rotation the **image** reported while the pose stream was down.
//!
//! Why: zero-order hold costs `|ω|·Δt` (p95 1.84°, 7.8° at 80–160 °/s);
//! extrapolating accepted-pose velocity measures worse. Tags die at ~21 °/s, so poses
//! before a gap predate the motion that caused it. Pixels still see it:
//! `vision::ImageMotionEstimator` (phase correlation at the image centre) needs
//! structure, not a decodable tag, and every `SceneRegistration` carries it.
//! Measured, predicted vs measured pose at the end of a gap, p50: 200-400 ms
//! hold 18.98° vs carried **5.01°**; 400 ms+ 24.96° vs **5.39°**.
//!
//! Model: flow `(du, dv)` at the principal point is rotation `a = dv/f`, `b = -du/f`;
//! roll is taken as zero (unobservable there). Increments are composed, not summed;
//! pose transforms as `R' = Cᵀ R`, `t' = Cᵀ t`.
//!
//! Gate: budget is the swept **path length** (`motion_budget_deg`), not net rotation
//! (cancels on an excursion out and back while error accumulated).
//!
//! Cost: O(1) per sample, allocation-free: composed once per frame in
//! [`MotionCarry::push`]; [`MotionCarry::between`] is two binary searches and one 3×3 multiply.

use nalgebra::{Matrix3, Vector3};

use crate::clock::DeviceTime;
use crate::vision::image_motion::MAX_MOTION_INTERVAL_S;

/// ~2 s at 30 Hz: longer than any budget worth spending.
const MOTION_RING_LEN: usize = 64;

#[derive(Clone, Copy)]
struct MotionEntry {
    device_ts: DeviceTime,
    /// Rotation from the ring's origin.
    cum: Matrix3<f64>,
    /// Path length from the ring's origin, radians.
    path: f64,
}

impl MotionEntry {
    const ZERO: Self =
        Self { device_ts: DeviceTime(0.0), cum: Matrix3::new(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0), path: 0.0 };
}

pub(super) struct MotionCarry {
    buf: [MotionEntry; MOTION_RING_LEN],
    len: usize,
    /// Focal length, pixels.
    f: f64,
}

impl MotionCarry {
    pub(super) fn new(f: f64) -> Self {
        Self { buf: [MotionEntry::ZERO; MOTION_RING_LEN], len: 0, f }
    }

    /// Once per registration, pose or not. `motion` `None` (estimator reset) or a step
    /// over `MAX_MOTION_INTERVAL_S` is a **break**, not zero rotation: the ring
    /// restarts, an earlier anchor falls back on the age gate.
    pub(super) fn push(&mut self, device_ts: DeviceTime, motion: Option<(f64, f64)>) {
        if !self.f.is_finite() || self.f.abs() < 1.0 {
            return;
        }
        // Out-of-order or duplicate frames (every surface after the first) would corrupt the integral.
        let last = self.last().copied();
        if let Some(last) = last {
            if device_ts.0 <= last.device_ts.0 {
                return;
            }
        }
        let step = motion.filter(|(dx, dy)| dx.is_finite() && dy.is_finite()).zip(last).filter(
            |(_, last)| device_ts.0 - last.device_ts.0 <= MAX_MOTION_INTERVAL_S,
        );
        let Some(((dx, dy), last)) = step else {
            self.buf[0] = MotionEntry { device_ts, ..MotionEntry::ZERO };
            self.len = 1;
            return;
        };
        let w = Vector3::new(dy / self.f, -dx / self.f, 0.0);
        let entry =
            MotionEntry { device_ts, cum: last.cum * exp_so3(&w), path: last.path + w.norm() };
        if self.len == MOTION_RING_LEN {
            self.buf.rotate_left(1);
            self.buf[MOTION_RING_LEN - 1] = entry;
        } else {
            self.buf[self.len] = entry;
            self.len += 1;
        }
    }

    fn slice(&self) -> &[MotionEntry] {
        &self.buf[..self.len]
    }

    fn last(&self) -> Option<&MotionEntry> {
        self.slice().last()
    }

    fn at(&self, ts: DeviceTime) -> Option<&MotionEntry> {
        let s = self.slice();
        let idx = s.partition_point(|e| e.device_ts.0 <= ts.0);
        (idx > 0).then(|| &s[idx - 1])
    }

    /// Rotation `from` to `to`, path length, and the newest frame stamp reached; `None`
    /// when the ring does not span the interval (age gate, never accept). Only frames
    /// strictly after `from` count. The path is frozen past the newest frame: the
    /// caller bounds that tail as a hold.
    pub(super) fn between(&self, from: DeviceTime, to: DeviceTime) -> Option<(Matrix3<f64>, f64, DeviceTime)> {
        if to.0 <= from.0 {
            return None;
        }
        let a = self.at(from)?;
        let b = self.at(to)?;
        if b.device_ts.0 <= a.device_ts.0 {
            return None;
        }
        Some((a.cum.transpose() * b.cum, b.path - a.path, b.device_ts))
    }
}

fn exp_so3(w: &Vector3<f64>) -> Matrix3<f64> {
    let th = w.norm();
    if th < 1e-12 {
        return Matrix3::identity();
    }
    let k = w / th;
    let kx = Matrix3::new(0.0, -k[2], k[1], k[2], 0.0, -k[0], -k[1], k[0], 0.0);
    Matrix3::identity() + kx * th.sin() + kx * kx * (1.0 - th.cos())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three equal increments give three times the angle and path.
    #[test]
    fn it_composes_per_frame_increments() {
        let f = 900.0;
        let mut c = MotionCarry::new(f);
        c.push(DeviceTime(0.0), Some((0.0, 0.0)));
        for i in 1..=3 {
            c.push(DeviceTime(f64::from(i) * 0.033), Some((9.0, 0.0)));
        }
        let (r, path, _) = c.between(DeviceTime(0.0), DeviceTime(0.1)).expect("spans");
        let per = (9.0f64 / f).atan();
        assert!((path - 3.0 * (9.0 / f)).abs() < 1e-9, "path {path}");
        let ang = ((r.trace() - 1.0) / 2.0).clamp(-1.0, 1.0).acos();
        assert!((ang - 3.0 * (9.0 / f)).abs() < 1e-6, "angle {ang}, per {per}");
        let (_, tail, _) = c.between(DeviceTime(0.033), DeviceTime(0.1)).expect("spans");
        assert!((tail - 2.0 * (9.0 / f)).abs() < 1e-9, "tail {tail}");
    }

    /// Out and back: net rotation cancels, path length does not.
    #[test]
    fn path_length_counts_an_excursion_that_returns() {
        let mut c = MotionCarry::new(900.0);
        c.push(DeviceTime(0.0), Some((0.0, 0.0)));
        c.push(DeviceTime(0.033), Some((18.0, 0.0)));
        c.push(DeviceTime(0.066), Some((-18.0, 0.0)));
        let (r, path, _) = c.between(DeviceTime(0.0), DeviceTime(0.1)).expect("spans");
        let net = ((r.trace() - 1.0) / 2.0).clamp(-1.0, 1.0).acos();
        assert!(net < 1e-9, "net rotation should cancel, got {net}");
        assert!(path > 0.039, "path length should not, got {path}");
    }

    /// A partial integral would under-gate: uncovered intervals are refused.
    #[test]
    fn an_uncovered_interval_is_refused() {
        let mut c = MotionCarry::new(900.0);
        c.push(DeviceTime(1.0), Some((3.0, 0.0)));
        assert!(c.between(DeviceTime(0.0), DeviceTime(0.5)).is_none());
        assert!(c.between(DeviceTime(2.0), DeviceTime(3.0)).is_none());
    }

    #[test]
    fn out_of_order_frames_are_dropped() {
        let mut c = MotionCarry::new(900.0);
        c.push(DeviceTime(0.066), Some((9.0, 0.0)));
        c.push(DeviceTime(0.033), Some((9.0, 0.0)));
        assert_eq!(c.len, 1);
    }

    /// A break restarts the integral; no anchor is carried across it.
    #[test]
    fn a_stream_break_restarts_the_integral() {
        let mut c = MotionCarry::new(900.0);
        c.push(DeviceTime(0.0), Some((0.0, 0.0)));
        c.push(DeviceTime(0.033), Some((9.0, 0.0)));
        c.push(DeviceTime(0.5), None);
        c.push(DeviceTime(0.533), Some((9.0, 0.0)));
        assert!(c.between(DeviceTime(0.0), DeviceTime(0.6)).is_none(), "carried across the break");
        let (_, path, _) = c.between(DeviceTime(0.5), DeviceTime(0.6)).expect("spans after");
        assert!((path - 9.0 / 900.0).abs() < 1e-9, "path {path}");
    }

    /// Pins axis signs and `f`: the anchor's principal-point ray, through `p' = Cᵀ p`, lands where the image flow says.
    #[test]
    fn the_carried_rotation_moves_the_centre_point_by_the_measured_flow() {
        let f = 900.0;
        for (du, dv) in [(9.0, 0.0), (-9.0, 0.0), (0.0, 6.0), (0.0, -6.0), (9.0, -6.0)] {
            let mut c = MotionCarry::new(f);
            c.push(DeviceTime(0.0), Some((0.0, 0.0)));
            c.push(DeviceTime(0.033), Some((du, dv)));
            let (r, _, _) = c.between(DeviceTime(0.0), DeviceTime(0.05)).expect("spans");
            assert!((r.transpose() * r - Matrix3::identity()).norm() < 1e-12 && (r.determinant() - 1.0).abs() < 1e-12);
            let p = r.transpose() * Vector3::new(0.0, 0.0, 1.0);
            let (u, v) = (f * p[0] / p[2], f * p[1] / p[2]);
            assert!((u - du).abs() < 0.05 && (v - dv).abs() < 0.05, "({du}, {dv}) -> ({u:.3}, {v:.3})");
        }
    }

    #[test]
    fn a_non_finite_step_or_focal_length_carries_nothing() {
        for motion in [(f64::NAN, 0.0), (0.0, f64::NAN)] {
            let mut c = MotionCarry::new(900.0);
            c.push(DeviceTime(0.0), Some((0.0, 0.0)));
            c.push(DeviceTime(0.033), Some(motion));
            assert!(c.between(DeviceTime(0.0), DeviceTime(0.05)).is_none(), "{motion:?}");
        }
        for f in [f64::NAN, 0.5] {
            let mut c = MotionCarry::new(f);
            c.push(DeviceTime(0.0), Some((0.0, 0.0)));
            assert_eq!(c.len, 0, "f = {f}");
        }
    }

    /// A correlation across a freeze can alias: break.
    #[test]
    fn a_step_across_a_freeze_is_a_break() {
        let mut c = MotionCarry::new(900.0);
        c.push(DeviceTime(0.0), Some((0.0, 0.0)));
        c.push(DeviceTime(0.4), Some((200.0, 0.0)));
        assert!(c.between(DeviceTime(0.0), DeviceTime(0.5)).is_none());
        assert_eq!(c.len, 1);
    }
}
