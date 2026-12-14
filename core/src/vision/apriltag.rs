//! `AprilTag` detector over libapriltag 3.4 (AprilRobotics), statically linked through `apriltag-sys` and called directly: no wrapper crate between. No fallback path. Corners are returned `[TL, TR, BR, BL]`; the C library returns `[BL, BR, TR, TL]` and the indices are reversed here, nowhere else.
//!
//! Directly, because the `apriltag` wrapper crate pinned `apriltag-sys` 0.3 (libapriltag 3.2), whose worker pool races: the run reset its done-count outside the lock and workers woke spuriously, so a detection with `nthreads > 1` could free its task list under a running worker (SIGSEGV, about 1 in 40 to 100 `cargo test` runs on Linux; the live path runs 4 threads). 3.4 fixed the pool.

use std::ptr::NonNull;

use apriltag_sys as sys;

use crate::vision::{DetectedTag, DetectionConfig};

/// Supported AprilTag families and their coding properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AprilTagFamily {
    #[default]
    Tag36h11,
    Tag25h9,
    Tag16h5,
    TagCircle21h7,
    TagStandard41h12,
    TagStandard52h13,
}

impl AprilTagFamily {
    /// Minimum Hamming distance between any two valid codewords in the family.
    #[must_use]
    pub const fn min_hamming_distance(&self) -> usize {
        match self {
            Self::Tag16h5 => 5,
            Self::TagCircle21h7 => 7,
            Self::Tag25h9 => 9,
            Self::Tag36h11 => 11,
            Self::TagStandard41h12 => 12,
            Self::TagStandard52h13 => 13,
        }
    }

    /// Default bits corrected for libapriltag: at most `floor((d_min - 1) / 2)`, and 2 is the practical ceiling for larger codes (values >= 3 cost tens of megabytes of lookup table at initialisation).
    #[must_use]
    pub const fn default_bits_corrected(&self) -> usize {
        let d = self.min_hamming_distance();
        if d >= 9 {
            2
        } else if d >= 5 {
            1
        } else {
            0
        }
    }
}

/// One detector plus a reusable image buffer, reallocated only when frame dimensions change.
pub struct Detector {
    pub config: DetectionConfig,
    pub family: AprilTagFamily,
    pub bits_corrected: usize,
    raw: RawDetector,
    img: Option<RawImage>,
}

/// The C detector and the family it decodes; the family outlives the detector (destroying the detector unhooks its families).
struct RawDetector {
    detector: NonNull<sys::apriltag_detector_t>,
    family: NonNull<sys::apriltag_family_t>,
    destroy_family: unsafe extern "C" fn(*mut sys::apriltag_family_t),
}

impl Drop for RawDetector {
    fn drop(&mut self) {
        // SAFETY: both pointers came from their `_create` calls, are owned here alone and are freed once, detector first.
        unsafe {
            sys::apriltag_detector_destroy(self.detector.as_ptr());
            (self.destroy_family)(self.family.as_ptr());
        }
    }
}

/// A libapriltag grayscale image whose stride equals its width.
struct RawImage {
    ptr: NonNull<sys::image_u8_t>,
    width: usize,
    height: usize,
}

impl RawImage {
    fn new(width: usize, height: usize) -> Option<Self> {
        let (w, h) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        // SAFETY: plain allocation; a null return is handled.
        let ptr = NonNull::new(unsafe { sys::image_u8_create_stride(w as u32, h as u32, w as u32) })?;
        Some(Self { ptr, width, height })
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        // SAFETY: the buffer holds `stride * height` bytes and stride == width; `&mut self` makes the borrow unique.
        unsafe { std::slice::from_raw_parts_mut((*self.ptr.as_ptr()).buf, self.width * self.height) }
    }
}

impl Drop for RawImage {
    fn drop(&mut self) {
        // SAFETY: created by `image_u8_create_stride`, owned here alone.
        unsafe { sys::image_u8_destroy(self.ptr.as_ptr()) }
    }
}

