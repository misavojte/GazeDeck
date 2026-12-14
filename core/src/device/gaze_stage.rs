//! The gaze stage: every tracker's common tail, one implementation. A tracker hands back a [`RawGaze`]; everything after is the engine's, in an order a vendor cannot get wrong:
//!
//! 1. normalised coordinates come from the **raw, distorted** pixel;
//! 2. the emitted pixel is **undistorted** through the device calibration;
//! 3. device timestamp, source sequence and `host_ingress` come from the packet, not the parser;
//! 4. a refusal is counted by reason into the footer, and the vendor's remedy is told to this device's operator once (latch per device, not process-global).

use std::sync::Arc;

use crate::device::{DeviceTelemetry, GazeRefusal, GazeSender, TrackerPacket};
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::camera::CalibrationData;
use crate::device::{EyeState, GazeSample};
use crate::camera::lens::undistort_point;
use crate::camera::pixel::{RawPx, UndistortedPx};

/// One gaze sample as a tracker's parser produced it: vendor units resolved, no timestamp, sequence or ingress instant (only the engine supplies them). One constructor per vendor unit (Neon pixels, G3 normalised); neither round-trips through the other.
#[derive(Debug, Clone, Copy)]
pub struct RawGaze {
    /// Raw, still-distorted pixel in scene-camera space, origin top-left.
    pub x_px: f64,
    pub y_px: f64,
    /// The same point as a fraction of the frame, from the *raw* pixel (what the live overlay draws against the video).
    pub x_norm: f64,
    pub y_norm: f64,
    /// A gaze estimate is available for projection: one meaning for every tracker, each driver maps its own signal onto it.
    ///
    /// Known limitation, blinks: trackers differ during a lid closure and GazeDeck does not equalise them.
    /// - Neon: `valid` is wear detection (the `worn` byte), no blink firing; in 54 local sessions invalid rows appear only with glasses off. Eyelid aperture (89 and 105 B payloads, "Compute eye state") and pupil diameter (65 B and longer; G3 eye objects) are recorded ([`Self::eye`]), never gate `valid`. Blink events are end-stamped on a separate `eye_events` stream GazeDeck does not open.
    /// - G3: a blink is no `gaze2d`, so it reads invalid.
    ///
    /// A consumer needing blink-robust contingency uses a dwell threshold longer than a blink.
    pub valid: bool,
    /// Eyelid aperture and pupil diameter per eye ([`EyeState`]); recorded only.
    pub eye: EyeState,
}

impl RawGaze {
    /// For a tracker that reports scene-camera pixels (Pupil Neon).
    #[must_use]
    pub fn from_pixels(x_px: f64, y_px: f64, valid: bool, frame_w: u32, frame_h: u32) -> Self {
        Self {
            x_px,
            y_px,
            x_norm: x_px / f64::from(frame_w),
            y_norm: y_px / f64::from(frame_h),
            valid,
            eye: EyeState::default(),
        }
    }

    /// For a tracker that reports normalised scene coordinates (Tobii G3).
    #[must_use]
    pub fn from_normalised(x: f64, y: f64, valid: bool, frame_w: u32, frame_h: u32) -> Self {
        Self {
            x_px: x * f64::from(frame_w),
            y_px: y * f64::from(frame_h),
            x_norm: x,
            y_norm: y,
            valid,
            eye: EyeState::default(),
        }
    }
}

/// Told to the operator once per device when the gaze queue first overflows (channel 2); magnitude is `integrity.gaze_queue_drops`, positions are the `source_seq` gaps.
pub(crate) const GAZE_QUEUE_OVERFLOW_ADVICE: &str =
    "Gaze queue overflowed; the pipeline is not draining this tracker's gaze as fast as it \
     arrives, so the oldest queued samples are being dropped. The total is recorded in the \
     session footer (integrity.gaze_queue_drops) and the recording is marked incomplete. \
     This is host load: close what else is running, or use a profile with cheaper detection.";

pub(crate) struct GazeStage {
    dev_id: u32,
    calibration: CalibrationData,
    tx: GazeSender,
    telemetry: Arc<DeviceTelemetry>,
    log: DeviceLogFn,
    /// Vendor remedy for a refusal reason, if any. Consulted only on the refusal branch.
    advice: fn(GazeRefusal) -> Option<&'static str>,
    /// One-shot latch per reason, per device.
    advised_variant: bool,
    advised_unusable: bool,
    advised_overflow: bool,
    /// DEBUG sample dump every N accepted samples, or never; a knob because a device-log line is operator-facing. Becomes a `TrackerSpec` field.
    diag_every: Option<u64>,
    /// A payload length that selects the wire variant (`TrackerSpec::gaze_variant_by_len`) is noted per packet for the footer's `gaze_payload_bytes`.
    variant_by_len: bool,
    /// Vendor advice for an accepted payload length; called on a length change, result cached in `last_advice`, told while the device latch is armed ([`DeviceTelemetry::claim_gaze_payload_advice`]).
    payload_advice: fn(usize) -> Option<&'static str>,
    /// Length of the last accepted packet, `0` = none yet.
    last_len: usize,
    /// `payload_advice` of `last_len`, told while the device latch is armed (activation, each recording start).
    last_advice: Option<&'static str>,
    seq: u64,
}

