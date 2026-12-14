//! `Template`: the tag as the sensor should have seen it, rendered from its own codeword then blurred forward by the measured motion.
//!
//! Why forward: deconvolution is ill-posed and runs out (at 20-40 px of smear deconvolution recovers 0.8 % of frames); blurring is not. The expected image is built and degraded to match the frame, nothing is inverted, and a longer smear puts more pixels under the same six unknowns. On frames that register nothing, NCC at a measured pose is 0.79-0.91, with the correct blur beating an unblurred, a perpendicular and a cell-averaged template on every session.
//!
//! The bits come from the C library's `apriltag_to_image` (via `apriltag-sys`, already linked by the detector), not a table: transcribing 587 codewords is the error class `tests/surface_truth/tag_patterns.rs` exists to avoid.

use crate::camera::project::SurfaceProjector;
use crate::surface::Surface;

/// Accumulator lanes for the reductions below: four f64 fill a 256-bit register and the unroll breaks the serial `+=` chain.
const LANES: usize = 4;

pub(super) type Grid = [[bool; 8]; 8];

/// Render tag36h11 `id` from the family's codewords. The 10x10 render's one-pixel white quiet-zone ring is stripped, leaving the 8x8 printable tag (matches `Surface::tag_layouts` corners and `tests/surface_truth`).
pub(super) fn grid_for(id: u32) -> Option<Grid> {
    // SAFETY: every pointer is checked before use and both handles are destroyed on every path.
    unsafe {
        let fam = apriltag_sys::tag36h11_create();
        if fam.is_null() {
            return None;
        }
        if u64::from(id) >= u64::from((*fam).ncodes) {
            apriltag_sys::tag36h11_destroy(fam);
            return None;
        }
        let im = apriltag_sys::apriltag_to_image(fam, id);
        if im.is_null() {
            apriltag_sys::tag36h11_destroy(fam);
            return None;
        }
        let (w, h, stride) =
            ((*im).width as usize, (*im).height as usize, (*im).stride as usize);
        let mut bits = [[false; 8]; 8];
        let ok = (w, h) == (10, 10);
        if ok {
            let buf = std::slice::from_raw_parts((*im).buf, stride * h);
            for (ty, row) in bits.iter_mut().enumerate() {
                for (tx, bit) in row.iter_mut().enumerate() {
                    *bit = buf[(1 + ty) * stride + (1 + tx)] > 127;
                }
            }
        }
        apriltag_sys::image_u8_destroy(im);
        apriltag_sys::tag36h11_destroy(fam);
        ok.then_some(bits)
    }
}

pub(super) struct Template {
    pub(super) model: Vec<f32>,
    pub(super) image: Vec<f32>,
    scratch: Vec<f32>,
}

impl Template {
    pub(super) fn new() -> Self {
        Self { model: Vec::new(), image: Vec::new(), scratch: Vec::new() }
    }

    /// Project one tag's four layout corners at `rvec`/`tvec`, scaled to a pyramid level; `None` when the lens model refuses a corner. `shutter` puts each corner where the sensor recorded it (the pose is the plane at the centre-row instant): skipping it displaces tags by `readout * motion * dy/H`, 15 px at the corpus worst, a misaligned constellation NCC does not forgive. Identity when the camera declares no readout.
    pub(super) fn corners_of(
        proj: &SurfaceProjector<'_>,
        layout: &[nalgebra::Point2<f32>],
        scale: f64,
        shutter: &crate::vision::RollingShutter,
    ) -> Option<[[f64; 2]; 4]> {
        if layout.len() != 4 {
            return None;
        }
        let mut out = [[0.0f64; 2]; 4];
        for (slot, pt) in out.iter_mut().zip(layout) {
            let p = proj.project_px(f64::from(pt.x), f64::from(pt.y))?;
            let (x, y) = shutter.apply(f64::from(p[0]), f64::from(p[1]));
            *slot = [x * scale, y * scale];
        }
        Some(out)
    }

