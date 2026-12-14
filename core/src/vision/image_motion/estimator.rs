//! `ImageMotionEstimator`: how far the image moved between this frame and the last, by 2-D phase correlation over a decimated central band.
//!
//! [`ImageMotionEstimator::observe`] must run on every frame (strided band sample, buffer rotation, no transform) or `N-1` is not the frame before `N`. The correlation runs in [`ImageMotionEstimator::motion`] (three transforms, cached). Measured on the Windows machine: 514 us per frame became 132 us; the pose reaches the live flow 63 ms after capture and its gaze arrives at 66, so the margin is about two milliseconds wide.

use rustfft::num_complex::Complex;

use super::fft::Fft2;
use super::ImageMotion;

/// How far the band may move between two frames, full-resolution pixels. If the band jumps, the frames see different scenery and the peak is noise (free to follow a surface re-appearing 700 px away, the error median improved 0.78 to 0.51 px but the maximum went to 947 px). 64 px keeps 87 % overlap and the apparent shift far inside the +-256 px a 512 px band resolves; a larger request is taken 64 px at a time.
const MAX_BAND_STEP_PX: f64 = 64.0;

/// The longest device-time interval one correlation may span; past it the pair is a stream break (freeze, reconnect). The 512 px band resolves +-256 px (~16 degrees at the Neon focal length): 150 ms keeps a 100 deg/s turn inside and admits a slow host skipping two frames at 25 Hz (120 ms). Past it the peak can alias and one wrong step would enter every carried anchor.
pub const MAX_MOTION_INTERVAL_S: f64 = 0.150;

/// Add one source row's `S`-wide box sums into `acc`; `S` is compile-time because a `chunks_exact(step)` of unknown width does not vectorise.
#[inline]
fn accumulate_row<const S: usize>(acc: &mut [u32], src: &[u8]) {
    for (a, cell) in acc.iter_mut().zip(src.as_chunks::<S>().0) {
        let mut s = 0u32;
        for &p in cell {
            s += u32::from(p);
        }
        *a += s;
    }
}

/// [`accumulate_row`] for a step no dispatch arm names (band smaller than `n * decim`, only on a frame under 512 px on its short side).
fn accumulate_row_dyn(acc: &mut [u32], src: &[u8], step: usize) {
    for (a, cell) in acc.iter_mut().zip(src.chunks_exact(step)) {
        let mut s = 0u32;
        for &p in cell {
            s += u32::from(p);
        }
        *a += s;
    }
}

pub struct ImageMotionEstimator {
    n: usize,
    decim: usize,
    fft: Fft2,
    prev: Vec<f32>,
    have_prev: bool,
    fresh: bool,
    /// This frame's answer once asked for; `None` = not yet asked.
    computed: Option<Option<ImageMotion>>,
    cur: Vec<f32>,
    acc: Vec<u32>,
    /// Where to sample, full-resolution pixels; `None` is the frame middle. See [`Self::set_centre`].
    centre: Option<(f64, f64)>,
    /// Band top-left for `prev` and `cur`; they differ when [`Self::set_centre`] moved between frames and the correlation is corrected by the difference.
    prev_origin: (usize, usize),
    cur_origin: (usize, usize),
    a: Vec<Complex<f32>>,
    b: Vec<Complex<f32>>,
    window: Vec<f32>,
}

impl ImageMotionEstimator {
    /// `n` is the transform side (power of two), `decim` the sampling decimation: the band covers `n * decim` pixels.
    pub fn new(n: usize, decim: usize) -> Self {
        let mut window = vec![0.0f32; n * n];
        for y in 0..n {
            let wy = 0.5
                - 0.5 * (2.0 * std::f32::consts::PI * y as f32 / (n as f32 - 1.0)).cos();
            for x in 0..n {
                let wx = 0.5
                    - 0.5 * (2.0 * std::f32::consts::PI * x as f32 / (n as f32 - 1.0)).cos();
                window[y * n + x] = wx * wy;
            }
        }
        Self {
            n,
            decim,
            fft: Fft2::new(n),
            prev: vec![0.0; n * n],
            have_prev: false,
            fresh: false,
            computed: None,
            cur: vec![0.0; n * n],
            acc: vec![0; n],
            centre: None,
            prev_origin: (0, 0),
            cur_origin: (0, 0),
            a: vec![Complex::new(0.0, 0.0); n * n],
            b: vec![Complex::new(0.0, 0.0); n * n],
            window,
        }
    }

