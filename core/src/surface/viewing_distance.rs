//! glassesValidator's design viewing distance, glassesTools' two poster-mm
//! thresholds set there, and the visual angle <-> surface mm conversion. Below
//! `validation`: the target spacing floor (`validation_target`) and the live
//! classifier's defaults (`validation::i2mc::I2mcConfig`) read the same numbers.

/// glassesValidator's design viewing distance (60 cm, Niehorster et al. 2023, Behav Res Methods 56:1476): glassesTools' mm thresholds were set there (20 mm / 50 mm subtend 1.91° / 4.76°), the reference tests' flat gate stands at it, and an episode states it when it has no finite distance. The gates use no distance.
pub const GV_DESIGN_DISTANCE_MM: f64 = 600.0;
/// glassesTools `maxMergeDist`, poster mm.
pub const GV_MERGE_DIST_MM: f64 = 20.0;
/// glassesTools `maxdisp`, poster mm.
pub const GV_MAX_DISP_MM: f64 = 50.0;

#[must_use]
pub fn deg_at_design_distance(mm: f64) -> f64 {
    (mm / GV_DESIGN_DISTANCE_MM).atan().to_degrees()
}

#[must_use]
pub fn deg_to_surface_mm(deg: f64, distance_mm: f64) -> f64 {
    distance_mm * deg.to_radians().tan()
}