// SAFETY: the detector, its family and image buffers are owned by this value and never shared across threads; libapriltag's own worker threads live and end inside one `detect` call. One worker lives on one tokio task, so moving it between tasks (what `tokio::spawn` needs) is safe.
unsafe impl Send for Detector {}

impl Detector {
    #[must_use]
    pub fn new(config: DetectionConfig) -> Self {
        let fam = AprilTagFamily::default();
        Self::with_family_and_bits(config, fam, fam.default_bits_corrected())
    }

    /// # Panics
    /// When libapriltag cannot allocate its detector or family: the library is statically linked, so that is a failed process, not a recoverable state.
    #[must_use]
    pub fn with_family_and_bits(config: DetectionConfig, family: AprilTagFamily, bits_corrected: usize) -> Self {
        type Create = unsafe extern "C" fn() -> *mut sys::apriltag_family_t;
        type Destroy = unsafe extern "C" fn(*mut sys::apriltag_family_t);
        let (create, destroy_family): (Create, Destroy) = match family {
            AprilTagFamily::Tag36h11 => (sys::tag36h11_create, sys::tag36h11_destroy),
            AprilTagFamily::Tag25h9 => (sys::tag25h9_create, sys::tag25h9_destroy),
            AprilTagFamily::Tag16h5 => (sys::tag16h5_create, sys::tag16h5_destroy),
            AprilTagFamily::TagCircle21h7 => (sys::tagCircle21h7_create, sys::tagCircle21h7_destroy),
            AprilTagFamily::TagStandard41h12 => (sys::tagStandard41h12_create, sys::tagStandard41h12_destroy),
            AprilTagFamily::TagStandard52h13 => (sys::tagStandard52h13_create, sys::tagStandard52h13_destroy),
        };
        // SAFETY: allocation only; null returns are checked before use.
        let fam = NonNull::new(unsafe { create() }).expect("libapriltag could not create the tag family");
        let Some(detector) = NonNull::new(unsafe { sys::apriltag_detector_create() }) else {
            // SAFETY: created just above, not yet handed to anyone.
            unsafe { destroy_family(fam.as_ptr()) };
            panic!("libapriltag could not create the detector");
        };
        let raw = RawDetector { detector, family: fam, destroy_family };
        let bits = std::os::raw::c_int::try_from(bits_corrected).unwrap_or(0);
        // SAFETY: the detector and family are live; `raw` frees both, the family after the detector. Field writes are the C API's documented way to configure a detector.
        unsafe {
            sys::apriltag_detector_add_family_bits(detector.as_ptr(), fam.as_ptr(), bits);
            let d = &mut *detector.as_ptr();
            #[allow(clippy::cast_possible_truncation)]
            {
                d.quad_decimate = config.quad_decimate as f32;
            }
            d.decode_sharpening = config.decode_sharpening;
            d.nthreads = std::os::raw::c_int::try_from(config.nthreads.max(1)).unwrap_or(std::os::raw::c_int::MAX);
        }
        Self { config, family, bits_corrected, raw, img: None }
    }

    /// Set libapriltag's `quad_sigma`, the blur/sharpen before the segmentation threshold (negative sharpens, positive denoises, `0.0` shipped does neither). A measurement hook, deliberately absent from [`DetectionConfig`]: a detector parameter must first measure a gain; promote it with a format bump only if a sweep wins. Safe at any decimation: above 1 the in-place blur lands on a fresh decimated copy, at 1 this type hands libapriltag its own owned copy anyway.
    pub fn set_quad_sigma(&mut self, sigma: f32) {
        // SAFETY: the detector is live and owned by `self`.
        unsafe { (*self.raw.detector.as_ptr()).quad_sigma = sigma }
    }

    /// Detect `AprilTags` in a grayscale buffer (`width x height` bytes, stride == width); corners `[TL, TR, BR, BL]`.
    pub fn detect_tags(&mut self, gray: &[u8], width: usize, height: usize) -> Vec<DetectedTag> {
        self.detect_tags_in(gray, width, height, None)
    }