    pub fn reset(&mut self) {
        self.have_prev = false;
        self.fresh = false;
        self.computed = None;
    }

    /// Box-average the central `n * decim` square down into `cur`. Row-major (one source row at a time): a per-pixel `.min(w - 1)` clamp blocks vectorising and is dead (`span <= w.min(h)`), so the slice asserts the bound once per row.
    fn sample(&mut self, gray: &[u8], w: u32, h: u32) {
        let (w, h) = (w as usize, h as usize);
        // Destructured, buffers as slices: through `&mut self` this loop measured 0.090 ms a frame vs 0.051 for the same body over plain slices.
        let centre = self.centre;
        // The band in hand, which the new one may not run away from.
        let (have_prev, prev_origin) = (self.fresh || self.have_prev, self.prev_origin);
        let Self { n, decim, acc, cur, .. } = self;
        let (n, decim) = (*n, *decim);
        let span = (n * decim).min(w).min(h);
        let step = (span / n).max(1);
        // Centred on the caller's point, clamped inside the frame and, with a previous band, within [`MAX_BAND_STEP_PX`] of it.
        #[allow(clippy::cast_precision_loss)]
        let half = span as f64 * 0.5;
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (x0, y0) = match centre {
            Some((cx, cy)) => {
                let (mut dx, mut dy) = (
                    (cx - half).max(0.0).min((w - span) as f64),
                    (cy - half).max(0.0).min((h - span) as f64),
                );
                if have_prev {
                    let (px, py) = (prev_origin.0 as f64, prev_origin.1 as f64);
                    dx = dx.clamp(px - MAX_BAND_STEP_PX, px + MAX_BAND_STEP_PX);
                    dy = dy.clamp(py - MAX_BAND_STEP_PX, py + MAX_BAND_STEP_PX);
                    dx = dx.max(0.0).min((w - span) as f64);
                    dy = dy.max(0.0).min((h - span) as f64);
                }
                (dx as usize, dy as usize)
            }
            None => ((w - span) / 2, (h - span) / 2),
        };
        #[allow(clippy::cast_precision_loss)]
        let inv = 1.0 / (step * step) as f32;
        let width = n * step;
        // Sized `n * n` / `n` in `new` and never changes; a per-call `clear` + `resize` rewrote zeros the row loop zeroes again.
        debug_assert_eq!(acc.len(), n);
        debug_assert_eq!(cur.len(), n * n);
        let origin = (x0, y0);
        for (oy, out) in cur.chunks_exact_mut(n).enumerate() {
            acc.fill(0);
            let sy = y0 + oy * step;
            for dy in 0..step {
                let start = (sy + dy) * w + x0;
                let Some(src) = gray.get(start..start + width) else {
                    continue;
                };
                // Dispatched on step so the box width is a constant: 0.094 ms a frame vs 0.052 with a literal 4. `step` is 4 at the shipping 128x4 band on any frame at least 512 px on its short side.
                match step {
                    2 => accumulate_row::<2>(acc, src),
                    4 => accumulate_row::<4>(acc, src),
                    8 => accumulate_row::<8>(acc, src),
                    _ => accumulate_row_dyn(acc, src, step),
                }
            }
            #[allow(clippy::cast_precision_loss)]
            for (d, &a) in out.iter_mut().zip(acc.iter()) {
                *d = a as f32 * inv;
            }
        }
        self.cur_origin = origin;
    }

    /// Take this frame in: sample the band and rotate the previous one into place (strided read, no transform). Call on every frame; the answer comes from [`Self::motion`].
    pub fn observe(&mut self, gray: &[u8], w: u32, h: u32) -> bool {
        if gray.len() < (w as usize) * (h as usize) || w < 8 || h < 8 {
            return false;
        }
        // A swap, not a copy: `sample` overwrites every element of `cur`. A copy would be 64 KB a frame on the pose path.
        if self.fresh {
            std::mem::swap(&mut self.prev, &mut self.cur);
            self.prev_origin = self.cur_origin;
            self.have_prev = true;
        }
        self.sample(gray, w, h);
        self.fresh = true;
        self.computed = None;
        true
    }

