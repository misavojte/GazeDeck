//! `GazeSampleMm`, `capture_to_samples`, `LossCounts`: the recorded episode as classifier input, with loss accounting.

use super::*;

/// One gaze sample projected to surface mm, NaN-tolerant, with its pose alongside.
///
/// `lost` iff the pipeline failed to project (`x_mm.is_none()`), the wearer was not wearing the tracker (`valid == Some(false)`) or raw gaze was NaN. Then mm and distance are NaN and the pose fields are zeroed sentinels. The pose rides on every sample so the matcher can do gV-style per-sample 3D `angle_between` without rejoining the pose stream.
#[derive(Clone, Copy, Debug)]
pub struct GazeSampleMm {
    pub device_ts: DeviceTime,
    pub x_mm: f64,
    pub y_mm: f64,
    pub distance_mm: f64,
    /// Rotation surface→camera of the pose used, row-major. Zero when `lost`.
    pub r_obj_to_cam: [f64; 9],
    /// Translation surface→camera, mm. Zeroed when `lost`.
    pub t_obj_to_cam: [f64; 3],
    pub lost: bool,
    /// The surface `x_mm`/`y_mm` are on. Meaningless when `lost`.
    pub surface: u8,
}

impl GazeSampleMm {
    /// Surface point `(x_mm, y_mm)` in this sample's camera frame, mm: `R·(x, y, 0) + t`.
    #[must_use]
    pub fn camera_point(&self, x_mm: f64, y_mm: f64) -> nalgebra::Vector3<f64> {
        let (r, t) = (&self.r_obj_to_cam, &self.t_obj_to_cam);
        nalgebra::Vector3::new(
            r[0] * x_mm + r[1] * y_mm + t[0],
            r[3] * x_mm + r[4] * y_mm + t[1],
            r[6] * x_mm + r[7] * y_mm + t[2],
        )
    }

    /// Visual angle in degrees between surface points `a` and `b` (mm), from the camera centre under this sample's pose: the angle every degree threshold is compared in (no single distance converts degrees to mm on a tilted plane). NaN, never 0, when the sample is lost, its pose is not a rotation (first two columns must be orthonormal), an input is not finite, or a point is not in front of the camera: a gate it would decide is not met and a metric skips it.
    #[must_use]
    pub fn angle_deg(&self, a: (f64, f64), b: (f64, f64)) -> f64 {
        let r = &self.r_obj_to_cam;
        let unit = |x: f64, y: f64, z: f64| ((x * x + y * y + z * z).sqrt() - 1.0).abs() < 1e-6;
        let orthogonal = (r[0] * r[1] + r[3] * r[4] + r[6] * r[7]).abs() < 1e-6;
        if self.lost || !unit(r[0], r[3], r[6]) || !unit(r[1], r[4], r[7]) || !orthogonal {
            return f64::NAN;
        }
        let (pa, pb) = (self.camera_point(a.0, a.1), self.camera_point(b.0, b.1));
        let in_front = pa.z > 0.0 && pb.z > 0.0;
        if !in_front || !pa.iter().chain(pb.iter()).all(|v| v.is_finite()) {
            return f64::NAN;
        }
        angle_between(&pa, &pb).to_degrees()
    }
}

/// Angle in radians between two 3D vectors. NaN when either is zero: unknown, which medians skip, never 0.
pub(crate) fn angle_between(v1: &nalgebra::Vector3<f64>, v2: &nalgebra::Vector3<f64>) -> f64 {
    let cos_theta = (v1.dot(v2) / (v1.norm() * v2.norm())).clamp(-1.0, 1.0);
    cos_theta.acos()
}

/// Per-cause lost-sample counts, exclusive, priority tracker, freshness, registration (`evidence::DeviceWriter::emit_gaze`).
#[derive(Debug, Default, Clone, Copy)]
pub struct LossCounts {
    pub(super) tracker: u64,
    pub(super) freshness: u64,
    pub(super) registration: u64,
}

