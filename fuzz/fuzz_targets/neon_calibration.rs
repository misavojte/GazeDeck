#![no_main]

use gazedeck_core::trackers::fuzz_target::FuzzTarget;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    FuzzTarget::NeonCalibration.run(data);
});