    /// Build the projector for a pose once, for a caller scoring many tags at it.
    pub(super) fn projector<'a>(
        rvec: &[f64; 3],
        tvec: &[f64; 3],
        camera_matrix: &'a nalgebra::Matrix3<f64>,
        distortion: &'a [f64],
        model: &'a crate::camera::DistortionModel,
        dims: (u32, u32),
    ) -> SurfaceProjector<'a> {
        SurfaceProjector::new(rvec, tvec, camera_matrix, distortion, model, dims)
    }

    /// Render `grid` into the quad's bounding box and gather the frame under it; returns patch dimensions and box origin, `None` when the quad leaves the frame or is too small.
    pub(super) fn render(
        &mut self,
        grid: &Grid,
        corners: &[[f64; 2]; 4],
        gray: &[u8],
        w: usize,
        h: usize,
    ) -> Option<(usize, usize, f64, f64)> {
        let hm = homography(corners)?;
        let inv = invert3(&hm)?;
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for c in corners {
            x0 = x0.min(c[0]);
            y0 = y0.min(c[1]);
            x1 = x1.max(c[0]);
            y1 = y1.max(c[1]);
        }
        // One cell of quiet zone, as a printed tag has.
        let pad = ((x1 - x0) + (y1 - y0)) / 16.0;
        let (bx0, by0) = ((x0 - pad).floor(), (y0 - pad).floor());
        let (bx1, by1) = ((x1 + pad).ceil(), (y1 + pad).ceil());
        if bx0 < 0.0 || by0 < 0.0 || bx1 >= w as f64 || by1 >= h as f64 {
            return None;
        }
        let (bw, bh) = ((bx1 - bx0) as usize + 1, (by1 - by0) as usize + 1);
        if bw < 6 || bh < 6 || bw * bh > 65_536 {
            return None;
        }
        self.model.clear();
        self.image.clear();
        self.model.resize(bw * bh, 0.0);
        self.image.resize(bw * bh, 0.0);
        // Memory traffic is not the cost (measured and reverted: filling by `extend` instead of `resize`-then-write is +0.020 ms over 7 paired runs). What is left is the per-pixel model evaluation, hence the hoisted homography: row by row over slices, inverse homography split into row-constant and row-varying parts, three multiply-adds and one reciprocal per pixel against six and two divides for `apply`. Fewer pixels is the only lever left (a scanline span over the quad, or the grid's run structure).
        let (ox, oy) = (bx0 as usize, by0 as usize);
        for py in 0..bh {
            let y = by0 + py as f64 + 0.5;
            let (rx, ry, rw) = (
                inv[0][1] * y + inv[0][2],
                inv[1][1] * y + inv[1][2],
                inv[2][1] * y + inv[2][2],
            );
            let base = (oy + py) * w + ox;
            let src = &gray[base..base + bw];
            let mrow = &mut self.model[py * bw..(py + 1) * bw];
            let irow = &mut self.image[py * bw..(py + 1) * bw];
            for px in 0..bw {
                let x = bx0 + px as f64 + 0.5;
                let hw = rw + inv[2][0] * x;
                // `apply` answers NaN on a degenerate `w`, NaN fails the range test below, so both land on the paper value.
                let val = if hw.abs() < 1e-12 {
                    255.0
                } else {
                    let iw = 1.0 / hw;
                    let u = (rx + inv[0][0] * x) * iw;
                    let v = (ry + inv[1][0] * x) * iw;
                    // Outside the tag is the paper it is printed on.
                    if (0.0..8.0).contains(&u) && (0.0..8.0).contains(&v) {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let bit = grid[v as usize][u as usize];
                        if bit { 255.0 } else { 0.0 }
                    } else {
                        255.0
                    }
                };
                mrow[px] = val;
                irow[px] = f32::from(src[px]);
            }
        }
        Some((bw, bh, bx0, by0))
    }

    /// Box-blur the model along `(ux, uy)` by `len` pixels, O(1) per pixel via a running sum (the naive `len` taps per pixel, 20-40, cost 76 ms a frame). Lines are walked by their dominant axis, partitioning the patch into disjoint discrete lines with a window sliding along each.
    pub(super) fn blur(&mut self, w: usize, h: usize, ux: f64, uy: f64, len: f64) {
        let taps = (len.round() as usize).max(1);
        if taps < 2 || w < 2 || h < 2 {
            return;
        }
        self.scratch.clear();
        self.scratch.extend_from_slice(&self.model);
        let half = (taps / 2) as isize;
        let (wi, hi) = (w as isize, h as isize);
        let along_x = ux.abs() >= uy.abs();
        let slope = if along_x { uy / ux } else { ux / uy };
        let (n_major, n_minor) = if along_x { (wi, hi) } else { (hi, wi) };
        let spread = (slope.abs() * n_major as f64).ceil() as isize;

        for b in -spread..(n_minor + spread) {
            let at = |i: isize| -> Option<usize> {
                let minor = b + (slope * i as f64).round() as isize;
                if i < 0 || i >= n_major || minor < 0 || minor >= n_minor {
                    return None;
                }
                let (x, y) = if along_x { (i, minor) } else { (minor, i) };
                Some(y as usize * w + x as usize)
            };
            let mut acc = 0.0f32;
            let mut count = 0usize;
            for t in -half..=(taps as isize - 1 - half) {
                if let Some(k) = at(t) {
                    acc += self.scratch[k];
                    count += 1;
                }
            }
            for i in 0..n_major {
                if count > 0 {
                    if let Some(k) = at(i) {
                        self.model[k] = acc / count as f32;
                    }
                }
                if let Some(k) = at(i - half) {
                    acc -= self.scratch[k];
                    count -= 1;
                }
                if let Some(k) = at(i + 1 + (taps as isize - 1 - half)) {
                    acc += self.scratch[k];
                    count += 1;
                }
            }
        }
    }
}

