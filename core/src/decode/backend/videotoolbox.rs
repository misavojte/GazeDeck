//! Synchronous VideoToolbox H.264 decode: the macOS hardware path, on the frame's critical path.
//!
//! Measured on an Apple M5 (1600x1200, 8 Mbps; medians include the luma copy):
//!
//! | per frame                 | openh264 (NEON) | VideoToolbox, synchronous |
//! |---------------------------|-----------------|---------------------------|
//! | P median, quiet host      | 1.89 ms         | 0.93 ms                   |
//! | IDR median, quiet host    | 4.04 ms         | 1.27 ms                   |
//! | P median, contended host  | 3.71 ms         | 1.14 ms                   |
//! | IDR median, contended host| 7.95 ms         | 1.55 ms                   |
//! | criterion mean, same run  | 1.75 ms         | 1.20 ms                   |
//! | frames withheld           | 0               | 0                         |
//!
//! Software decode moved 2x between runs, hardware 1.2x: compare decoders within one run only. Bit-exact against openh264 (`tests::matches_openh264_bit_exactly`): latency and CPU change, never a recorded coordinate.
//!
//! Synchronous: `VTDecompressionSessionDecodeFrame` without `kVTDecodeFrame_EnableAsynchronousDecompression`, so the callback runs before the call returns. Either the frame is in hand or the decoder is holding it for reordering (no callback, or another frame's PTS): reported as [`VtOutcome::Withheld`], the decoder retires and the stream goes to openh264, which has no reorder buffer (a frame interval of delay is worse than a slower decoder with none). Whether the Neon encoder signals reordering is unmeasured.
//!
//! Zero-copy in: the access unit is converted to AVCC into one reused buffer as NALs arrive and the `CMBlockBuffer` references it (`kCFAllocatorNull`). One copy out, of the luma plane into the pooled buffer via [`gray_rows_into_pool`] (0.08 ms at 1600x1200). `'420v'` is the hardware's native bi-planar output; luma-only would add a transfer pass. Reading the plane in place was rejected: it would keep a locked `CVPixelBuffer` alive across both mailboxes to save 0.08 ms.
//!
//! FFI is declared by hand: a dozen functions on a per-frame path, not worth a bindings dependency.

use std::cell::Cell;
use std::ffi::c_void;

/// Outcome and error vocabulary is shared with every per-access-unit decoder (`video_decode::AuOutcome`/`AuError`); the `Vt*` aliases serve the bench.
pub use crate::decode::{annex_b_nal_bodies, AuError as VtError, AuOutcome as VtOutcome};
use crate::decode::{gray_rows_into_pool, FramePool, PooledBuffer};


type OSStatus = i32;
type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CMFormatDescriptionRef = *mut c_void;
type CMBlockBufferRef = *mut c_void;
type CMSampleBufferRef = *mut c_void;
type VTDecompressionSessionRef = *mut c_void;
type CVImageBufferRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}
const K_CMTIME_FLAGS_VALID: u32 = 1;
const CMTIME_INVALID: CMTime = CMTime { value: 0, timescale: 0, flags: 0, epoch: 0 };
/// Nominal presentation clock for the sample buffers; VideoToolbox uses PTS only to order output, the device clock never enters.
const PTS_TIMESCALE: i32 = 90_000;
const PTS_STEP: i64 = 3_000;

#[repr(C)]
struct CMSampleTimingInfo {
    duration: CMTime,
    presentation_time_stamp: CMTime,
    decode_time_stamp: CMTime,
}

type VTDecompressionOutputCallback = unsafe extern "C" fn(
    refcon: *mut c_void,
    source_frame_refcon: *mut c_void,
    status: OSStatus,
    info_flags: u32,
    image_buffer: CVImageBufferRef,
    pts: CMTime,
    duration: CMTime,
);