    /// Detect within `region` only; detections come back in frame coordinates (`None` is [`Self::detect_tags`]). A crop is a pure translation in raw pixels, so shifting by the region origin is exact. [`crate::vision::SearchRegion`] owns where to look; this owns the row-wise copy and offset, reallocating only when the quantised size class changes.
    pub fn detect_tags_in(
        &mut self,
        gray: &[u8],
        width: usize,
        height: usize,
        region: Option<crate::vision::SearchRegion>,
    ) -> Vec<DetectedTag> {
        if gray.len() < width * height {
            return Vec::new();
        }
        // A region that does not fit the frame is a caller bug: scan the frame rather than read out of bounds.
        let region = region.filter(|r| {
            r.width > 0
                && r.height > 0
                && (r.x0 as usize + r.width as usize) <= width
                && (r.y0 as usize + r.height as usize) <= height
        });
        let (rx, ry, rw, rh) = region.map_or((0usize, 0usize, width, height), |r| {
            (r.x0 as usize, r.y0 as usize, r.width as usize, r.height as usize)
        });

        let mut img = match self.img.take() {
            Some(img) if img.width == rw && img.height == rh => img,
            // Allocation failure: skip this frame rather than panic on the hot path.
            _ => match RawImage::new(rw, rh) {
                Some(i) => i,
                None => return Vec::new(),
            },
        };
        // The luma copy costs 42.9 us at 1600x1200 (`benches/detection.rs`, Apple M5), 1.5 % of a 2.95 ms frame at decimation 2, inside measurement spread. A borrowed `image_u8_t` header over `gray` would be zero-copy but unsound at `quad_decimate <= 1` with non-zero `quad_sigma` (the in-place blur then lands on `im_orig`), and costs a decimation-dependent soundness argument. Not worth it unless the copy exceeds a few percent of a frame.
        {
            let dst = img.pixels_mut();
            if region.is_none() {
                dst.copy_from_slice(&gray[..rw * rh]);
            } else {
                for row in 0..rh {
                    let src = (ry + row) * width + rx;
                    dst[row * rw..row * rw + rw].copy_from_slice(&gray[src..src + rw]);
                }
            }
        }

        #[allow(clippy::cast_precision_loss)]
        let (ox, oy) = (rx as f32, ry as f32);
        let mut result = Vec::new();
        // SAFETY: detector and image are live; the returned array holds `size` detection pointers, read before `apriltag_detections_destroy` frees them all.
        unsafe {
            let found = sys::apriltag_detector_detect(self.raw.detector.as_ptr(), img.ptr.as_ptr());
            if let Some(found) = NonNull::new(found) {
                let n = usize::try_from((*found.as_ptr()).size).unwrap_or(0);
                let items = (*found.as_ptr()).data.cast::<*mut sys::apriltag_detection_t>();
                result.reserve(n);
                for k in 0..n {
                    let det = &**items.add(k);
                    // Upstream returns [BL, BR, TR, TL]; reverse to [TL, TR, BR, BL].
                    let c = det.p;
                    #[allow(clippy::cast_possible_truncation)]
                    let at = |i: usize| (c[i][0] as f32 + ox, c[i][1] as f32 + oy);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    result.push(DetectedTag {
                        tag_id: det.id as u32,
                        corners: [at(3), at(2), at(1), at(0)],
                        center: (det.c[0] as f32 + ox, det.c[1] as f32 + oy),
                    });
                }
                sys::apriltag_detections_destroy(found.as_ptr());
            }
        }

        self.img = Some(img);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_constructs_with_default_config() {
        // Must not panic: the C detector is statically linked, so failure here means the bundled library failed to initialise.
        let _w = Detector::new(DetectionConfig::default());
    }

    #[test]
    fn detect_on_blank_buffer_returns_empty() {
        let mut w = Detector::new(DetectionConfig::default());
        let gray = vec![128u8; 64 * 64];
        // A uniform gray field has no fiducial structure: zero detections.
        assert!(w.detect_tags(&gray, 64, 64).is_empty());
    }

    #[test]
    fn detect_rejects_undersized_buffer() {
        let mut w = Detector::new(DetectionConfig::default());
        // Buffer too small for the declared dimensions: empty, never panic.
        assert!(w.detect_tags(&[0u8; 10], 64, 64).is_empty());
    }
}