    /// Image motion between the previous frame and this one; computed on first call per frame and cached. `None` on the first frame after construction or [`Self::reset`].
    pub fn motion(&mut self) -> Option<ImageMotion> {
        if let Some(cached) = self.computed {
            return cached;
        }
        let answer = self.correlate();
        self.computed = Some(answer);
        answer
    }

    /// The answer already computed for this frame, without computing one.
    #[must_use]
    pub fn cached(&self) -> Option<ImageMotion> {
        self.computed.flatten()
    }

    fn correlate(&mut self) -> Option<ImageMotion> {
        if !self.have_prev || !self.fresh {
            return None;
        }
        let n = self.n;
        // Two transforms, not three: both bands are real, so they ride one complex transform `z = prev + i*cur` and the two spectra come out by Hermitian addition and subtraction. Zipped, not indexed (four bounds checks per element became none).
        for ((z, (&p, &c)), &w) in self
            .a
            .iter_mut()
            .zip(self.prev.iter().zip(self.cur.iter()))
            .zip(self.window.iter())
        {
            *z = Complex::new(p * w, c * w);
        }
        self.fft.forward(&mut self.a);

        // conj(P) * C, normalised, so the inverse peaks at the shift itself, not its negation. With `2P = Z1 + Z2`, `2iC = Z1 - Z2`: `conj(P)*C = -i * conj(Z1+Z2)*(Z1-Z2) / 4`. The `/4` vanishes in the normalisation; the `-i` does not (a quarter turn per element: dropping it feeds the imaginary part to a peak search reading the real one).
        //
        // Spelled out, not via `Complex::norm`/`Div`: `norm` is an overflow-safe `hypot` and this runs `n * n` = 16 384 times a frame on the pose path. Magnitudes are bounded (8-bit samples through a Hann window).
        for y in 0..n {
            let my = if y == 0 { 0 } else { n - y };
            for x in 0..n {
                let mx = if x == 0 { 0 } else { n - x };
                let z1 = self.a[y * n + x];
                let z2 = self.a[my * n + mx].conj();
                let (sr, si) = (z1.re + z2.re, z1.im + z2.im);
                let (dr, di) = (z1.re - z2.re, z1.im - z2.im);
                let (re, im) = (sr * dr + si * di, sr * di - si * dr);
                let (re, im) = (im, -re);
                let m2 = re * re + im * im;
                // `16e-24`, not `1e-24`: the product is four times `conj(P)*C`, so the same magnitude floor is sixteen times the squared one.
                self.b[y * n + x] = if m2 > 16e-24 {
                    let inv = m2.sqrt().recip();
                    Complex::new(re * inv, im * inv)
                } else {
                    Complex::new(0.0, 0.0)
                };
            }
        }
        self.fft.inverse(&mut self.b);

        let (mut best, mut bv) = (0usize, f32::MIN);
        for (i, c) in self.b.iter().enumerate() {
            if c.re > bv {
                bv = c.re;
                best = i;
            }
        }
        if !bv.is_finite() {
            return None;
        }
        let (py, px) = (best / n, best % n);
        let dx = Self::subpixel(&self.b, n, py, px, true);
        let dy = Self::subpixel(&self.b, n, py, px, false);
        // The band's own displacement, added back: zero unless `set_centre` moved it between frames.
        #[allow(clippy::cast_precision_loss)]
        let (ox, oy) = (
            self.cur_origin.0 as f64 - self.prev_origin.0 as f64,
            self.cur_origin.1 as f64 - self.prev_origin.1 as f64,
        );
        Some(ImageMotion {
            dx: dx * self.decim as f64 + ox,
            dy: dy * self.decim as f64 + oy,
        })
    }

