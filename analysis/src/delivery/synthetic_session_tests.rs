//! `SyntheticSession`: a recording directory with every delivery segment planted (A, B, o, o_K, C_fwd, C_back, D1, a Time Echo batch, Sender Reports, poses with their five segments, pongs, a note), for the end-to-end delivery test and the golden (`analysis::golden_tests`).

use std::path::PathBuf;

use super::{noise, write_enveloped, write_zst};
use crate::delivery::*;
use gazedeck_core::clock::DeviceTime;
use gazedeck_core::recording_format::GazeRow;

pub(crate) struct SyntheticSession {
    pub(crate) base: PathBuf,
    pub(crate) n: usize,
    pub(crate) o: f64,
    pub(crate) floor: f64,
    pub(crate) o_k: f64,
    pub(crate) floor_f: f64,
    pub(crate) floor_b: f64,
    pub(crate) planted_a: Vec<f64>,
    pub(crate) planted_b: Vec<f64>,
    pub(crate) planted_c_fwd: Vec<f64>,
    pub(crate) planted_d1: Vec<f64>,
    pub(crate) planted_pose_a: Vec<f64>,
    pub(crate) planted_pose_total: Vec<f64>,
}

impl SyntheticSession {
    /// Write into a fresh temp directory. `anchor` also plants the anchor and no-projection columns on every tenth row in five ways: bracketed, held, carried, refused stale, dropped by freshness (A, B and the echoes unchanged).
    pub(crate) fn write(anchor: bool) -> Self {
        let base = std::env::temp_dir().join(format!("gazedeck-delivery-{}", uuid::Uuid::new_v4()));
        let dev_dir = base.join("devices").join("pupil-neon-1");
        std::fs::create_dir_all(&dev_dir).unwrap();
        std::fs::write(
            base.join("manifest.json"),
            format!(r#"{{"session_id":"synthetic","schema_version":"{v}","devices":[{{"device_id":7,"label":"Pupil Neon 1","directory":"pupil-neon-1"}}]}}"#, v = gazedeck_core::recording_format::FORMAT_VERSION),
        )
        .unwrap();

        let t0 = 1_772_000_000.0;
        let o = 0.0123; // device − host
        let floor = 0.001;
        let o_k = 0.250; // consumer − host
        let (floor_f, floor_b) = (0.0003, 0.0002);
        let n = 4000; // 20 s at 200 Hz

        let mut gazes: Vec<(f64, GazeRow)> = Vec::with_capacity(n);
        let mut echoes: Vec<(f64, ConsumerRow)> = Vec::with_capacity(n + 4);
        let mut planted_a = Vec::with_capacity(n);
        let mut planted_b = Vec::with_capacity(n);
        let mut planted_c_fwd = Vec::with_capacity(n);
        let mut planted_d1 = Vec::with_capacity(n);
        let peer: std::sync::Arc<str> = "127.0.0.1:50000".into();
        for i in 0..n {
            #[allow(clippy::cast_precision_loss)]
            let device_ts = t0 + i as f64 * 0.005;
            let a = 0.030 + noise(i, 4.0, 0.010);
            let b_ms = 0.8 + noise(i, 5.0, 0.4);
            let arrival_h = device_ts - o + a;
            let wall_ts = arrival_h + b_ms / 1000.0;
            planted_a.push(a * 1000.0);
            planted_b.push(b_ms);
            gazes.push((
                wall_ts,
                GazeRow {
                    surface: None,
                    surface_status: None, surface_mm: None, eye_deg: None, metric: None,
                    device_ts: DeviceTime(device_ts),
                    x_px: 0.0,
                    y_px: 0.0,
                    valid: Some(true),
                    source_seq: None,
                    raw_x_norm: 0.5,
                    raw_y_norm: 0.5,
                    eyelid_aperture_mm: None, pupil_diameter_mm: [None, None],
                    used_pose_device_ts: None,
                    interpolated_to_device_ts: None,
                    x_norm: Some(0.5),
                    y_norm: Some(0.5),
                    x_mm: Some(1.0),
                    y_mm: Some(1.0),
                    dropped_by_freshness: false, refusal: None,
                    carried_deg: None,
                    latency_ms: Some(b_ms),
                },
            ));

            let c_fwd = floor_f + noise(i, 6.0, 0.0005);
            let d1 = 0.0015 + noise(i, 7.0, 0.001);
            let c_back = floor_b + noise(i, 8.0, 0.0004);
            let recv_k = (wall_ts + c_fwd + o_k) * 1000.0;
            let done_k = recv_k + d1 * 1000.0;
            let arr_h = done_k / 1000.0 - o_k + c_back;
            planted_c_fwd.push(c_fwd * 1000.0);
            planted_d1.push(d1 * 1000.0);
            echoes.push((
                arr_h,
                ConsumerRow {
                    kind: ConsumerRowKind::Echo,
                    peer: peer.clone(),
                    device_id: Some(7),
                    device_ts: Some(device_ts),
                    recv_ms_k: Some(recv_k),
                    done_ms_k: Some(done_k),
                    rtt_ms: None,
                    raw: None,
                },
            ));
        }
        for k in 0..3 {
            echoes.push((
                t0 + 1.0 + f64::from(k),
                ConsumerRow {
                    kind: ConsumerRowKind::Pong,
                    peer: peer.clone(),
                    device_id: None,
                    device_ts: None,
                    recv_ms_k: None,
                    done_ms_k: None,
                    rtt_ms: Some(0.4 + 0.1 * f64::from(k)),
                    raw: None,
                },
            ));
        }
        echoes.push((
            t0,
            ConsumerRow {
                kind: ConsumerRowKind::Note,
                peer: peer.clone(),
                device_id: None,
                device_ts: None,
                recv_ms_k: None,
                done_ms_k: None,
                rtt_ms: None,
                raw: Some(serde_json::json!({"type": "probe-geometry"})),
            },
        ));
        if anchor {
            plant_anchor(&mut gazes);
        }
        write_enveloped(&dev_dir.join(gazedeck_core::recording_format::GAZES_FILE), &gazes);
        // Poses, 30 Hz for the same 20 s, with their own transit and a five-way host-side split. `wall_ts` is the live receipt stamp; the report must recover transit on the same offset series as gaze.
        let mut poses: Vec<(f64, gazedeck_core::recording_format::PoseRow)> = Vec::with_capacity(600);
        let mut planted_pose_a = Vec::with_capacity(600);
        let mut planted_pose_total = Vec::with_capacity(600);
        for i in 0..600 {
            #[allow(clippy::cast_precision_loss)]
            let device_ts = t0 + i as f64 / 30.0;
            let a_pose = 0.040 + noise(i, 11.0, 0.006);
            let (queue, decode, mailbox, detect, handoff) = (
                0.6 + noise(i, 12.0, 0.3),
                3.1 + noise(i, 13.0, 1.0),
                0.2 + noise(i, 14.0, 0.2),
                8.0 + noise(i, 15.0, 3.0),
                0.3 + noise(i, 16.0, 0.2),
            );
            let total = queue + decode + mailbox + detect + handoff;
            let arrival_h = device_ts - o + a_pose;
            planted_pose_a.push(a_pose * 1000.0);
            planted_pose_total.push(total);
            poses.push((
                arrival_h + total / 1000.0,
                gazedeck_core::recording_format::PoseRow {
                    surface: 0,
                    device_ts: DeviceTime(device_ts),
                    rvec: None,
                    tvec: None,
                    distance_mm: 600.0,
                    detected_tag_ids: vec![0, 1, 2, 3],
                    reproj_err_px: Some(0.4),
                    processing_ms: Some(detect),
                    latency_ms: Some(total),
                    queue_ms: Some(queue),
                    decode_ms: Some(decode),
                    mailbox_ms: Some(mailbox),
                    handoff_ms: Some(handoff),
                    tracked: None,
                    forward_blur: None, fit_tag_count: None, pose_tag_count: Some(4), image_motion_px: None,
                },
            ));
        }
        write_enveloped(&dev_dir.join(gazedeck_core::recording_format::POSES_FILE), &poses);
        write_enveloped(&base.join(CONSUMER_FILE), &echoes);

        // Clock pairs: one Sender Report a second on the gaze media, arriving `floor + jitter` after generation, host time.
        let pairs: Vec<serde_json::Value> = (0..20)
            .map(|i| {
                let device_s = t0 + i as f64;
                let host_s = device_s - o + floor + noise(i as usize, 9.0, 0.002);
                serde_json::json!({"stream": "gaze", "media": 0, "device_s": device_s, "host_s": host_s})
            })
            .collect();
        write_zst(&dev_dir.join(CLOCK_PAIRS_FILE), &pairs);

        // Footer: one Time Echo batch that read the true offset plus 0.3 ms.
        std::fs::write(
            base.join("footer.json"),
            serde_json::to_string(&serde_json::json!({
                "devices": [{"device_id": 7, "time_echo": {"sign": "device_minus_host_ms", "failures": 0,
                    "samples": [{"host_s": t0 + 10.0, "offset_ms_min_rtt": o * 1000.0 + 0.3,
                                 "offset_ms_median": o * 1000.0 + 0.5, "rtt_ms_min": 3.1, "n": 100}]}}]
            }))
            .unwrap(),
        )
        .unwrap();
        Self {
            base, n, o, floor, o_k, floor_f, floor_b, planted_a, planted_b, planted_c_fwd, planted_d1, planted_pose_a,
            planted_pose_total,
        }
    }
}

/// The anchor block's inputs on every tenth row: bracket 33 ms, hold 15 ms, carry 200 ms of 2 deg, stale refusal, lead refusal, tracker-invalid, no-anchor refusal, no projection and no cause.
fn plant_anchor(gazes: &mut [(f64, GazeRow)]) {
    for (i, (_, g)) in gazes.iter_mut().enumerate() {
        let t = g.device_ts.secs();
        let unprojected = |g: &mut GazeRow| {
            g.x_mm = None;
            g.y_mm = None;
            g.x_norm = None;
            g.y_norm = None;
        };
        match i % 10 {
            1 => {
                g.used_pose_device_ts = Some(DeviceTime(t - 0.010));
                g.interpolated_to_device_ts = Some(DeviceTime(t + 0.023));
            }
            2 => g.used_pose_device_ts = Some(DeviceTime(t - 0.015)),
            3 => {
                g.used_pose_device_ts = Some(DeviceTime(t - 0.200));
                g.carried_deg = Some(2.0);
            }
            4 => {
                unprojected(g);
                g.refusal = Some(gazedeck_core::recording_format::GazeRefusalReason::Stale);
            }
            5 => {
                unprojected(g);
                g.dropped_by_freshness = true;
                g.refusal = Some(gazedeck_core::recording_format::GazeRefusalReason::Lead);
            }
            6 => g.valid = Some(false),
            7 => {
                unprojected(g);
                g.refusal = Some(gazedeck_core::recording_format::GazeRefusalReason::NoAnchor);
            }
            8 => unprojected(g),
            _ => {}
        }
    }
}