/// Capture (`GazeRow` + `PoseRow`) → classifier input. The pose stream is the source of truth for `distance_mm`, `rvec`, `tvec`: each gaze resolves to its pose by `(GazeRow.surface, GazeRow.used_pose_device_ts) == (PoseRow.surface, PoseRow.device_ts)`, rotation via Rodrigues.
///
/// **Missing FK**: a gaze whose `used_pose_device_ts` is not in the captured pose buffer is `lost`; bounded to < `MAX_POSE_AGE_SECONDS` (50 ms) at the episode start (pose emitted before capture began), < 0.1 % of a 60 s episode worst case.
pub fn capture_to_samples(
    mut gazes: Vec<GazeRow>,
    mut poses: Vec<PoseRow>,
) -> (Vec<GazeSampleMm>, LossCounts) {
    gazes.sort_by(|a, b| {
        a.device_ts
            .partial_cmp(&b.device_ts)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    poses.sort_by(|a, b| {
        a.surface.cmp(&b.surface).then(
            a.device_ts
                .partial_cmp(&b.device_ts)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    let pose_key: Vec<(u8, DeviceTime)> = poses.iter().map(|p| (p.surface, p.device_ts)).collect();

    let mut loss = LossCounts::default();
    let samples = gazes
        .into_iter()
        .map(|g| {
            let tracker_invalid = g.tracker_invalid();

            let surface = g.surface.unwrap_or(0);
            let pose_idx = (!tracker_invalid)
                .then_some(g.used_pose_device_ts)
                .flatten()
                .and_then(|ts| {
                    pose_key
                        .binary_search_by(|&(s, p)| {
                            s.cmp(&surface)
                                .then(p.partial_cmp(&ts).unwrap_or(std::cmp::Ordering::Equal))
                        })
                        .ok()
                });

            let mut lost_sample = |g: &GazeRow| {
                if tracker_invalid {
                    loss.tracker += 1;
                } else if g.dropped_by_freshness {
                    loss.freshness += 1;
                } else {
                    loss.registration += 1;
                }
                GazeSampleMm {
                    device_ts: g.device_ts,
                    x_mm: f64::NAN,
                    y_mm: f64::NAN,
                    distance_mm: f64::NAN,
                    r_obj_to_cam: [0.0; 9],
                    t_obj_to_cam: [0.0; 3],
                    lost: true,
                    surface,
                }
            };

            // Finite here, not by the gaze store's NaN-as-null: a non-finite mm counted as fixated would reach fixation_samples.csv.
            let (Some(idx), Some(x_mm), Some(y_mm)) = (pose_idx, g.x_mm.filter(|v| v.is_finite()), g.y_mm.filter(|v| v.is_finite())) else {
                return lost_sample(&g);
            };

            let pose = &poses[idx];
            // PnP-failed pose rows are not FK targets (projection refuses them); defend anyway.
            let (rvec, tvec) = match (pose.rvec, pose.tvec) {
                (Some(r), Some(t)) => (r, t),
                _ => return lost_sample(&g),
            };
            let r_mat =
                rvec_to_rotation_matrix(&nalgebra::Vector3::new(rvec[0], rvec[1], rvec[2]));
            let r_flat = [
                r_mat[(0, 0)], r_mat[(0, 1)], r_mat[(0, 2)],
                r_mat[(1, 0)], r_mat[(1, 1)], r_mat[(1, 2)],
                r_mat[(2, 0)], r_mat[(2, 1)], r_mat[(2, 2)],
            ];

            let t_vec = nalgebra::Vector3::new(tvec[0], tvec[1], tvec[2]);
            let orthogonal_d = r_mat.column(2).dot(&t_vec).abs();

            GazeSampleMm {
                device_ts: g.device_ts,
                x_mm,
                y_mm,
                distance_mm: if orthogonal_d > 0.0 {
                    orthogonal_d
                } else {
                    pose.distance_mm
                },
                r_obj_to_cam: r_flat,
                t_obj_to_cam: [tvec[0], tvec[1], tvec[2]],
                lost: false,
                surface,
            }
        })
        .collect();
    (samples, loss)
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn sample_loss_pct(samples: &[GazeSampleMm]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let lost = samples.iter().filter(|s| s.lost).count() as f64;
    100.0 * lost / samples.len() as f64
}

/// Minimum pairwise mm distance among targets, `None` with fewer than two; sizes `dist_lim_mm`.
#[must_use]
pub(crate) fn min_inter_target_distance_mm(
    targets: &[ValidationTargetMm],
) -> Option<f64> {
    let mut best = f64::INFINITY;
    for i in 0..targets.len() {
        for j in (i + 1)..targets.len() {
            let dx = targets[i].x_mm - targets[j].x_mm;
            let dy = targets[i].y_mm - targets[j].y_mm;
            let d = (dx * dx + dy * dy).sqrt();
            if d < best {
                best = d;
            }
        }
    }
    if best.is_finite() {
        Some(best)
    } else {
        None
    }
}