/// Zero-mean NCC of the rendered model against the frame; scale- and offset-invariant (exposure and paper albedo drop out).
pub(super) fn ncc(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    if n < 16 {
        return f64::NAN;
    }
    let (a, b) = (&a[..n], &b[..n]);
    #[allow(clippy::cast_precision_loss)]
    let nf = n as f64;

    // Four independent accumulators per sum: a dependent `+=` chain ran at f64-add latency and nothing packed. Reassociation only; `ncc` runs ~180 times a frame.
    let (mut sa, mut sb) = ([0.0f64; LANES], [0.0f64; LANES]);
    let ((qa, ra), (qb, rb)) = (a.as_chunks::<LANES>(), b.as_chunks::<LANES>());
    for (ca, cb) in qa.iter().zip(qb) {
        for k in 0..LANES {
            sa[k] += f64::from(ca[k]);
            sb[k] += f64::from(cb[k]);
        }
    }
    let mut ma = sa[0] + sa[1] + sa[2] + sa[3];
    let mut mb = sb[0] + sb[1] + sb[2] + sb[3];
    for (x, y) in ra.iter().zip(rb) {
        ma += f64::from(*x);
        mb += f64::from(*y);
    }
    ma /= nf;
    mb /= nf;

    let (mut vn, mut vda, mut vdb) = ([0.0f64; LANES], [0.0f64; LANES], [0.0f64; LANES]);
    for (ca, cb) in qa.iter().zip(qb) {
        for k in 0..LANES {
            let (x, y) = (f64::from(ca[k]) - ma, f64::from(cb[k]) - mb);
            vn[k] += x * y;
            vda[k] += x * x;
            vdb[k] += y * y;
        }
    }
    let mut num = vn[0] + vn[1] + vn[2] + vn[3];
    let mut da = vda[0] + vda[1] + vda[2] + vda[3];
    let mut db = vdb[0] + vdb[1] + vdb[2] + vdb[3];
    for (x, y) in ra.iter().zip(rb) {
        let (x, y) = (f64::from(*x) - ma, f64::from(*y) - mb);
        num += x * y;
        da += x * x;
        db += y * y;
    }

    if da <= 0.0 || db <= 0.0 {
        return f64::NAN;
    }
    num / (da.sqrt() * db.sqrt())
}

pub(super) fn norm_stats(v: &[f32]) -> Option<(f64, f64)> {
    if v.len() < 16 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = v.len() as f64;

    // Lane-split like `ncc`, and still two passes over the centred deviations: the one-pass raw-moments form is faster but goes slightly negative on a flat patch, where `sqrt` gives NaN and `norm_stats` returns `Some((m, NaN))`, propagating silently into the Jacobian.
    let mut sums = [0.0f64; LANES];
    let (ch, rest) = v.as_chunks::<LANES>();
    for c in ch {
        for k in 0..LANES {
            sums[k] += f64::from(c[k]);
        }
    }
    let mut total = sums[0] + sums[1] + sums[2] + sums[3];
    for x in rest {
        total += f64::from(*x);
    }
    let m = total / n;

    let mut sq = [0.0f64; LANES];
    for c in ch {
        for k in 0..LANES {
            let d = f64::from(c[k]) - m;
            sq[k] += d * d;
        }
    }
    let mut var = sq[0] + sq[1] + sq[2] + sq[3];
    for x in rest {
        let d = f64::from(*x) - m;
        var += d * d;
    }

    let s = (var / n).sqrt();
    (s > 1e-6).then_some((m, s))
}

