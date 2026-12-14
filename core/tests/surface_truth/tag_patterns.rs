//! Tag36h11 bit grids. IDs 0–3 load from the pre-rendered PNGs in `fixtures/` (from <github.com/AprilRobotics/apriltag-imgs>). Higher IDs (8- and 16-tag layouts) are rendered from the codewords by the AprilTag C library's `apriltag_to_image` (via `apriltag-sys`).
//!
//! Each source gives 10×10: 1 px quiet zone + 8×8 tag (1 px black border + 6×6 data). The quiet zone is stripped so the rasteriser places the 8×8 tag at the coordinates `Surface::tag_layouts` declares.
//!
//! PNGs avoid transcription errors in bits. `generated_grids_match_png_fixtures` pins `generate` to the PNGs on the four shared IDs, so a C-render divergence fails loudly.

use std::path::{Path, PathBuf};

/// One tag's 8×8 bit grid, row-major, top-left first. `true` = white.
pub struct TagGrid {
    pub id: u32,
    pub bits: [[bool; 8]; 8],
}

impl TagGrid {
    /// Bit grid for tag36h11 ID `id`: PNG fixture if one exists (IDs 0–3), else [`TagGrid::generate`]. Both agree bit-for-bit on shared IDs (`generated_grids_match_png_fixtures`).
    pub fn obtain(id: u32) -> Self {
        if fixture_path(id).exists() {
            Self::load(id)
        } else {
            Self::generate(id)
        }
    }

    /// Load ID `id` from the fixtures folder. Panics on failure: a missing or malformed committed fixture is a build bug.
    pub fn load(id: u32) -> Self {
        let path = fixture_path(id);
        Self::load_from(id, &path.to_string_lossy())
    }

    /// Render ID `id` from the codewords with the C library's `apriltag_to_image`, the renderer upstream used for the PNGs (10×10, quiet-zone ring, border, data). The quiet zone is stripped as in the PNG loader.
    ///
    /// Bits come from the same C library the detector links. That is a data dependency, not geometry (a shared codeword flip would misname an ID, not move a corner), and the PNG cross-check on IDs 0–3 pins the format.
    ///
    /// Panics on out-of-range IDs (587 codes) or C-side failure.
    pub fn generate(id: u32) -> Self {
        use apriltag_sys as sys;
        unsafe {
            let fam = sys::tag36h11_create();
            assert!(!fam.is_null(), "tag36h11_create returned null");
            assert!(
                id < (*fam).ncodes,
                "tag36h11 ID {id} out of range (family has {} codes)",
                (*fam).ncodes
            );
            let im = sys::apriltag_to_image(fam, id);
            assert!(!im.is_null(), "apriltag_to_image returned null for ID {id}");
            let width = (*im).width as usize;
            let height = (*im).height as usize;
            let stride = (*im).stride as usize;
            assert_eq!(
                (width, height),
                (10, 10),
                "tag36h11 render for ID {id} is not 10×10"
            );
            let buf = std::slice::from_raw_parts((*im).buf, stride * height);

            // Strip the quiet-zone ring: rows 1..9, cols 1..9 (as `load_from`).
            let mut bits = [[false; 8]; 8];
            for (ty, row) in bits.iter_mut().enumerate() {
                for (tx, bit) in row.iter_mut().enumerate() {
                    *bit = buf[(1 + ty) * stride + (1 + tx)] > 127;
                }
            }

            sys::image_u8_destroy(im);
            sys::tag36h11_destroy(fam);
            Self { id, bits }
        }
    }

    // 2D bit-grid rasterisation: index math is the natural form.
    #[allow(clippy::needless_range_loop)]
    fn load_from(id: u32, path: &str) -> Self {
        let file = std::fs::File::open(Path::new(path))
            .unwrap_or_else(|e| panic!("open tag fixture {path}: {e}"));
        let decoder = png::Decoder::new(file);
        let mut reader = decoder.read_info().expect("png header");
        let info = reader.info().clone();
        assert_eq!(
            (info.width, info.height),
            (10, 10),
            "tag fixture {path} is not 10×10"
        );

        let mut buf = vec![0u8; reader.output_buffer_size()];
        let frame = reader.next_frame(&mut buf).expect("png frame");
        let bytes_per_pixel = match frame.color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            other => panic!("unsupported colour type {other:?} in {path}"),
        };
        let row_bytes = info.width as usize * bytes_per_pixel;

