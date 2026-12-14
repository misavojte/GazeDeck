//! Vendor code stays in the vendor region.
//!
//! The engine reaches a tracker through `device::Tracker` and `device::TrackerSpec`.
//! That holds only while no other module names a vendor, so it is asserted here.
//!
//! The allow-list is exhaustive, one reason per entry, and fails when a file stops
//! naming a vendor as well as when one starts (it shrank from eight to three as vendor
//! files moved to `trackers/`). Decode left the vendor region too, bringing ~2 400
//! lines under this check.

use std::path::{Path, PathBuf};

/// Tokens that identify a tracker vendor in code.
///
/// The vendor's name is matched in its spellings, not the bare word `pupil`: a pupil is
/// anatomy (`pupil_diameter_mm`), recorded from every tracker, and naming it is not
/// naming the vendor. `neon` and `companion` still catch the vendor's products.
const VENDOR_TOKENS: &[&str] = &["neon", "pupil_labs", "pupillabs", "pupil labs", "pupil-labs", "tobii", "g3api", "companion"];

/// Files outside `trackers/` that may name a vendor, and why.
const ALLOWED: &[(&str, &str)] = &[
    (
        "recording_format/device_type.rs",
        "DeviceType's variants. The vendor identity is serialised into \
         blueprints, profiles and evidence manifests, so it cannot be erased.",
    ),
    (
        "analysis/delivery/report.rs",
        "provenance strings in the emitted report: the two-way clock-probe \
         estimator names both vendors' services behind the footer's \
         time_echo block, and the Neon measurement (2026-09-15) that demoted \
         the Sender-Report estimator to a flagged lower bound is quoted \
         beside it. Documentation carried as data.",
    ),
];

fn core_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Production code of a source file (comments and every `#[cfg(test)]` item stripped):
/// the one scanner every structure test shares, `support/production_code.rs`.
#[path = "support/production_code.rs"]
mod production_code;
use production_code::production_code;

/// Production files under a source root (test-gated modules dropped): `support/production_files.rs`.
#[path = "support/production_files.rs"]
mod production_files;
use production_files::engine_production_files;

#[test]
fn no_module_outside_the_vendor_region_names_a_vendor() {
    let files = engine_production_files(&core_src().join("../.."));

    let mut leaking = Vec::new();
    for (rel, path) in files {
        // `trackers/` is the vendor region. Test modules (vendor fixtures such as recorded Neon
        // sessions) never reach here: production_files drops them.
        if rel.starts_with("trackers/") || rel == "trackers.rs" {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("readable source");
        let code = production_code(&rel, &source).to_lowercase();
        if VENDOR_TOKENS.iter().any(|t| code.contains(t)) {
            leaking.push(rel);
        }
    }

    let allowed: Vec<&str> = ALLOWED.iter().map(|(f, _)| *f).collect();

    let unexpected: Vec<_> = leaking.iter().filter(|f| !allowed.contains(&f.as_str())).collect();
    assert!(
        unexpected.is_empty(),
        "vendor code leaked out of `trackers/` into: {unexpected:?}\n\
         The engine must reach a tracker through `device::Tracker` and read its \
         facts from `device::TrackerSpec`. If this file genuinely needs a vendor \
         fact, add it to `TrackerSpec` and read it through `trackers::spec_for`.",
    );

    let stale: Vec<_> = allowed.iter().filter(|f| !leaking.contains(&(*f).to_string())).collect();
    assert!(
        stale.is_empty(),
        "these files no longer name a vendor; drop them from ALLOWED in this \
         test, which is how the remaining work is tracked: {stale:?}",
    );
}
