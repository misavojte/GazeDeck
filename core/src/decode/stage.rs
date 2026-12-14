//! Shared H.264 to grayscale to AprilTag/PnP decode stage. Every driver feeds scene-camera RTP payloads in here; the pipeline owns the depacketizer, decoder, NAL scratch buffer and decode-error log throttle, and fans out raw NALs (evidence), preview frames (UI) and decoded frames (detection worker).
//!
//! Decoder selection: every pipeline owns openh264 (per NAL). Once SPS and PPS are known it also opens the platform's per-access-unit decoder ([`AuDecoder`]) and decodes through it while it behaves:
//! - macOS: synchronous VideoToolbox (`decode::videotoolbox`), 2-3x faster per P-frame and 3-5x per IDR than openh264, bit-exact, no output delay.
//! - Windows, Linux: libavcodec (`decode::backend::libav`), loaded at run time. Absent: stay on openh264. Windows hardware decode rejected (3-4x slower).
//!
//! One alias (static dispatch, one `Option` test per NAL), one contract: VCL NALs accumulate into an access unit, submitted when the RTP marker closes the frame (RFC 6184 5.1) or, if the marker is lost, when the next frame's first slice arrives; the picture returns in the same call or not at all. The pipeline hands the stream back to openh264 (for the connection or activation) when the decoder withholds a frame for reordering, fails at session level, or gets a markerless stream. The decoder in use goes to the footer (`scene_decoder`, `scene_decoder_detail`).
//!
//! Detection is detached from decode (latest-wins): AprilTag + PnP can exceed the 33 ms interval, and inline it builds a standing queue until the freshness gate rejects every projection (measured: up to 2.75 s). Decode publishes into a single-slot [`watch`] mailbox and a worker takes the newest; skips show as gaps in `SceneRegistration::source_seq`.

use crate::clock::DeviceTime;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};

use crate::decode::{DecoderInitError, SCENE_DECODER_OPENH264, SCENE_DECODER_OPENH264_DETAIL};
use crate::telemetry::DeviceTelemetry;
use crate::logging::{DeviceLogFn, emit_device_log};
use crate::decode::{GrayFrame, RawNal};
use crate::decode::PooledBuffer;

use crate::rtsp::h264::{H264Reassembler, START_CODE};
use crate::camera::CalibrationData;
use crate::surface::SurfaceSet;
use crate::vision::{DetectionConfig, RegistrationSetup};
use crate::vision::SceneRegistration;
use crate::vision::RegistrationStage;
use crate::decode::{extract_gray_into_pool, FramePool};
use super::access_unit::*;
use super::backend::*;
use super::registration_worker::*;

#[path = "stage_tests.rs"]
#[cfg(test)]
mod tests;

/// Operator toast, once per connection, when the raw evidence channel first overflows. Magnitude: `integrity.raw_nal_drops`, position `video_index.gap_before`.
pub(crate) const RAW_NAL_OVERFLOW_ADVICE: &str =
    "Scene video was dropped before it reached the recording: the host is not draining this \
     tracker's video as fast as it arrives. Each splice is flagged in the video index \
     (gap_before), the total is recorded in the session footer (integrity.raw_nal_drops) and \
     the recording is marked incomplete. This is host load: close what else is running.";



pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    /// Row-major, `width x height`, one byte per pixel.
    pub data: Vec<u8>,
}


/// Assemble the registration stage as the live pipeline does, from the profile's `DetectionConfig`. The only supported way to build one for measurement: a bench once diverged (called `disable_tracking`, live did not) and measured +5.65 pp accepted frames that live never had.
///
/// The fallback's two thresholds are projection gates `decode` may not reach (`tests/layering.rs`), so they arrive as `ForwardBlurConfig` defaults, pinned together by a `projection` test.
#[must_use]
pub fn live_registration_stage(
    calibration: &CalibrationData,
    surfaces: SurfaceSet,
    detection: DetectionConfig,
) -> RegistrationStage {
    let fb = crate::vision::FallbackConfig::default();
    let mut stage = RegistrationStage::new(calibration, surfaces, detection);
    // Camera property, set with the intrinsics before any fallback is built (`enable_forward_blur` hands it to the template, which must render the shear the solve undoes).
    stage.set_rolling_shutter(calibration.rolling_shutter_readout_s);
    if fb.forward_blur {
        stage.enable_forward_blur(crate::vision::ForwardBlurConfig::default());
    }
    stage
}