/// The tag grid's `[0,8]^2` coordinates to image pixels from four corner pairs. Built from the projected corners, not `K[r1 r2 t]`, so lens distortion is absorbed locally (over a 50 px tag the residual is far below a bit cell).
#[allow(clippy::needless_range_loop)]
pub(super) fn homography(dst: &[[f64; 2]; 4]) -> Option<[[f64; 3]; 3]> {
    let src = [[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]];
    let mut a = [[0.0f64; 8]; 8];
    let mut b = [0.0f64; 8];
    for i in 0..4 {
        let (x, y) = (src[i][0], src[i][1]);
        let (u, v) = (dst[i][0], dst[i][1]);
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y];
        b[2 * i] = u;
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y];
        b[2 * i + 1] = v;
    }
    for col in 0..8 {
        let mut piv = col;
        for r in col + 1..8 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for r in 0..8 {
            if r == col {
                continue;
            }
            let f = a[r][col] / a[col][col];
            for c in col..8 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut hh = [0.0f64; 8];
    for i in 0..8 {
        hh[i] = b[i] / a[i][i];
    }
    Some([[hh[0], hh[1], hh[2]], [hh[3], hh[4], hh[5]], [hh[6], hh[7], 1.0]])
}

pub(super) fn invert3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if d.abs() < 1e-12 {
        return None;
    }
    let i = 1.0 / d;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * i,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * i,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * i,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * i,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * i,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * i,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * i,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * i,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * i,
        ],
    ])
}

/// The general form, the readable statement of what the hot loops do; nothing per-frame calls it (`Template::render` and the refiner's Jacobian pass inline a specialisation). `the_row_split_agrees_with_the_general_form` pins the two.
#[cfg(test)]
pub(super) fn apply(h: &[[f64; 3]; 3], x: f64, y: f64) -> (f64, f64) {
    let w = h[2][0] * x + h[2][1] * y + h[2][2];
    if w.abs() < 1e-12 {
        return (f64::NAN, f64::NAN);
    }
    (
        (h[0][0] * x + h[0][1] * y + h[0][2]) / w,
        (h[1][0] * x + h[1][1] * y + h[1][2]) / w,
    )
}