#[repr(C)]
struct VTDecompressionOutputCallbackRecord {
    callback: Option<VTDecompressionOutputCallback>,
    refcon: *mut c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFNumberCreate(allocator: CFAllocatorRef, the_type: isize, value_ptr: *const c_void) -> CFTypeRef;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
    static kCFAllocatorNull: CFAllocatorRef;
    static kCFBooleanTrue: CFTypeRef;
    // `CFDictionaryKeyCallBacks` / `CFDictionaryValueCallBacks` structs (six and five machine words). Only addresses are used.
    static kCFTypeDictionaryKeyCallBacks: [usize; 6];
    static kCFTypeDictionaryValueCallBacks: [usize; 5];
}
const K_CF_NUMBER_SINT32_TYPE: isize = 3;

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        parameter_set_count: usize,
        parameter_set_pointers: *const *const u8,
        parameter_set_sizes: *const usize,
        nal_unit_header_length: i32,
        out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        structure_allocator: CFAllocatorRef,
        memory_block: *mut c_void,
        block_length: usize,
        block_allocator: CFAllocatorRef,
        custom_block_source: *const c_void,
        offset_to_data: usize,
        data_length: usize,
        flags: u32,
        out: *mut CMBlockBufferRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data_buffer: CMBlockBufferRef,
        format_description: CMFormatDescriptionRef,
        num_samples: isize,
        num_sample_timing_entries: isize,
        sample_timing_array: *const CMSampleTimingInfo,
        num_sample_size_entries: isize,
        sample_size_array: *const usize,
        out: *mut CMSampleBufferRef,
    ) -> OSStatus;
}

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        video_format_description: CMFormatDescriptionRef,
        video_decoder_specification: CFDictionaryRef,
        destination_image_buffer_attributes: CFDictionaryRef,
        output_callback: *const VTDecompressionOutputCallbackRecord,
        out: *mut VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(
        session: VTDecompressionSessionRef,
        sample_buffer: CMSampleBufferRef,
        decode_flags: u32,
        source_frame_refcon: *mut c_void,
        info_flags_out: *mut u32,
    ) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
    fn VTSessionSetProperty(session: *mut c_void, key: CFStringRef, value: CFTypeRef) -> OSStatus;
    fn VTSessionCopyProperty(
        session: *mut c_void,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        out: *mut CFTypeRef,
    ) -> OSStatus;
    static kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: CFStringRef;
    static kVTDecompressionPropertyKey_RealTime: CFStringRef;
    static kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder: CFStringRef;
}
/// `kVTVideoDecoderBadDataErr`: corrupt or reference-less slice data (about the bytes, not the session).
const K_VT_VIDEO_DECODER_BAD_DATA_ERR: OSStatus = -12909;

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    fn CVPixelBufferLockBaseAddress(buf: CVImageBufferRef, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buf: CVImageBufferRef, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddressOfPlane(buf: CVImageBufferRef, plane: usize) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRowOfPlane(buf: CVImageBufferRef, plane: usize) -> usize;
    fn CVPixelBufferGetWidth(buf: CVImageBufferRef) -> usize;
    fn CVPixelBufferGetHeight(buf: CVImageBufferRef) -> usize;
    static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
}
/// `kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange` ('420v'): native layout, luma in plane 0, no conversion.
const K_CV_PIXEL_FORMAT_420V: i32 = 0x3432_3076;
const K_CV_PIXEL_BUFFER_LOCK_READ_ONLY: u64 = 1;


// `VtOutcome::Withheld`: the call did not deliver the frame it submitted (callback never ran, or another PTS): the stream is being reordered and every later picture would be a frame interval late.
//
// `VtError::Retired`: after a withheld frame or session error the decoder refuses work, because the session may still reference its accumulation buffer, which must not be rewritten.

fn classify(status: OSStatus) -> VtError {
    if status == K_VT_VIDEO_DECODER_BAD_DATA_ERR {
        VtError::Data(status)
    } else {
        VtError::Session(status)
    }
}

/// Receives the decoded picture; written only inside the output callback, which runs only inside [`VtDecoder::decode_pending`], on that thread.
///
/// `Cell` fields: the callback reaches this through a raw pointer while the decoder owns it through a `Box`; interior mutability keeps that write well-defined under Rust's aliasing model.
struct Slot {
    pool: FramePool,
    frame: Cell<Option<(PooledBuffer, u32, u32)>>,
    callbacks: Cell<u32>,
    status: Cell<OSStatus>,
    /// PTS the callback delivered vs the PTS submitted: unequal means a frame kept from an earlier call (reordering), which `callbacks == 0` alone catches only on the first frame.
    delivered_pts: Cell<i64>,
}