impl GrayImage {
}

pub(crate) struct DecodeStage {
    dev_id: u32,
    reassembler: H264Reassembler,
    decoders: Decoders,
    /// The stream's parameter sets, Annex B framed, as last seen; source for the per-access-unit decoder, re-primes openh264 on fallback.
    sps: Option<bytes::Bytes>,
    pps: Option<bytes::Bytes>,
    /// Device timestamp of the access unit being accumulated; a VCL NAL stamped differently closes it.
    au_ts: DeviceTime,
    /// Access units submitted, by what closed them. Only-next-frame closes mean no RTP marker: retired after [`AU_MARKERLESS_FRAMES`].
    au_marker_closes: u64,
    au_late_closes: u64,
    /// Host-monotonic ingress of the packet being processed: the zero of `queue_ms`.
    cur_ingress: std::time::Instant,
    /// Ingress of the last packet that added a slice NAL; `queue_ms` runs from here when the next frame's first slice closes the unit.
    au_last_ingress: std::time::Instant,
    /// Decoder time charged to the frame being assembled, ms. Reset on every non-frame outcome, or a refused unit's cost leaks into the next.
    pending_decode_ms: f64,
    seq: u64,
    /// Reused across `feed` calls so a packet with no complete NAL (mid-FU-A) allocates nothing.
    nals: Vec<bytes::Bytes>,
    frame_pool: FramePool,
    /// Keyframe gate: while `true`, slice NALs (1-4) are skipped and only an IDR re-opens decoding (a mid-GOP join has no references). Starts `true`; re-arms on decode error or discontinuity.
    awaiting_idr: bool,
    /// NALs skipped by the gate this episode, reported when the IDR arrives.
    skipped_awaiting_idr: u64,
    // One WARN per burst, not per NAL.
    decode_error_count: u64,
    last_decode_error_log: std::time::Instant,
    multi_thread_runtime: bool,
    /// Latest-wins mailbox to the detection worker; dropping it ends the worker's loop.
    detect_tx: watch::Sender<Option<DetectionJob>>,
    raw_tx: mpsc::Sender<RawNal>,
    /// The recording is spliced before the next NAL that fits (raw NAL dropped, or discontinuity via [`Self::note_discontinuity`]): the next survivor carries `gap_before`. Edge-triggered, since a tally says a splice happened, not where; magnitude is `integrity.raw_nal_drops`.
    ///
    /// Starts `true`: a stage is built per connection attempt, so its first NAL is where a reconnect during a recording resumes.
    raw_gap_pending: bool,
    /// One-shot latch for the raw-NAL overflow toast, per connection.
    raw_drop_advised: bool,
    preview_tx: watch::Sender<Option<Arc<GrayFrame>>>,
    log: DeviceLogFn,
    telemetry: Arc<DeviceTelemetry>,
}