    /// Parabolic interpolation through the peak and its two neighbours; index unwrapped into `[-n/2, n/2)`.
    fn subpixel(buf: &[Complex<f32>], n: usize, py: usize, px: usize, horizontal: bool) -> f64 {
        let at = |k: usize| -> f64 {
            let idx = if horizontal { py * n + k } else { k * n + px };
            f64::from(buf[idx].re)
        };
        let i = if horizontal { px } else { py };
        let c = at(i);
        let l = at((i + n - 1) % n);
        let r = at((i + 1) % n);
        let denom = 2.0 * c - l - r;
        let frac = if denom.abs() > 1e-9 {
            (0.5 * (r - l) / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let mut whole = i as f64;
        if whole >= (n / 2) as f64 {
            whole -= n as f64;
        }
        whole + frac
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with structure, then the same frame shifted: the estimator recovers the shift in full-resolution pixels.
    fn frame(w: usize, h: usize, sx: i32, sy: i32) -> Vec<u8> {
        let mut v = vec![20u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let fx = x as i32 - sx;
                let fy = y as i32 - sy;
                let on = (fx / 37 + fy / 29) % 3 == 0 && fx > 0 && fy > 0;
                if on {
                    v[y * w + x] = 200;
                }
            }
        }
        v
    }

    /// The sample loop before the row-major rewrite (per-pixel clamps); pins bit-identity.
    fn sample_pixelwise(gray: &[u8], w: usize, h: usize, n: usize, decim: usize) -> Vec<f32> {
        let span = (n * decim).min(w).min(h);
        let step = (span / n).max(1);
        let x0 = (w - span) / 2;
        let y0 = (h - span) / 2;
        let inv = 1.0 / (step * step) as f32;
        let mut out = vec![0.0f32; n * n];
        for oy in 0..n {
            for ox in 0..n {
                let mut acc = 0u32;
                let sy = y0 + oy * step;
                let sx = x0 + ox * step;
                for dy in 0..step {
                    let row = (sy + dy).min(h - 1) * w;
                    for dx in 0..step {
                        acc += u32::from(gray[row + (sx + dx).min(w - 1)]);
                    }
                }
                out[oy * n + ox] = acc as f32 * inv;
            }
        }
        out
    }

    #[test]
    fn the_row_major_sample_is_bit_identical_to_the_pixelwise_one() {
        // Shapes where the deleted clamps could have mattered: a band smaller than the frame, a band clipped by the frame, a non-square frame.
        for (w, h, n, decim) in [
            (640usize, 480usize, 64usize, 4usize),
            (320, 240, 64, 4),
            (1600, 1200, 128, 4),
            (200, 200, 64, 8),
            (97, 61, 16, 3),
        ] {
            let mut g = vec![0u8; w * h];
            let mut x = 0x2545_F491_4F6C_DD1Du64;
            for p in &mut g {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *p = (x >> 33) as u8;
            }
            let mut m = ImageMotionEstimator::new(n, decim);
            assert!(m.observe(&g, w as u32, h as u32));
            let want = sample_pixelwise(&g, w, h, n, decim);
            assert_eq!(
                m.cur, want,
                "row-major sample differs at {w}x{h}, n={n}, decim={decim}"
            );
        }
    }

    #[test]
    fn recovers_a_known_shift() {
        let (w, h) = (640usize, 480usize);
        let mut m = ImageMotionEstimator::new(64, 4);
        assert!(m.observe(&frame(w, h, 0, 0), w as u32, h as u32));
        assert!(m.motion().is_none());
        assert!(m.observe(&frame(w, h, 8, -4), w as u32, h as u32));
        let got = m.motion().expect("a pair is in hand");
        assert!((got.dx - 8.0).abs() < 1.5, "dx {}", got.dx);
        assert!((got.dy + 4.0).abs() < 1.5, "dy {}", got.dy);
    }

    /// The correlation as it read before the packing (two forward transforms): the answer key.
    fn correlate_two_transform(m: &mut ImageMotionEstimator) -> Option<ImageMotion> {
        let n = m.n;
        for (((a, b), (&p, &c)), &w) in m
            .a
            .iter_mut()
            .zip(m.b.iter_mut())
            .zip(m.prev.iter().zip(m.cur.iter()))
            .zip(m.window.iter())
        {
            *a = Complex::new(p * w, 0.0);
            *b = Complex::new(c * w, 0.0);
        }
        m.fft.forward(&mut m.a);
        m.fft.forward(&mut m.b);
        for i in 0..n * n {
            let (x, y) = (m.a[i], m.b[i]);
            let c = x.conj() * y;
            let mg = c.norm();
            m.a[i] = if mg > 1e-12 { c / mg } else { Complex::new(0.0, 0.0) };
        }
        m.fft.inverse(&mut m.a);
        let (mut best, mut bv) = (0usize, f32::MIN);
        for (i, c) in m.a.iter().enumerate() {
            if c.re > bv {
                bv = c.re;
                best = i;
            }
        }
        if !bv.is_finite() {
            return None;
        }
        let (py, px) = (best / n, best % n);
        Some(ImageMotion {
            dx: ImageMotionEstimator::subpixel(&m.a, n, py, px, true) * m.decim as f64,
            dy: ImageMotionEstimator::subpixel(&m.a, n, py, px, false) * m.decim as f64,
        })
    }

    /// The packed single-transform correlation answers what the two-transform one answered, on the estimator's own buffers. Written against the two-transform arithmetic, not known shifts: a recovery test also measures the test pattern, and a quasi-periodic one has several peaks.
    #[test]
    fn the_packed_transform_answers_what_two_transforms_answered() {
        let (w, h) = (640usize, 480usize);
        for (sx, sy) in [(0, 0), (7, 0), (-7, 0), (0, 5), (0, -5), (6, -3), (-6, 3), (11, 9)] {
            let mut m = ImageMotionEstimator::new(64, 4);
            assert!(m.observe(&frame(w, h, 0, 0), w as u32, h as u32));
            assert!(m.observe(&frame(w, h, sx, sy), w as u32, h as u32));
            let packed = m.motion().expect("a pair is in hand");
            // `correlate_two_transform` scribbles over `a`/`b`, which the packed answer has already been taken from.
            let reference = correlate_two_transform(&mut m).expect("same pair");
            assert!(
                (packed.dx - reference.dx).abs() < 1e-3
                    && (packed.dy - reference.dy).abs() < 1e-3,
                "shift ({sx}, {sy}): packed {packed:?} against reference {reference:?}"
            );
        }
    }

    /// The packed transform recovers a grid of known shifts (both signs, both axes, sub-pixel). A single-shift test passes under three packing bugs (dropped quarter turn, transposed mirror index, sign slip), each still producing a peak.
    #[test]
    fn known_shifts_are_recovered_on_both_axes_and_both_signs() {
        let (w, h) = (640usize, 480usize);
        for (sx, sy) in [(0, 0), (7, 0), (-7, 0), (0, 5), (0, -5)] {
            let mut m = ImageMotionEstimator::new(64, 4);
            assert!(m.observe(&frame(w, h, 0, 0), w as u32, h as u32));
            assert!(m.observe(&frame(w, h, sx, sy), w as u32, h as u32));
            let got = m.motion().expect("a pair is in hand");
            assert!(
                (got.dx - f64::from(sx)).abs() < 1.0,
                "dx {} for shift ({sx}, {sy})",
                got.dx
            );
            assert!(
                (got.dy - f64::from(sy)).abs() < 1.0,
                "dy {} for shift ({sx}, {sy})",
                got.dy
            );
        }
    }

    #[test]
    fn reset_drops_the_previous_frame() {
        let (w, h) = (320usize, 240usize);
        let mut m = ImageMotionEstimator::new(64, 2);
        m.observe(&frame(w, h, 0, 0), w as u32, h as u32);
        assert!(m.motion().is_none());
        m.reset();
        m.observe(&frame(w, h, 4, 0), w as u32, h as u32);
        assert!(m.motion().is_none());
    }

    /// Skipping the question on a frame must not skip the frame: `motion` answers about the last two frames observed, not asked about (else the kernel points at an average of two head movements).
    #[test]
    fn frames_nobody_asked_about_still_advance_the_pair() {
        let (w, h) = (640usize, 480usize);
        let mut m = ImageMotionEstimator::new(64, 4);
        for k in 0..4 {
            m.observe(&frame(w, h, 6 * k, 0), w as u32, h as u32);
        }
        m.observe(&frame(w, h, 24, 0), w as u32, h as u32);
        let got = m.motion().expect("a pair is in hand");
        assert!(
            (got.dx - 6.0).abs() < 1.5,
            "expected the last step of 6 px, got {}",
            got.dx
        );
    }

    /// The answer is computed once per frame however often it is asked.
    #[test]
    fn the_answer_is_cached_for_the_frame() {
        let (w, h) = (640usize, 480usize);
        let mut m = ImageMotionEstimator::new(64, 4);
        m.observe(&frame(w, h, 0, 0), w as u32, h as u32);
        m.motion();
        m.observe(&frame(w, h, 7, 0), w as u32, h as u32);
        assert!(m.cached().is_none(), "a new frame must clear the cache");
        let first = m.motion();
        assert!(m.cached().is_some());
        assert_eq!(first, m.motion());
    }
}