unsafe extern "C" fn on_frame(
    refcon: *mut c_void,
    _source_frame_refcon: *mut c_void,
    status: OSStatus,
    _info_flags: u32,
    image: CVImageBufferRef,
    pts: CMTime,
    _duration: CMTime,
) {
    let slot = &*(refcon.cast_const().cast::<Slot>());
    slot.callbacks.set(slot.callbacks.get() + 1);
    slot.delivered_pts.set(pts.value);
    if status != 0 {
        slot.status.set(status);
        return;
    }
    if image.is_null() {
        return;
    }
    CVPixelBufferLockBaseAddress(image, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY);
    let w = CVPixelBufferGetWidth(image);
    let h = CVPixelBufferGetHeight(image);
    let stride = CVPixelBufferGetBytesPerRowOfPlane(image, 0);
    let base = CVPixelBufferGetBaseAddressOfPlane(image, 0).cast_const().cast::<u8>();
    if h > 0 && w > 0 && !base.is_null() && stride >= w {
        let plane = std::slice::from_raw_parts(base, stride * (h - 1) + w);
        slot.frame.set(Some(gray_rows_into_pool(plane, w, h, stride, &slot.pool)));
    }
    CVPixelBufferUnlockBaseAddress(image, K_CV_PIXEL_BUFFER_LOCK_READ_ONLY);
}

pub struct VtDecoder {
    session: VTDecompressionSessionRef,
    format: CMFormatDescriptionRef,
    slot: Box<Slot>,
    /// The access unit under construction, AVCC framed, reused; the block buffer points into it only for the synchronous call.
    avcc: Vec<u8>,
    pts: i64,
    /// Set after a withheld frame or session error: `push_nal` is a no-op and `decode_pending` returns [`VtError::Retired`], since the session may still reference `avcc`. `Drop` invalidates the session before the buffer is freed.
    retired: bool,
}

// A `VTDecompressionSession` is thread-safe and the callback runs only inside our synchronous call, so `Slot` is reached from nowhere else.
unsafe impl Send for VtDecoder {}

impl VtDecoder {
    /// Open a hardware session for `sps`/`pps` (NAL bodies, no start codes). Refuses a software VideoToolbox decoder: openh264 already is one.
    pub fn new(sps: &[u8], pps: &[u8], pool: FramePool) -> Result<Self, String> {
        if sps.is_empty() || pps.is_empty() {
            return Err("empty parameter set".into());
        }
        unsafe {
            let ptrs = [sps.as_ptr(), pps.as_ptr()];
            let sizes = [sps.len(), pps.len()];
            let mut format: CMFormatDescriptionRef = std::ptr::null_mut();
            let st = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                std::ptr::null(),
                2,
                ptrs.as_ptr(),
                sizes.as_ptr(),
                4,
                &mut format,
            );
            if st != 0 {
                return Err(format!("format description from SPS/PPS refused (status {st})"));
            }

            let spec = dict1(
                kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder,
                kCFBooleanTrue,
            );
            let pixel_format: i32 = K_CV_PIXEL_FORMAT_420V;
            let fmt_420v = CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT32_TYPE,
                std::ptr::addr_of!(pixel_format).cast(),
            );
            let attrs = if fmt_420v.is_null() {
                std::ptr::null()
            } else {
                dict1(kCVPixelBufferPixelFormatTypeKey, fmt_420v)
            };
            // A null would silently drop the hardware requirement or pixel format (read as default), and `CFRelease(null)` aborts: refuse.
            if spec.is_null() || fmt_420v.is_null() || attrs.is_null() {
                release(spec);
                release(attrs);
                release(fmt_420v);
                CFRelease(format);
                return Err("CoreFoundation allocation failed".into());
            }

            let slot = Box::new(Slot {
                pool,
                frame: Cell::new(None),
                callbacks: Cell::new(0),
                status: Cell::new(0),
                delivered_pts: Cell::new(i64::MIN),
            });
            let record = VTDecompressionOutputCallbackRecord {
                callback: Some(on_frame),
                refcon: std::ptr::addr_of!(*slot).cast_mut().cast(),
            };
            let mut session: VTDecompressionSessionRef = std::ptr::null_mut();
            let st = VTDecompressionSessionCreate(
                std::ptr::null(),
                format,
                spec,
                attrs,
                &record,
                &mut session,
            );
            CFRelease(spec);
            CFRelease(attrs);
            CFRelease(fmt_420v);
            if st != 0 {
                CFRelease(format);
                return Err(format!("no hardware decoder for this stream (status {st})"));
            }
            let decoder = Self {
                session,
                format,
                slot,
                avcc: Vec::with_capacity(512 * 1024),
                pts: 0,
                retired: false,
            };

