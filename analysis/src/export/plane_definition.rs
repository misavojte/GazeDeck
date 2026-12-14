//! `PlaneDefinition`: one surface as a gazeMapper `Plane_2D` (`plane_def.json` and `markerPositions.csv`) from the manifest's recorded tag layout.

use serde_json::{json, Value};

use gazedeck_core::recording_format::SurfaceSnapshot;

/// Tolerance, mm: a tag's edges may differ and still be one square, and two tags' edges still be one `marker_size`.
pub const TAG_EDGE_TOLERANCE_MM: f64 = 0.1;

pub const MARKER_FILE: &str = "markerPositions.csv";

/// A GazeDeck tag's corners `[TL, TR, BR, BL]` (libapriltag's `[BL, BR, TR, TL]` reversed, `vision::apriltag`) are OpenCV's `DICT_APRILTAG_36h11` corners `[BR, BL, TL, TR]` of the same printed tag: OpenCV's marker model is the tag turned half a turn. Measured (6 tags, 4 frames): GazeDeck's corner k lies within 0.2 to 4.4 px of OpenCV's corner k + 2, every time. glassesTools builds corners from `rotation_angle` in OpenCV's order, so the angle carries the half turn.
pub const OPENCV_MARKER_TURN_DEG: f64 = 180.0;

/// One marker: centre in mm (y down), rotation in degrees, positive clockwise on the page, in (-180, 180].
#[derive(Debug, Clone, PartialEq)]
pub struct MarkerPosition {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    pub rotation_deg: f64,
}

/// A surface as gazeMapper holds it. glassesTools refuses a marker corner outside `[0, plane_size]`, but a GazeDeck tag may sit off the surface (bezel, negative mm). So the plane spans the surface and every tag, markers are written shifted into it, and `origin` names the surface's top-left corner in shifted mm: gazeMapper's `set_origin` shifts back, so plane coordinates are GazeDeck's surface mm. With every tag on the surface the shift is zero.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaneDefinition {
    /// The black square's edge, mm (GazeDeck's tag corners are that square's).
    pub marker_size: f64,
    pub plane_size: [f64; 2],
    pub origin: [f64; 2],
    pub min_num_markers: usize,
    pub markers: Vec<MarkerPosition>,
}

impl PlaneDefinition {
    /// Build the plane, or say why gazeMapper cannot represent it: no recorded layout, a non-square tag, or tags of more than one size (a plane has one `marker_size`).
    ///
    /// # Errors
    ///
    /// The reason, in words for the operator.
    pub fn of(surface: &SurfaceSnapshot, min_num_markers: usize) -> Result<Self, String> {
        if surface.tag_layouts.is_empty() {
            return Err(format!(
                "no gazeMapper plane for surface \"{}\": the recording holds no tag layout for it, so define the plane in gazeMapper",
                surface.name
            ));
        }
        let mut markers: Vec<MarkerPosition> = Vec::with_capacity(surface.tag_layouts.len());
        let mut sizes = Vec::with_capacity(surface.tag_layouts.len());
        for t in &surface.tag_layouts {
            let c = t.corners_mm;
            let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
            let edges = [dist(c[0], c[1]), dist(c[1], c[2]), dist(c[2], c[3]), dist(c[3], c[0])];
            let edge = edges.iter().sum::<f64>() / 4.0;
            let diagonals = [dist(c[0], c[2]), dist(c[1], c[3])];
            let square = edge > 0.0
                && edges.iter().all(|e| (e - edge).abs() <= TAG_EDGE_TOLERANCE_MM)
                && diagonals.iter().all(|d| (d - edge * std::f64::consts::SQRT_2).abs() <= TAG_EDGE_TOLERANCE_MM);
            if !square {
                return Err(format!(
                    "no gazeMapper plane for surface \"{}\": tag {} is not a square, which a gazeMapper marker must be",
                    surface.name, t.id
                ));
            }
            sizes.push(edge);
            let (dx, dy) = ((c[1][0] - c[0][0]) + (c[2][0] - c[3][0]), (c[1][1] - c[0][1]) + (c[2][1] - c[3][1]));
            let mut rotation_deg = dy.atan2(dx).to_degrees() + OPENCV_MARKER_TURN_DEG;
            if rotation_deg > 180.0 {
                rotation_deg -= 360.0;
            }
            if rotation_deg.abs() < 1e-9 {
                rotation_deg = 0.0;
            }
            markers.push(MarkerPosition {
                id: t.id,
                x: c.iter().map(|p| p[0]).sum::<f64>() / 4.0,
                y: c.iter().map(|p| p[1]).sum::<f64>() / 4.0,
                rotation_deg,
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let marker_size = sizes.iter().sum::<f64>() / sizes.len() as f64;
        if sizes.iter().any(|s| (s - marker_size).abs() > TAG_EDGE_TOLERANCE_MM) {
            return Err(format!(
                "no gazeMapper plane for surface \"{}\": its tags are not all one size, and a gazeMapper plane has one marker size",
                surface.name
            ));
        }
        // The extent glassesTools checks: the surface and each marker as rebuilt from centre, marker_size, rotation_angle.
        let half = marker_size / 2.0;
        let (mut lo, mut hi) = ([0.0_f64, 0.0_f64], [surface.width_mm, surface.height_mm]);
        for m in &markers {
            let (sin, cos) = m.rotation_deg.to_radians().sin_cos();
            for (u, v) in [(-half, -half), (half, -half), (half, half), (-half, half)] {
                let corner = [m.x + u * cos - v * sin, m.y + u * sin + v * cos];
                for k in 0..2 {
                    lo[k] = lo[k].min(corner[k]);
                    hi[k] = hi[k].max(corner[k]);
                }
            }
        }
        let origin = [round6(-lo[0]), round6(-lo[1])];
        for m in &mut markers {
            m.x += origin[0];
            m.y += origin[1];
        }
        let plane_size = [round6(hi[0] + origin[0]), round6(hi[1] + origin[1])];
        Ok(Self { marker_size, plane_size, origin, min_num_markers, markers })
    }

    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "type": { "__enum.plane.Type__": "Type.Plane_2D" },
            "marker_file": MARKER_FILE,
            "marker_size": round6(self.marker_size),
            "marker_border_bits": 1,
            "min_num_markers": self.min_num_markers,
            "plane_size": self.plane_size,
            "origin": self.origin,
            "unit": "mm",
            "aruco_dict": "DICT_APRILTAG_36H11",
            "ref_image_size": 1920,
        })
    }

    #[must_use]
    pub fn marker_csv(&self) -> String {
        let mut out = String::from("ID,x,y,rotation_angle\n");
        for m in &self.markers {
            out.push_str(&format!("{},{},{},{}\n", m.id, round6(m.x), round6(m.y), round6(m.rotation_deg)));
        }
        out
    }
}

/// Six decimals: sub-micrometre, free of the float noise a mean of four corners adds.
fn round6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 { 0.0 } else { r }
}
