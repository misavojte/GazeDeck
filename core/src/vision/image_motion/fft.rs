//! `Fft2`: in-place square complex 2-D FFT, planned once and reused; `forward` returns the spectrum transposed and `inverse` takes it so. For [`super::estimator`] phase correlation (one 128x128 pass per frame makes the complex form free).

use std::sync::Arc;

use rustfft::{num_complex::Complex, Fft, FftPlanner};

pub struct Fft2 {
    n: usize,
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Fft2 {
    pub fn new(n: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(n);
        let inv = planner.plan_fft_inverse(n);
        let scratch_len = fwd
            .get_inplace_scratch_len()
            .max(inv.get_inplace_scratch_len());
        Self {
            n,
            fwd,
            inv,
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
        }
    }

    fn rows(&mut self, buf: &mut [Complex<f32>], inverse: bool) {
        let n = self.n;
        let fft = if inverse { &self.inv } else { &self.fwd };
        for row in buf.chunks_exact_mut(n) {
            fft.process_with_scratch(row, &mut self.scratch);
        }
    }

    /// Square in-place transpose; the 2-D transform is rows, transpose, rows, transpose.
    fn transpose(&self, buf: &mut [Complex<f32>]) {
        let n = self.n;
        for r in 0..n {
            for c in (r + 1)..n {
                buf.swap(r * n + c, c * n + r);
            }
        }
    }

    /// Leaves the spectrum transposed: the one consumer never reads the orientation (`ImageMotionEstimator::correlate` pairs `k` with `-k`, same either way) and [`Self::inverse`] undoes it (`G = rows*T*rows` gives `G(X) = FFT2(X)^T`, so `G(E(S)^T) = IFFT2(E(S))` for any element-wise `E` commuting with transposition). Saves two of four 128 KB strided passes a frame on the pose path (`bench_vision_phases`).
    pub fn forward(&mut self, buf: &mut [Complex<f32>]) {
        self.rows(buf, false);
        self.transpose(buf);
        self.rows(buf, false);
    }

    /// Unnormalised like `rustfft` (forward then inverse scales by `n^2`; phase correlation wants only the peak). Takes the transposed spectrum [`Self::forward`] produces, returns the input's orientation.
    pub fn inverse(&mut self, buf: &mut [Complex<f32>]) {
        self.rows(buf, true);
        self.transpose(buf);
        self.rows(buf, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `forward` is the 2-D DFT transposed, pinned against a naive O(n^4) DFT so the invariant `inverse` relies on cannot drift.
    #[test]
    fn forward_is_the_transposed_dft() {
        let n = 8;
        let mut f = Fft2::new(n);
        let x: Vec<Complex<f32>> = (0..n * n)
            .map(|i| Complex::new(((i * 7) % 11) as f32, ((i * 3) % 5) as f32))
            .collect();
        let mut got = x.clone();
        f.forward(&mut got);
        for ky in 0..n {
            for kx in 0..n {
                let mut acc = Complex::new(0.0f32, 0.0);
                for y in 0..n {
                    for xx in 0..n {
                        let ph = -2.0 * std::f32::consts::PI
                            * ((kx * xx + ky * y) as f32)
                            / n as f32;
                        acc += x[y * n + xx] * Complex::new(ph.cos(), ph.sin());
                    }
                }
                let g = got[kx * n + ky];
                assert!((g - acc).norm() < 1e-2, "({ky},{kx}) {g} vs {acc}");
            }
        }
    }

    /// A forward/inverse round trip returns the input scaled by `n^2`.
    #[test]
    fn round_trip_scales_by_n_squared() {
        let n = 16;
        let mut f = Fft2::new(n);
        let orig: Vec<Complex<f32>> = (0..n * n)
            .map(|i| Complex::new((i % 13) as f32, 0.0))
            .collect();
        let mut buf = orig.clone();
        f.forward(&mut buf);
        f.inverse(&mut buf);
        let s = (n * n) as f32;
        for (a, b) in buf.iter().zip(orig.iter()) {
            assert!((a.re / s - b.re).abs() < 1e-3, "{} vs {}", a.re / s, b.re);
        }
    }

    /// A pure shift comes back as a delta at that offset: what phase correlation rests on.
    #[test]
    fn a_shift_shows_up_as_a_phase_ramp() {
        let n = 32;
        let mut f = Fft2::new(n);
        let mut a: Vec<Complex<f32>> = vec![Complex::new(0.0, 0.0); n * n];
        let mut b = a.clone();
        a[5 * n + 7] = Complex::new(1.0, 0.0);
        b[9 * n + 11] = Complex::new(1.0, 0.0);
        f.forward(&mut a);
        f.forward(&mut b);
        let mut cross: Vec<Complex<f32>> = a
            .iter()
            .zip(b.iter())
            .map(|(x, y)| {
                let c = x * y.conj();
                let m = c.norm();
                if m > 1e-12 { c / m } else { Complex::new(0.0, 0.0) }
            })
            .collect();
        f.inverse(&mut cross);
        let (mut bi, mut bv) = (0usize, f32::MIN);
        for (i, c) in cross.iter().enumerate() {
            if c.re > bv { bv = c.re; bi = i; }
        }
        assert_eq!(bi / n, n - 4);
        assert_eq!(bi % n, n - 4);
    }
}