            let mut hw: CFTypeRef = std::ptr::null();
            let st = VTSessionCopyProperty(
                session,
                kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
                std::ptr::null(),
                &mut hw,
            );
            let using_hw = st == 0 && !hw.is_null() && CFBooleanGetValue(hw) != 0;
            if !hw.is_null() {
                CFRelease(hw);
            }
            if !using_hw {
                return Err("session is not hardware accelerated".into());
            }
            let _ = VTSessionSetProperty(session, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
            Ok(decoder)
        }
    }

    #[must_use]
    pub fn describe(&self) -> String {
        "VideoToolbox hardware session ('420v', synchronous)".to_owned()
    }

    /// Append one VCL NAL (body, no start code); no parameter sets or SEI.
    #[inline]
    pub fn push_nal(&mut self, nal_body: &[u8]) {
        if self.retired {
            return;
        }
        self.avcc.extend_from_slice(&(nal_body.len() as u32).to_be_bytes());
        self.avcc.extend_from_slice(nal_body);
    }

    #[inline]
    #[must_use]
    pub fn pending(&self) -> bool {
        !self.avcc.is_empty()
    }

    #[inline]
    pub fn discard_pending(&mut self) {
        self.avcc.clear();
    }

    /// Decode the accumulated access unit synchronously: the picture, nothing, or the news that the decoder kept it.
    pub fn decode_pending(&mut self) -> Result<VtOutcome, VtError> {
        if self.retired {
            return Err(VtError::Retired);
        }
        if self.avcc.is_empty() {
            return Ok(VtOutcome::NoFrame);
        }
        let result = unsafe { self.decode_avcc() };
        if matches!(result, Ok(VtOutcome::Withheld) | Err(VtError::Session(_))) {
            // The session may still reference `avcc`: `clear` only resets the length, the bytes are never rewritten.
            self.retired = true;
        }
        self.avcc.clear();
        result
    }

    unsafe fn decode_avcc(&mut self) -> Result<VtOutcome, VtError> {
        let len = self.avcc.len();
        let mut block: CMBlockBufferRef = std::ptr::null_mut();
        let st = CMBlockBufferCreateWithMemoryBlock(
            std::ptr::null(),
            self.avcc.as_mut_ptr().cast(),
            len,
            kCFAllocatorNull, // reference our buffer; never free it
            std::ptr::null(),
            0,
            len,
            0,
            &mut block,
        );
        if st != 0 {
            return Err(VtError::Session(st));
        }
        let pts = self.pts;
        self.pts += PTS_STEP;
        let timing = CMSampleTimingInfo {
            duration: CMTime { value: PTS_STEP, timescale: PTS_TIMESCALE, flags: K_CMTIME_FLAGS_VALID, epoch: 0 },
            presentation_time_stamp: CMTime {
                value: pts,
                timescale: PTS_TIMESCALE,
                flags: K_CMTIME_FLAGS_VALID,
                epoch: 0,
            },
            decode_time_stamp: CMTIME_INVALID,
        };
        let mut sample: CMSampleBufferRef = std::ptr::null_mut();
        let st = CMSampleBufferCreateReady(
            std::ptr::null(),
            block,
            self.format,
            1,
            1,
            &timing,
            1,
            &len,
            &mut sample,
        );
        CFRelease(block);
        if st != 0 {
            return Err(VtError::Session(st));
        }

        self.slot.callbacks.set(0);
        self.slot.status.set(0);
        self.slot.frame.set(None);
        self.slot.delivered_pts.set(i64::MIN);
        let mut info: u32 = 0;
        // Flags 0: no asynchronous decompression.
        let st = VTDecompressionSessionDecodeFrame(
            self.session,
            sample,
            0,
            std::ptr::null_mut(),
            &mut info,
        );
        CFRelease(sample);
        if st != 0 {
            return Err(classify(st));
        }
        let status = self.slot.status.get();
        if status != 0 {
            return Err(classify(status));
        }
        // Synchronous contract: exactly one callback with the frame just submitted. None: the decoder kept it. More than one, or another PTS: it emitted an earlier kept frame. Either way the stream reorders.
        if self.slot.callbacks.get() != 1 || self.slot.delivered_pts.get() != pts {
            return Ok(VtOutcome::Withheld);
        }
        Ok(match self.slot.frame.take() {
            Some((buf, w, h)) => VtOutcome::Frame(buf, w, h),
            None => VtOutcome::NoFrame,
        })
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        unsafe {
            VTDecompressionSessionInvalidate(self.session);
            CFRelease(self.session);
            CFRelease(self.format);
        }
    }
}