impl GazeStage {
    pub(crate) fn new(
        dev_id: u32,
        calibration: CalibrationData,
        tx: GazeSender,
        telemetry: Arc<DeviceTelemetry>,
        log: DeviceLogFn,
        advice: fn(GazeRefusal) -> Option<&'static str>,
        diag_every: Option<u64>,
    ) -> Self {
        Self {
            dev_id,
            calibration,
            tx,
            telemetry,
            log,
            advice,
            advised_variant: false,
            advised_unusable: false,
            advised_overflow: false,
            diag_every,
            variant_by_len: false,
            payload_advice: |_| None,
            last_len: 0,
            last_advice: None,
            seq: 0,
        }
    }

    /// Note each packet's payload length for the footer and tell `advice` for an accepted length, ERROR so the GUI keeps it (a 4 s WARN is missed while fitting a headset); off unless the tracker's length selects the wire variant. Each stream attempt builds a stage; the advice latch outlives them on the device.
    pub(crate) fn noting_payload_len(mut self, on: bool, advice: fn(usize) -> Option<&'static str>) -> Self {
        self.variant_by_len = on;
        self.payload_advice = advice;
        self
    }

    pub(crate) fn handle(
        &mut self,
        pkt: &TrackerPacket,
        parsed: Result<RawGaze, GazeRefusal>,
    ) {
        // Refused packets too (a 17 B stream is a variant seen): one branch on a per-tracker constant.
        if self.variant_by_len {
            let len = pkt.payload.len();
            self.telemetry.note_gaze_payload_len(len);
            // Accepted only: a refused NaN 9 B packet must not spend the check a later good 9 B one needs.
            if parsed.is_ok() {
                if len != self.last_len {
                    self.last_len = len;
                    // Unconditional: a no-advice length must clear a stale one.
                    self.last_advice = (self.payload_advice)(len);
                }
                // Per packet, not per change: a recording start re-arms the latch on an unchanged stream.
                if let Some(advice) = self.last_advice {
                    if self.telemetry.claim_gaze_payload_advice() {
                        emit_device_log(&self.log, self.dev_id, "ERROR", advice);
                    }
                }
            }
        }
        match parsed {
            Ok(raw) => self.accept(pkt, raw),
            Err(reason) => self.refuse(reason),
        }
    }

    /// The socket reader shed at least one packet of this gaze-only stream before the next: skip a sequence number so the loss reads as a host-side `source_seq` gap, not a `device_ts` gap with contiguous numbers. Magnitude: `integrity.pump_shed_packets`. Shed branch only.
    pub(crate) fn note_shed(&mut self) {
        self.seq += 1;
    }

    fn accept(&mut self, pkt: &TrackerPacket, raw: RawGaze) {
        // Undistort after taking the normalised pair from the raw pixel: swapped, `raw_*_norm` would be a fraction of a coordinate the frame never contained.
        let (corrected, lens_refused) = self.undistorted(RawPx::new(raw.x_px, raw.y_px));

        let gaze = GazeSample {
            device_id_numeric: self.dev_id,
            timestamp: pkt.device_ts,
            x: corrected.x,
            y: corrected.y,
            lens_refused,
            valid: Some(raw.valid),
            source_seq: Some(self.seq),
            raw_x_norm: raw.x_norm,
            raw_y_norm: raw.y_norm,
            eye: raw.eye,
            host_ingress: Some(pkt.host_ingress),
        };
        if let Some(every) = self.diag_every {
            if self.seq.is_multiple_of(every) {
                emit_device_log(
                    &self.log,
                    self.dev_id,
                    "DEBUG",
                    &format!(
                        "gaze ts={:.6} norm=({:.4},{:.4}) valid={:?}",
                        gaze.timestamp, gaze.raw_x_norm, gaze.raw_y_norm, gaze.valid
                    ),
                );
            }
        }
        self.seq += 1;
        // Bounded, oldest-evicting: when the consumer is behind the sample worth least is the one that waited longest, never the newest. A small mpsc `try_send` would refuse the incoming sample silently (21 % of samples, footer `complete: true`). The sequence is already assigned, so the `source_seq` gap marks where; the counter says how many.
        if self.tx.push(gaze).is_some() {
            self.telemetry.note_gaze_queue_drop();
            if !self.advised_overflow {
                self.advised_overflow = true;
                emit_device_log(&self.log, self.dev_id, "WARN", GAZE_QUEUE_OVERFLOW_ADVICE);
            }
        }
    }

    /// Replace a raw pixel with its undistorted one; a non-finite result keeps the raw coordinate (flagged) rather than dropping the sample.
    fn undistorted(&self, raw: RawPx) -> (UndistortedPx, bool) {
        let corrected = undistort_point(
            raw,
            &self.calibration.camera_matrix,
            &self.calibration.distortion_coefficients,
            &self.calibration.distortion_model,
        );
        if corrected.is_finite() {
            (corrected, false)
        } else {
            // Degradation, not a dropped sample: the only place a raw pixel may stand in for a corrected one, and only after the lens model failed.
            (UndistortedPx::new(raw.x, raw.y), true)
        }
    }

    fn refuse(&mut self, reason: GazeRefusal) {
        // Counted because `gazes: 0` alone cannot tell a firmware variant from a corrupt stream from an unworn headset.
        self.telemetry.note_gaze_refusal(reason);

        let latched = match reason {
            GazeRefusal::UnsupportedVariant => &mut self.advised_variant,
            GazeRefusal::Unusable => &mut self.advised_unusable,
        };
        if *latched {
            return;
        }
        if let Some(advice) = (self.advice)(reason) {
            *latched = true;
            emit_device_log(&self.log, self.dev_id, "ERROR", advice);
        }
    }
}

#[cfg(test)]
#[path = "gaze_stage_tests.rs"]
mod tests;
