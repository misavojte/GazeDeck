//! `RegistrationSetup`: the study's surfaces and the one detector config that reads their tags, captured by value at activation (no live-edit channel).

use crate::surface::SurfaceSet;
use crate::vision::DetectionConfig;

#[derive(Debug, Clone)]
pub struct RegistrationSetup {
    pub surfaces: SurfaceSet,
    pub detection: DetectionConfig,
}
