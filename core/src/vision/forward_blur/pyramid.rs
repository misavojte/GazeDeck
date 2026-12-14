//! `Pyramid`: the frame at 1, 1/2, 1/4 ... scale, area-averaged. A payload cell is ~6 px, so taking every Nth pixel aliases the tag into noise (the objective survives only when the low-pass precedes the subsample).
//!
//! | level | tag across | NCC at truth | discriminability |
//! |---|---|---|---|
//! | L0 | ~50 px | 0.794 | 0.323 |
//! | L1 | ~25 px | 0.782 | 0.309 |
//! | L2 | ~12 px | 0.740 | 0.273 |
//!
//! The peak at truth stays high at every level (a blob matches a blob); what a search needs is the drop away from it, and that runs out. Buffers are owned and resized in place: a rebuild allocates nothing (this runs on the detection worker, on the pose path).

/// A frame's area-averaged mip chain, reused across frames.
pub(super) struct Pyramid {
    /// `levels[0]` is a view of the caller's frame; only 1.. are owned here.
    owned: Vec<Vec<u8>>,
    dims: Vec<(usize, usize)>,
    len: usize,
}

impl Pyramid {
    pub(super) fn new() -> Self {
        Self { owned: Vec::new(), dims: Vec::new(), len: 0 }
    }

    /// Rebuild for `gray`, to at most `levels` levels (including 0); stops early rather than build a level too small to window (`len()` reports what was built).
    pub(super) fn build(&mut self, gray: &[u8], w: usize, h: usize, levels: u32) {
        self.dims.clear();
        self.dims.push((w, h));
        self.len = 1;
        let want = levels.max(1) as usize;
        for i in 1..want {
            let (sw, sh) = self.dims[i - 1];
            let (dw, dh) = (sw / 2, sh / 2);
            if dw < 32 || dh < 32 {
                break;
            }
            if self.owned.len() < i {
                self.owned.push(Vec::new());
            }
            let (src, dst) = if i == 1 {
                (gray, &mut self.owned[0])
            } else {
                let (a, b) = self.owned.split_at_mut(i - 1);
                (a[i - 2].as_slice(), &mut b[0])
            };
            // Two source rows and one destination row as slices: bounds checked once per row and LLVM vectorises (the per-pixel `Vec::push` form re-checked capacity for 480 000 pixels at level 1). Bit-identical. Sized, not zero-filled: every output row is written below (the `get` guards cannot fail for `2*dh <= sh`, `2*dw <= sw`).
            if dst.len() != dw * dh {
                dst.resize(dw * dh, 0);
            }
            for y in 0..dh {
                let (t, b) = (2 * y * sw, (2 * y + 1) * sw);
                let (Some(top), Some(bot), Some(out)) = (
                    src.get(t..t + 2 * dw),
                    src.get(b..b + 2 * dw),
                    dst.get_mut(y * dw..y * dw + dw),
                ) else {
                    continue;
                };
                for ((o, a), c) in out
                    .iter_mut()
                    .zip(top.as_chunks::<2>().0)
                    .zip(bot.as_chunks::<2>().0)
                {
                    let s = u16::from(a[0]) + u16::from(a[1]) + u16::from(c[0]) + u16::from(c[1]);
                    *o = (s / 4) as u8;
                }
            }
            self.dims.push((dw, dh));
            self.len += 1;
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// Pixels and dimensions of level `l`, clamped to what was built.
    pub(super) fn level<'a>(&'a self, gray: &'a [u8], l: usize) -> (&'a [u8], usize, usize) {
        let l = l.min(self.len.saturating_sub(1));
        let (w, h) = self.dims[l];
        if l == 0 {
            (gray, w, h)
        } else {
            (self.owned[l - 1].as_slice(), w, h)
        }
    }

    pub(super) fn scale(&self, l: usize) -> f64 {
        let l = l.min(self.len.saturating_sub(1));
        1.0 / f64::from(1u32 << u32::try_from(l).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_halves_and_stops() {
        let (w, h) = (256usize, 128usize);
        let gray = vec![128u8; w * h];
        let mut p = Pyramid::new();
        p.build(&gray, w, h, 4);
        assert_eq!(p.len(), 3, "128/2/2 = 32 is the last level at or above 32");
        assert_eq!(p.level(&gray, 0).1, 256);
        assert_eq!(p.level(&gray, 1).1, 128);
        assert!((p.scale(2) - 0.25).abs() < 1e-12);
    }

    /// Area averaging, not sampling: a checkerboard must come back flat grey, not black or white.
    #[test]
    fn it_averages_rather_than_samples() {
        let (w, h) = (64usize, 64usize);
        let mut gray = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                gray[y * w + x] = if (x + y) % 2 == 0 { 0 } else { 200 };
            }
        }
        let mut p = Pyramid::new();
        p.build(&gray, w, h, 2);
        let (lv, _, _) = p.level(&gray, 1);
        assert!(lv.iter().all(|&v| v == 100), "checkerboard must average, got {}", lv[0]);
    }

    /// A rebuild reuses its buffers: steady state allocates nothing.
    #[test]
    fn a_rebuild_reuses_its_buffers() {
        let (w, h) = (128usize, 128usize);
        let gray = vec![7u8; w * h];
        let mut p = Pyramid::new();
        p.build(&gray, w, h, 3);
        let caps: Vec<usize> = p.owned.iter().map(Vec::capacity).collect();
        p.build(&gray, w, h, 3);
        let after: Vec<usize> = p.owned.iter().map(Vec::capacity).collect();
        assert_eq!(caps, after);
    }
}