/// `CFRelease` that tolerates null (`CFRelease(NULL)` aborts the process).
unsafe fn release(cf: CFTypeRef) {
    if !cf.is_null() {
        CFRelease(cf);
    }
}

unsafe fn dict1(key: CFStringRef, value: CFTypeRef) -> CFDictionaryRef {
    let keys = [key];
    let values = [value];
    CFDictionaryCreate(
        std::ptr::null(),
        keys.as_ptr(),
        values.as_ptr(),
        1,
        std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
        std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use openh264::encoder::{Encoder, EncoderConfig};
    use openh264::formats::{YUVBuffer, YUVSource};

    fn textured_frame(i: usize, w: usize, h: usize) -> YUVBuffer {
        let mut y = vec![0u8; w * h];
        let mut s: u32 = 0x9E37_79B9 ^ i as u32;
        let shift = (i * 6) % 512;
        for r in 0..h {
            for c in 0..w {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let checker = (((r + shift) / 64) + ((c + shift) / 64)).is_multiple_of(2);
                let base = if checker { 170u8 } else { 70u8 };
                y[r * w + c] = base.wrapping_add((s & 31) as u8);
            }
        }
        let mut buf = y;
        buf.extend(std::iter::repeat_n(128u8, w * h / 2));
        YUVBuffer::from_vec(buf, w, h)
    }

    fn luma(yuv: &impl YUVSource) -> Vec<u8> {
        let (w, h) = yuv.dimensions();
        let (stride, _, _) = yuv.strides();
        let src = yuv.y();
        (0..h).flat_map(|r| src[r * stride..r * stride + w].iter().copied()).collect()
    }

    /// Same pixels as openh264, every frame delivered inside its own call, none withheld. Skips loudly without a hardware decoder.
    #[test]
    fn matches_openh264_bit_exactly_with_no_output_delay() {
        const W: usize = 640;
        const H: usize = 480;
        let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(4_000_000);
        let mut encoder =
            Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
        let aus: Vec<Vec<u8>> = (0..30)
            .map(|i| encoder.encode(&textured_frame(i, W, H)).expect("encode").to_vec())
            .collect();
        let first = annex_b_nal_bodies(&aus[0]);
        let sps = first.iter().find(|n| n[0] & 0x1F == 7).expect("SPS");
        let pps = first.iter().find(|n| n[0] & 0x1F == 8).expect("PPS");

        let mut vt = match VtDecoder::new(sps, pps, FramePool::new(4)) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let mut reference = openh264::decoder::Decoder::new().expect("decoder");

        let mut compared = 0;
        for au in &aus {
            let expected = reference.decode(au).expect("openh264 decode").map(|p| luma(&p));
            for body in annex_b_nal_bodies(au) {
                if matches!(body[0] & 0x1F, 1..=5) {
                    vt.push_nal(body);
                }
            }
            if !vt.pending() {
                // Rate control skipped the frame; openh264 saw nothing either.
                assert!(expected.is_none());
                continue;
            }
            match vt.decode_pending().expect("VideoToolbox decode") {
                VtOutcome::Frame(buf, w, h) => {
                    assert_eq!((w as usize, h as usize), (W, H));
                    let expected = expected.expect("openh264 produced a picture for this AU");
                    assert_eq!(buf.as_slice(), expected.as_slice(), "luma differs from openh264");
                    compared += 1;
                }
                VtOutcome::NoFrame => panic!("hardware decoder dropped a frame"),
                VtOutcome::Withheld => panic!("hardware decoder withheld a frame of a reorder-free stream"),
            }
        }
        assert!(compared >= 20, "only {compared} frames compared");
    }
}