impl DecodeStage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dev_id: u32,
        calibration: &CalibrationData,
        registration: RegistrationSetup,
        video_tx: mpsc::Sender<Vec<SceneRegistration>>,
        raw_tx: mpsc::Sender<RawNal>,
        preview_tx: watch::Sender<Option<Arc<GrayFrame>>>,
        log: DeviceLogFn,
        telemetry: Arc<DeviceTelemetry>,
    ) -> Result<Self, DecoderInitError> {
        // A failed decoder construction is the one fatal driver error (`device::DriverError::is_transient` is false): the supervisor stops instead of failing identically every backoff.
        let software = openh264::decoder::Decoder::new()
            .map_err(|e| DecoderInitError(e.to_string()))?;
        telemetry.set_scene_decoder(SCENE_DECODER_OPENH264, SCENE_DECODER_OPENH264_DETAIL);

        let multi_thread_runtime = tokio::runtime::Handle::try_current()
            .map(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
            .unwrap_or(false);

        let (detect_tx, detect_rx) = watch::channel::<Option<DetectionJob>>(None);
        spawn_detection_worker(
            detect_rx,
            live_registration_stage(calibration, registration.surfaces, registration.detection),
            video_tx,
            dev_id,
            multi_thread_runtime,
            log.clone(),
            telemetry.clone(),
        );

        Ok(Self {
            dev_id,
            reassembler: H264Reassembler::new(),
            decoders: Decoders { software, au: None, au_refused: false },
            sps: None,
            pps: None,
            au_ts: DeviceTime(f64::NAN),
            au_marker_closes: 0,
            au_late_closes: 0,
            // Overwritten by the first `feed` before any read; avoids an `Option` test per packet.
            cur_ingress: std::time::Instant::now(),
            au_last_ingress: std::time::Instant::now(),
            pending_decode_ms: 0.0,
            seq: 0,
            nals: Vec::with_capacity(8),
            frame_pool: FramePool::default(),
            awaiting_idr: true,
            skipped_awaiting_idr: 0,
            decode_error_count: 0,
            last_decode_error_log: std::time::Instant::now(),
            multi_thread_runtime,
            detect_tx,
            raw_tx,
            raw_gap_pending: true,
            raw_drop_advised: false,
            preview_tx,
            log,
            telemetry,
        })
    }

    #[cfg(test)]
    pub(crate) fn frames_published(&self) -> u64 {
        self.seq
    }

    /// Prime the decoder with a base64 sprop-parameter-set NAL (SDP). Not fatal on failure: decoders re-sync from an in-stream IDR.
    pub fn prime_with_sprop(&mut self, sprop_b64: &str) {
        use base64::Engine;
        let Ok(nal_bytes) = base64::engine::general_purpose::STANDARD.decode(sprop_b64) else {
            return;
        };
        let Some(&nal_header) = nal_bytes.first() else {
            return;
        };
        let mut framed = bytes::BytesMut::with_capacity(START_CODE.len() + nal_bytes.len());
        framed.extend_from_slice(&START_CODE);
        framed.extend_from_slice(&nal_bytes);
        let with_sc = framed.freeze();
        // No timestamp (SDP parameter sets precede any RTP packet); a full channel would drop the one NAL a recording cannot lose, so flag the splice in-band.
        let sent = self.raw_tx.try_reserve().map(|permit| {
            permit.send(RawNal {
                bytes: with_sc.clone(),
                unix_ts: None,
                gap_before: std::mem::take(&mut self.raw_gap_pending),
            });
        });
        if let Err(e) = sent {
            self.note_raw_refused(&e);
        }
        self.note_parameter_set(nal_header & 0x1F, &with_sc);
        // openh264 is primed whichever decoder runs: as the fallback, waiting for the next in-band SPS would lose a GOP.
        match self.decoders.software.decode(&with_sc) {
            Ok(_) => emit_device_log(
                &self.log,
                self.dev_id,
                "DEBUG",
                &format!("Primed decoder with sprop NAL ({} bytes)", nal_bytes.len()),
            ),
            Err(e) => emit_device_log(
                &self.log,
                self.dev_id,
                "WARN",
                &format!("sprop decode warning: {e}"),
            ),
        }
    }

    /// Upstream lost packets: reset the half-built fragment and drop the accumulating unit (non-IDR frames would decode against missing references until the next keyframe). The recording is spliced too (`gap_before`).
    pub fn note_discontinuity(&mut self) {
        self.reassembler.reset();
        self.awaiting_idr = true;
        self.au_discard();
        self.raw_gap_pending = true;
    }

    /// The raw evidence channel refused a NAL. Full: splice in-band on the next survivor, count it (`integrity.raw_nal_drops`), tell the operator once. Closed: nothing records, nothing to count.
    fn note_raw_refused(&mut self, e: &mpsc::error::TrySendError<()>) {
        self.raw_gap_pending = true;
        if matches!(e, mpsc::error::TrySendError::Full(())) {
            self.telemetry.note_raw_nal_drop();
            if !self.raw_drop_advised {
                self.raw_drop_advised = true;
                emit_device_log(&self.log, self.dev_id, "WARN", RAW_NAL_OVERFLOW_ADVICE);
            }
        }
    }

    /// Feed one RTP payload: depacketize, fan out raw NALs, and with `decode_frames` decode and fan out preview / pose packets. `unix_ts` is device-clock Unix time; `marker` is the RTP marker bit, which closes the access unit (RFC 6184 5.1). `host_ingress` is the host-monotonic instant the pump stamped off the socket: the zero of `queue_ms` and host-side pose latency (`vision::FrameTiming`), never read here.
    ///
    /// `decode_frames == false` is IDR catch-up: packets older than a backlogged keyframe are pure latency, so not decoded, but their NALs still reach the raw fan-out (`video.h264` must hold the complete stream). Reassembly runs either way so a straddling FU-A is joined.
    pub fn feed(
        &mut self,
        payload: &[u8],
        unix_ts: DeviceTime,
        decode_frames: bool,
        marker: bool,
        host_ingress: std::time::Instant,
    ) {
        self.cur_ingress = host_ingress;
        // Reused across packets; `take` avoids borrowing `self` twice.
        let mut nals = std::mem::take(&mut self.nals);
        nals.clear();
        self.reassembler.feed(payload, &mut nals);
        if !decode_frames {
            // A frame whose remaining packets are skipped can never complete; catch-up resumes at an IDR.
            self.au_discard();
        }
        for nal in nals.drain(..) {
            let Some(&nal_header) = nal.get(START_CODE.len()) else {
                continue;
            };
            // Evidence fan-out: reserve first so a full channel costs no refcount round-trip. Raw capture sees every NAL (the gate and `decode_frames` only affect the decoder). A full channel flags the splice in-band on the next survivor. `unix_ts` is the unit's presentation time; all NALs of a frame share it, which is how the evidence writer groups them.
            let sent = self.raw_tx.try_reserve().map(|permit| {
                permit.send(RawNal {
                    bytes: nal.clone(),
                    unix_ts: Some(unix_ts),
                    gap_before: std::mem::take(&mut self.raw_gap_pending),
                });
            });
            if let Err(e) = sent {
                self.note_raw_refused(&e);
            }

            if !decode_frames {
                continue;
            }

            let nal_type = nal_header & 0x1F;
            if matches!(nal_type, NAL_SPS | NAL_PPS) {
                self.note_parameter_set(nal_type, &nal);
            }
            if !gate_allows(nal_type, self.awaiting_idr) {
                self.skipped_awaiting_idr += 1;
                continue;
            }
            if self.awaiting_idr && nal_type == NAL_IDR {
                if self.skipped_awaiting_idr > 0 {
                    emit_device_log(
                        &self.log,
                        self.dev_id,
                        "DEBUG",
                        &format!(
                            "IDR reached, resuming decode ({} NALs skipped while re-syncing)",
                            self.skipped_awaiting_idr
                        ),
                    );
                }
                self.awaiting_idr = false;
                self.skipped_awaiting_idr = 0;
            }
            self.decode_nal(&nal, unix_ts);
        }
        self.nals = nals;
        // Only VCL NALs accumulated, so a marker on a SEI-only packet submits nothing.
        if decode_frames && marker {
            self.au_submit(AuClose::Marker);
        }
    }

    fn decode_nal(&mut self, nal: &[u8], unix_ts: DeviceTime) {
        if self.au_take(nal, unix_ts) {
            return;
        }
        // Only a VCL NAL yields a picture; bracketing SPS/PPS/SEI would charge parameter-set parsing to the next frame and cost two clock reads per NAL.
        let vcl = nal
            .get(START_CODE.len())
            .is_some_and(|h| matches!(h & 0x1F, 1..=5));
        let decoder = &mut self.decoders.software;
        let frame_pool = &self.frame_pool;
        let mut decode_fn = || match decoder.decode(nal) {
            Ok(Some(yuv)) => (Some(extract_gray_into_pool(&yuv, frame_pool)), None),
            Ok(None) => (None, None),
            Err(e) => (None, Some(format!("{e}"))),
        };

        // openh264 blocks for ms per frame: `block_in_place` lets the runtime migrate other tasks away.
        let t0 = vcl.then(std::time::Instant::now);
        let (frame_result, decode_err) = if self.multi_thread_runtime {
            tokio::task::block_in_place(decode_fn)
        } else {
            decode_fn()
        };
        let t1 = vcl.then(std::time::Instant::now);
        if let (Some(a), Some(b)) = (t0, t1) {
            self.pending_decode_ms += (b - a).as_secs_f64() * 1000.0;
        }

        if let Some(err) = decode_err {
            self.on_decode_error(&err);
            // A refused slice's cost belongs to no frame.
            self.pending_decode_ms = 0.0;
        }
        if let Some((gray, fw, fh)) = frame_result {
            let queue_ms = t0.map_or(0.0, |t| {
                t.saturating_duration_since(self.cur_ingress).as_secs_f64() * 1000.0
            });
            let decode_ms = std::mem::take(&mut self.pending_decode_ms);
            let decoded_at = t1.unwrap_or_else(std::time::Instant::now);
            let ingress = self.cur_ingress;
            self.publish_frame(gray, fw, fh, unix_ts, ingress, queue_ms, decode_ms, decoded_at);
        }
    }

    /// A decoder refused slice data: skip to the next keyframe. Same policy for both decoders.
    fn on_decode_error(&mut self, err: &str) {
        self.awaiting_idr = true;
        self.decode_error_count += 1;
        if self.last_decode_error_log.elapsed() >= std::time::Duration::from_secs(1) {
            emit_device_log(
                &self.log,
                self.dev_id,
                "WARN",
                &format!(
                    "H.264 decode error: {err} ({} errors in last burst); re-syncing at next keyframe",
                    self.decode_error_count
                ),
            );
            self.last_decode_error_log = std::time::Instant::now();
            self.decode_error_count = 0;
        }
    }

    /// One pixel buffer shared by refcount between the preview and detection mailboxes: no copies; both latest-wins so no queue builds behind a slow frame.
    #[allow(clippy::too_many_arguments)]
    fn publish_frame(
        &mut self,
        gray: PooledBuffer,
        width: u32,
        height: u32,
        unix_ts: DeviceTime,
        host_ingress: std::time::Instant,
        queue_ms: f64,
        decode_ms: f64,
        decoded_at: std::time::Instant,
    ) {
        let frame = Arc::new(GrayFrame { data: gray, width, height });
        let _ = self.preview_tx.send(Some(frame.clone()));
        let _ = self.detect_tx.send(Some(DetectionJob {
            frame,
            unix_ts,
            seq: self.seq,
            host_ingress,
            decoded_at,
            queue_ms,
            decode_ms,
        }));
        self.seq += 1;
    }


    /// A parameter set arrived: remember it; open the per-access-unit decoder once both are known, reopen if either changes.
    fn note_parameter_set(&mut self, nal_type: u8, nal: &bytes::Bytes) {
        let slot = match nal_type {
            NAL_SPS => &mut self.sps,
            NAL_PPS => &mut self.pps,
            _ => return,
        };
        if slot.as_ref().is_some_and(|prev| prev == nal) {
            return;
        }
        *slot = Some(nal.clone());
        if self.decoders.au.take().is_some() {
            self.awaiting_idr = true;
        }
        self.try_start_au_decoder();
    }

    fn try_start_au_decoder(&mut self) {
        if self.decoders.au.is_some() || self.decoders.au_refused {
            return;
        }
        if self.telemetry.scene_au_decoder_disabled() {
            // An earlier connection on this activation found the stream reordering or markerless: do not rediscover it at the cost of a GOP.
            self.decoders.au_refused = true;
            return;
        }
        let (Some(sps), Some(pps)) = (&self.sps, &self.pps) else {
            return;
        };
        let (Some(sps), Some(pps)) = (sps.get(START_CODE.len()..), pps.get(START_CODE.len()..)) else {
            return;
        };
        match AuDecoder::new(sps, pps, self.frame_pool.clone()) {
            Ok(dec) => {
                let detail = dec.describe();
                self.decoders.au = Some(dec);
                self.au_ts = DeviceTime(f64::NAN);
                self.awaiting_idr = true;
                self.telemetry.set_scene_decoder(AU_DECODER_NAME, &detail);
                emit_device_log(&self.log, self.dev_id, "INFO", &format!("Scene decode: {detail}"));
            }
            Err(e) => {
                self.decoders.au_refused = true;
                emit_device_log(
                    &self.log,
                    self.dev_id,
                    "DEBUG",
                    &format!("{AU_DECODER_NAME} unavailable ({e}); scene decode stays on openh264"),
                );
            }
        }
    }

    /// The per-access-unit path's share of one gated NAL; `true` when consumed here and openh264 must not see it.
    fn au_take(&mut self, nal: &[u8], unix_ts: DeviceTime) -> bool {
        if self.decoders.au.is_none() {
            return false;
        }
        let Some(&header) = nal.get(START_CODE.len()) else {
            return true;
        };
        if !matches!(header & 0x1F, 1..=5) {
            return true;
        }
        // A slice stamped for a new frame while one is open means the marker packet was lost: submit what we have (late, never spliced with the new frame), then start the new one.
        if self.au_ts != unix_ts && self.decoders.au.as_ref().is_some_and(|d| d.pending()) {
            self.au_submit(AuClose::NextFrame);
            if self.au_marker_closes == 0 && self.au_late_closes >= AU_MARKERLESS_FRAMES {
                self.au_fallback(
                    "the stream carries no RTP marker, so every frame would wait for the \
                     next one before it could be decoded; a frame interval of delay",
                    FallbackScope::Activation,
                );
            }
        }
        if let Some(dec) = self.decoders.au.as_mut() {
            dec.push_nal(&nal[START_CODE.len()..]);
            self.au_ts = unix_ts;
            // The unit's clock starts at its last contributing packet, so a frame spread over many datagrams is not charged the sender's pacing.
            self.au_last_ingress = self.cur_ingress;
        }
        // If that submit fell back to openh264, the gate is re-armed and this slice dropped with its GOP (openh264 would refuse it for want of references).
        true
    }

    /// Decode the accumulated access unit, if any. `close` says what ended it; the tally decides whether the stream carries a marker at all (`au_take`) and lands in the footer.
    fn au_submit(&mut self, close: AuClose) {
        if !self.decoders.au.as_ref().is_some_and(|d| d.pending()) {
            return;
        }
        // Queue time is measured from the packet that closed the unit: the fed packet for a marker, but the previous frame's last slice when the next frame's first slice closes it a frame interval later (that late close is the case the segment must show).
        let host_ingress = match close {
            AuClose::Marker => self.cur_ingress,
            AuClose::NextFrame => self.au_last_ingress,
        };
        let t0 = std::time::Instant::now();
        let outcome = {
            let dec = self.decoders.au.as_mut().expect("checked above");
            if self.multi_thread_runtime {
                tokio::task::block_in_place(|| dec.decode_pending())
            } else {
                dec.decode_pending()
            }
        };
        let decoded_at = std::time::Instant::now();
        self.pending_decode_ms += (decoded_at - t0).as_secs_f64() * 1000.0;
        let queue_ms = t0.saturating_duration_since(host_ingress).as_secs_f64() * 1000.0;
        match close {
            AuClose::Marker => self.au_marker_closes += 1,
            AuClose::NextFrame => self.au_late_closes += 1,
        }
        self.telemetry.note_scene_au_close(close == AuClose::Marker);
        match outcome {
            Ok(AuOutcome::Frame(gray, w, h)) => {
                let ts = self.au_ts;
                let decode_ms = std::mem::take(&mut self.pending_decode_ms);
                self.publish_frame(gray, w, h, ts, host_ingress, queue_ms, decode_ms, decoded_at);
            }
            // Every non-frame outcome discards the accumulated cost, or a refused or empty unit is charged to the next frame (false `decode_ms` spike).
            Ok(AuOutcome::NoFrame) => self.pending_decode_ms = 0.0,
            Ok(AuOutcome::Withheld) => {
                self.pending_decode_ms = 0.0;
                self.au_fallback(
                    "the stream needs frame reordering, which would cost a frame interval of \
                     decode delay",
                    FallbackScope::Activation,
                );
            }
            Err(e @ AuError::Data(_)) => {
                self.pending_decode_ms = 0.0;
                self.on_decode_error(&format!("{AU_DECODER_NAME}: {e}"));
            }
            Err(e @ (AuError::Session(_) | AuError::Retired)) => {
                self.pending_decode_ms = 0.0;
                self.au_fallback(&format!("{AU_DECODER_NAME}: {e}"), FallbackScope::Connection);
            }
        }
    }

    fn au_discard(&mut self) {
        if let Some(dec) = self.decoders.au.as_mut() {
            dec.discard_pending();
        }
        self.pending_decode_ms = 0.0;
    }

    /// Hand the stream to openh264 for the connection (or the activation when the stream is the cause). Idempotent: a markerless verdict can land beside a withheld frame and must not count a second fallback.
    fn au_fallback(&mut self, reason: &str, scope: FallbackScope) {
        if self.decoders.au.is_none() && self.decoders.au_refused {
            return;
        }
        self.decoders.au = None;
        self.decoders.au_refused = true;
        self.pending_decode_ms = 0.0;
        if scope == FallbackScope::Activation {
            self.telemetry.disable_scene_au_decoder();
        }
        self.awaiting_idr = true;
        // openh264 may have missed parameter sets the other decoder consumed.
        for ps in [self.sps.clone(), self.pps.clone()].into_iter().flatten() {
            let _ = self.decoders.software.decode(&ps);
        }
        self.telemetry.note_scene_decoder_fallback();
        emit_device_log(
            &self.log,
            self.dev_id,
            "INFO",
            &format!("Scene decode: back to openh264 for this connection: {reason}"),
        );
    }
}