        // Strip the quiet-zone ring: rows 1..9, cols 1..9.
        let mut bits = [[false; 8]; 8];
        for ty in 0..8 {
            let row = 1 + ty;
            let row_start = row * row_bytes;
            for tx in 0..8 {
                let px_start = row_start + (1 + tx) * bytes_per_pixel;
                // First byte is the gray (or red) intensity; > 127 is a white bit. Upstream tags are pure 0/255, so the threshold is exact.
                bits[ty][tx] = buf[px_start] > 127;
            }
        }
        Self { id, bits }
    }
}

/// Path of the PNG fixture for ID `id` (only IDs 0–3 exist; `obtain` falls back to `generate`).
fn fixture_path(id: u32) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/surface_truth/fixtures")
        .join(format!("tag36h11_{id:05}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All four fixtures load, are 8×8 after stripping, and have an all-black border (indices {0,7} on each axis), the feature the detector hunts.
    #[test]
    fn tag0_through_3_load_and_have_black_border() {
        for id in 0..=3u32 {
            let grid = TagGrid::load(id);
            assert_eq!(grid.id, id);
            for i in 0..8 {
                assert!(!grid.bits[0][i], "tag {id} top border has white at col {i}");
                assert!(!grid.bits[7][i], "tag {id} bottom border has white at col {i}");
                assert!(!grid.bits[i][0], "tag {id} left border has white at row {i}");
                assert!(!grid.bits[i][7], "tag {id} right border has white at row {i}");
            }
        }
    }

    /// Distinct IDs cannot give identical 6×6 data grids (tag36h11 Hamming distance 11); guards against loading one file four times.
    #[test]
    fn distinct_ids_produce_distinct_grids() {
        let g0 = TagGrid::load(0);
        let g1 = TagGrid::load(1);
        let g2 = TagGrid::load(2);
        let g3 = TagGrid::load(3);
        assert_ne!(g0.bits, g1.bits);
        assert_ne!(g0.bits, g2.bits);
        assert_ne!(g0.bits, g3.bits);
        assert_ne!(g1.bits, g2.bits);
        assert_ne!(g1.bits, g3.bits);
        assert_ne!(g2.bits, g3.bits);
    }

    /// Codeword-rendered grids match the upstream PNGs bit-for-bit on IDs 0–3; this anchors `obtain` trusting `generate` elsewhere.
    #[test]
    fn generated_grids_match_png_fixtures() {
        for id in 0..=3u32 {
            let png = TagGrid::load(id);
            let gen = TagGrid::generate(id);
            assert_eq!(
                png.bits, gen.bits,
                "tag {id}: apriltag_to_image render disagrees with the \
                 upstream PNG fixture"
            );
        }
    }

    /// The generated path holds the fixture invariants for every ID the 16-tag layout uses.
    #[test]
    fn generated_ids_4_through_15_have_black_border_and_distinct_grids() {
        let grids: Vec<TagGrid> = (4..16u32).map(TagGrid::generate).collect();
        for grid in &grids {
            let id = grid.id;
            for i in 0..8 {
                assert!(!grid.bits[0][i], "tag {id} top border has white at col {i}");
                assert!(!grid.bits[7][i], "tag {id} bottom border has white at col {i}");
                assert!(!grid.bits[i][0], "tag {id} left border has white at row {i}");
                assert!(!grid.bits[i][7], "tag {id} right border has white at row {i}");
            }
        }
        for a in 0..grids.len() {
            for b in (a + 1)..grids.len() {
                assert_ne!(
                    grids[a].bits, grids[b].bits,
                    "tags {} and {} produced identical grids",
                    grids[a].id, grids[b].id
                );
            }
        }
    }

    /// `obtain` routes to the fixture when one exists, else the generator; both give consistent grids.
    #[test]
    fn obtain_dispatches_to_fixture_or_generator() {
        // ID 0 has a fixture: obtain == load.
        assert_eq!(TagGrid::obtain(0).bits, TagGrid::load(0).bits);
        // ID 7 has no fixture: obtain == generate.
        assert!(!fixture_path(7).exists());
        assert_eq!(TagGrid::obtain(7).bits, TagGrid::generate(7).bits);
    }
}