pub(super) fn grids_for(surface: &Surface) -> std::collections::BTreeMap<u32, Grid> {
    surface
        .tag_layouts
        .keys()
        .filter_map(|&id| grid_for(id).map(|g| (id, g)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bits come back as a tag, not a blank: tag36h11 has a solid black border and a non-uniform payload.
    #[test]
    fn it_renders_a_tag_from_its_codeword() {
        let g = grid_for(0).expect("tag36h11 id 0 renders");
        assert!(g[0].iter().all(|b| !*b), "top border must be black");
        assert!(g[7].iter().all(|b| !*b), "bottom border must be black");
        let payload: Vec<bool> = (1..7).flat_map(|y| (1..7).map(move |x| (y, x))).map(|(y, x)| g[y][x]).collect();
        assert!(payload.iter().any(|b| *b) && payload.iter().any(|b| !*b));
    }

    /// Two ids give two patterns (what makes a match evidence).
    #[test]
    fn different_ids_are_different_patterns() {
        let (a, b) = (grid_for(0).expect("0"), grid_for(1).expect("1"));
        assert_ne!(a, b);
    }

    #[test]
    fn an_unknown_id_is_refused() {
        assert!(grid_for(100_000).is_none());
    }

    /// The blur is a box: a bright pixel spreads to `taps` pixels and total intensity is preserved.
    #[test]
    fn the_blur_is_a_box_and_conserves_intensity() {
        let (w, h) = (32usize, 8usize);
        let mut t = Template::new();
        t.model = vec![0.0; w * h];
        t.model[3 * w + 16] = 100.0;
        let before: f32 = t.model.iter().sum();
        t.blur(w, h, 1.0, 0.0, 5.0);
        let after: f32 = t.model.iter().sum();
        assert!((before - after).abs() < 1.0, "{before} vs {after}");
        let lit = t.model.iter().filter(|v| **v > 1.0).count();
        assert_eq!(lit, 5, "a 5-tap box spreads one pixel to five");
    }

    #[test]
    fn ncc_is_invariant_to_gain_and_offset() {
        let a: Vec<f32> = (0..64u8).map(|i| f32::from(i % 7)).collect();
        let b: Vec<f32> = a.iter().map(|v| v * 0.5 + 30.0).collect();
        assert!((ncc(&a, &b) - 1.0).abs() < 1e-6);
    }

    /// What the two hot loops compute, against the general form. Not bit-identical (reciprocal-and-multiply is not a divide, hoisting re-associates the sum), so pinned at the last couple of digits.
    #[test]
    fn the_row_split_agrees_with_the_general_form() {
        let quad = [[10.0, 12.0], [60.0, 14.0], [58.0, 66.0], [8.0, 62.0]];
        let hm = homography(&quad).expect("non-degenerate");
        let inv = invert3(&hm).expect("invertible");
        for py in 0..40 {
            let y = 12.0 + f64::from(py) + 0.5;
            let (rx, ry, rw) = (
                inv[0][1] * y + inv[0][2],
                inv[1][1] * y + inv[1][2],
                inv[2][1] * y + inv[2][2],
            );
            for px in 0..50 {
                let x = 8.0 + f64::from(px) + 0.5;
                let hw = rw + inv[2][0] * x;
                assert!(hw.abs() >= 1e-12, "degenerate row split at {x},{y}");
                let iw = 1.0 / hw;
                let (fu, fv) = ((rx + inv[0][0] * x) * iw, (ry + inv[1][0] * x) * iw);
                let (gu, gv) = apply(&inv, x, y);
                assert!((fu - gu).abs() < 1e-12, "{fu} vs {gu}");
                assert!((fv - gv).abs() < 1e-12, "{fv} vs {gv}");
            }
        }
    }

    #[test]
    fn the_homography_maps_the_grid_onto_the_quad() {
        let quad = [[10.0, 12.0], [60.0, 14.0], [58.0, 66.0], [8.0, 62.0]];
        let hm = homography(&quad).expect("non-degenerate");
        for (i, (gx, gy)) in [(0.0, 0.0), (8.0, 0.0), (8.0, 8.0), (0.0, 8.0)].iter().enumerate() {
            let (x, y) = apply(&hm, *gx, *gy);
            assert!((x - quad[i][0]).abs() < 1e-6 && (y - quad[i][1]).abs() < 1e-6);
        }
    }

    /// Lengths off a multiple of `LANES` still count every element: equal to a plain two-pass reference.
    #[test]
    fn ncc_and_norm_stats_count_the_tail_lanes() {
        fn reference(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
            let n = a.len() as f64;
            let ma = a.iter().map(|x| f64::from(*x)).sum::<f64>() / n;
            let mb = b.iter().map(|x| f64::from(*x)).sum::<f64>() / n;
            let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
            for (x, y) in a.iter().zip(b) {
                let (x, y) = (f64::from(*x) - ma, f64::from(*y) - mb);
                num += x * y;
                da += x * x;
                db += y * y;
            }
            (num / (da.sqrt() * db.sqrt()), ma, (da / n).sqrt())
        }
        let close = |got: f64, want: f64| (got - want).abs() <= 1e-12 * want.abs().max(1e-300);
        for len in [17usize, 66, 67] {
            // The last element is an outlier, so dropping the tail moves every statistic.
            let a: Vec<f32> = (0..len).map(|i| ((i * 37 % 11) as f32) + if i == len - 1 { 90.0 } else { 0.0 }).collect();
            let b: Vec<f32> = (0..len).map(|i| ((i * 13 % 7) as f32) * 0.5 + (i as f32) * 0.25).collect();
            let (r, m, s) = reference(&a, &b);
            let got = ncc(&a, &b);
            assert!(close(got, r), "len {len}: ncc {got} vs {r}");
            let (gm, gs) = norm_stats(&a).expect("non-flat");
            assert!(close(gm, m) && close(gs, s), "len {len}: norm_stats ({gm}, {gs}) vs ({m}, {s})");
        }
    }
}
