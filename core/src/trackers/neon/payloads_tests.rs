use super::*;

fn push_be_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_be_bytes());
}


/// Small coordinates are pixels, not normalised: (1.0, 1.0) px must not be rescaled to (1600, 1200).
#[test]
fn parse_gaze_small_pixel_coords_are_not_rescaled() {
    let mut buf = Vec::new();
    push_be_f32(&mut buf, 1.0);
    push_be_f32(&mut buf, 1.0);
    buf.push(255);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("parse");
    assert!((g.x_px - 1.0).abs() < 1e-6, "x was rescaled: {}", g.x_px);
    assert!((g.y_px - 1.0).abs() < 1e-6, "y was rescaled: {}", g.y_px);
    assert!(g.valid);
    assert!((g.x_norm - 1.0 / 1600.0).abs() < 1e-9);
    assert!((g.y_norm - 1.0 / 1200.0).abs() < 1e-9);
}

/// 17 bytes is `!ffBff`: bytes 0-7 are not a binocular point, so the sample is dropped (vendor `data_class_by_raw_len`).
#[test]
fn parse_gaze_refuses_the_dual_monocular_payload() {
    let mut buf = Vec::new();
    push_be_f32(&mut buf, 700.0); // left.x
    push_be_f32(&mut buf, 500.0); // left.y
    buf.push(255); // worn: same offset as every other variant
    push_be_f32(&mut buf, 900.0); // right.x
    push_be_f32(&mut buf, 505.0); // right.y
    assert_eq!(buf.len(), 17);
    assert_eq!(
        parse_gaze_payload(&buf, 1600, 1200).unwrap_err(),
        GazeRefusal::UnsupportedVariant,
        "left-eye gaze must not be emitted as if it were binocular, and the \
         reason must be distinguishable from a corrupt packet; the remedy \
         for one is a firmware update and for the other is nothing"
    );
}

/// Longer variants (25 / 65 / 89 / 105) keep the binocular point in bytes 0-7 and `worn` at byte 8.
#[test]
fn parse_gaze_reads_the_binocular_prefix_of_longer_variants() {
    for extra in [16usize, 56, 80, 96] {
        let mut buf = Vec::new();
        push_be_f32(&mut buf, 640.0);
        push_be_f32(&mut buf, 480.0);
        buf.push(255);
        buf.extend(std::iter::repeat_n(0u8, extra));
        let len = buf.len();
        let g = parse_gaze_payload(&buf, 1600, 1200)
            .unwrap_or_else(|e| panic!("{len}-byte payload should parse: {e:?}"));
        assert!((g.x_px - 640.0).abs() < 1e-6, "{len}-byte payload");
        assert!((g.y_px - 480.0).abs() < 1e-6, "{len}-byte payload");
        assert!(g.valid, "{len}-byte payload");
    }
}

#[test]
fn parse_gaze_pixel_input_kept_as_pixels() {
    let mut buf = Vec::new();
    push_be_f32(&mut buf, 800.0);
    push_be_f32(&mut buf, 600.0);
    buf.push(0);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("parse");
    assert!((g.x_px - 800.0).abs() < 1e-3);
    assert!((g.y_px - 600.0).abs() < 1e-3);
    assert!(!g.valid);
    assert!((g.x_norm - 0.5).abs() < 1e-6);
    assert!((g.y_norm - 0.5).abs() < 1e-6);
}

#[test]
fn parse_gaze_rejects_short_payload() {
    assert_eq!(
        parse_gaze_payload(&[0u8; 8], 1600, 1200).unwrap_err(),
        GazeRefusal::Unusable
    );
}

#[test]
fn parse_gaze_rejects_nan_inputs() {
    let mut buf = Vec::new();
    push_be_f32(&mut buf, f32::NAN);
    push_be_f32(&mut buf, 0.0);
    buf.push(0);
    assert_eq!(
        parse_gaze_payload(&buf, 1600, 1200).unwrap_err(),
        GazeRefusal::Unusable
    );
}


/// A `!ffB`-prefixed payload of `len` bytes: gaze (640, 480), worn, then f32 `i` (at byte
/// `9 + 4i`) reading `1000 + i`. A read one field off returns a decoy.
fn variant(len: usize) -> Vec<u8> {
    assert_eq!((len - 9) % 4, 0, "every variant is `!ffB` plus whole f32s");
    let mut buf = Vec::new();
    push_be_f32(&mut buf, 640.0);
    push_be_f32(&mut buf, 480.0);
    buf.push(255);
    for i in 0..(len - 9) / 4 {
        push_be_f32(&mut buf, 1000.0 + i as f32);
    }
    assert_eq!(buf.len(), len);
    buf
}

fn put_be_f32(buf: &mut [u8], at: usize, v: f32) {
    buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// Vendor layouts: 65 B is `!ffB` + 14 f32 (seven per eye); 89 B appends top angle, bottom angle, aperture per eye (apertures at 73 and 85); 105 B appends monocular gaze points at 89..105.
#[test]
fn eye_state_is_read_at_the_vendor_offsets_of_each_variant() {
    for len in [65usize, 89, 105] {
        let mut buf = variant(len);
        if len >= 89 {
            put_be_f32(&mut buf, 73, 9.75); // eyelid_aperture_left
            put_be_f32(&mut buf, 85, 10.25); // eyelid_aperture_right
        }
        let g = parse_gaze_payload(&buf, 1600, 1200)
            .unwrap_or_else(|e| panic!("{len} B should parse: {e:?}"));
        assert!((g.x_px - 640.0).abs() < 1e-6 && (g.y_px - 480.0).abs() < 1e-6, "{len} B");
        assert!(g.valid, "{len} B");
        let aperture = (len >= 89).then_some([9.75, 10.25]);
        assert_eq!(g.eye.eyelid_aperture_mm, aperture, "{len} B");
    }
}

/// Below 65 B there is no eye state.
#[test]
fn short_variants_carry_no_eye_state() {
    for len in [9usize, 25] {
        let g = parse_gaze_payload(&variant(len), 1600, 1200)
            .unwrap_or_else(|e| panic!("{len} B should parse: {e:?}"));
        assert_eq!(g.eye.eyelid_aperture_mm, None, "{len} B");
    }
}

/// A non-finite aperture drops the pair only: the gaze point still parses and `valid` is unmoved.
#[test]
fn a_non_finite_eye_value_drops_only_its_pair() {
    let mut buf = variant(89);
    put_be_f32(&mut buf, 37, f32::NAN); // a 65 B field, not read
    put_be_f32(&mut buf, 73, 9.75);
    put_be_f32(&mut buf, 85, 10.25);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert_eq!(g.eye.eyelid_aperture_mm, Some([9.75, 10.25]));

    let mut buf = variant(105);
    put_be_f32(&mut buf, 73, f32::INFINITY); // eyelid_aperture_left
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert_eq!(g.eye.eyelid_aperture_mm, None);
    assert!(g.valid);
}

/// Pupil diameter is the first f32 of each eye's seven: left at 9, right at 37, mm, in every payload of 65 B or longer. Each eye is read on its own, 0 and negatives kept as sent; gaze, `valid` and aperture are unchanged by the read.
#[test]
fn pupil_diameter_is_read_per_eye_from_eye_state_payloads() {
    for len in [65usize, 89, 105, 121] {
        let mut buf = variant(len);
        put_be_f32(&mut buf, 9, 3.25);
        put_be_f32(&mut buf, 37, 3.75);
        let g = parse_gaze_payload(&buf, 1600, 1200)
            .unwrap_or_else(|e| panic!("{len} B should parse: {e:?}"));
        assert_eq!(g.eye.pupil_diameter_mm, [Some(3.25), Some(3.75)], "{len} B");
        assert!(g.valid, "{len} B");
        assert!((g.x_px - 640.0).abs() < 1e-6 && (g.y_px - 480.0).abs() < 1e-6, "{len} B");
        // Decoys at the aperture offsets (`variant`): unchanged by the pupil read.
        let aperture = (len >= 89).then_some([1016.0, 1019.0]);
        assert_eq!(g.eye.eyelid_aperture_mm, aperture, "{len} B");
    }
    for len in [9usize, 25] {
        let g = parse_gaze_payload(&variant(len), 1600, 1200).expect("short variants parse");
        assert_eq!(g.eye.pupil_diameter_mm, [None, None], "{len} B");
    }

    // Left eye occluded: NaN there, the right eye stays.
    let mut buf = variant(105);
    put_be_f32(&mut buf, 9, f32::NAN);
    put_be_f32(&mut buf, 37, 3.4);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert_eq!(g.eye.pupil_diameter_mm, [None, Some(3.4)]);
    assert!(g.valid);
    assert_eq!(g.eye.eyelid_aperture_mm, Some([1016.0, 1019.0]));

    // Right eye infinite: the left stays.
    put_be_f32(&mut buf, 9, 3.1);
    put_be_f32(&mut buf, 37, f32::INFINITY);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert_eq!(g.eye.pupil_diameter_mm, [Some(3.1), None]);

    // A finite 0 or negative is recorded as sent, never dropped.
    put_be_f32(&mut buf, 9, 0.0);
    put_be_f32(&mut buf, 37, -1.5);
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert_eq!(g.eye.pupil_diameter_mm, [Some(0.0), Some(-1.5)]);

    // Not worn: the pupil is still recorded and `valid` still follows the worn byte only.
    buf[8] = 0;
    let g = parse_gaze_payload(&buf, 1600, 1200).expect("gaze is finite");
    assert!(!g.valid);
    assert_eq!(g.eye.pupil_diameter_mm, [Some(0.0), Some(-1.5)]);
}

/// Parse cost of the longest variant (105 B), ns per payload over 1e6 parses.
#[test]
#[ignore = "timing report: cargo test --release --lib parse_cost_report -- --ignored --nocapture"]
fn parse_cost_report() {
    let buf = variant(105);
    let n = 1_000_000u32;
    let start = std::time::Instant::now();
    for _ in 0..n {
        let g = parse_gaze_payload(std::hint::black_box(&buf), 1600, 1200);
        std::hint::black_box(g).ok();
    }
    let ns = start.elapsed().as_nanos() as f64 / f64::from(n);
    println!("neon 105 B parse: {ns:.2} ns/payload");
}

/// Live advice fires exactly where the export sidecar says "no pupil" (`carries_eye_state`), read through the trait the engine calls; refused lengths get their own remedy, not this one.
#[test]
fn eye_state_advice_only_for_payloads_without_eye_state() {
    use crate::device::Tracker;
    use crate::trackers::neon::NeonDriver;
    let advice = <NeonDriver as Tracker>::payload_advice;
    for len in [9, 25] {
        let text = advice(len).expect("no eye state: advised");
        for needle in ["Compute eye state", "Neon Companion app", "pupil diameter"] {
            assert!(text.contains(needle), "{len} B advice names {needle:?}: {text}");
        }
    }
    for len in [65, 89, 105, 17, 8] {
        assert_eq!(advice(len), None, "{len} B");
    }
    for len in [9usize, 25, 65, 89, 105] {
        assert!(parse_gaze_payload(&variant(len), 1600, 1200).is_ok(), "{len} B is accepted");
        assert_eq!(
            advice(len).is_some(),
            !carries_eye_state(u32::try_from(len).unwrap()),
            "{len} B: live advice and export sidecar agree"
        );
    }
    for len in 0..=120usize {
        if advice(len).is_some() {
            assert!(parse_gaze_payload(&vec![0u8; len], 1600, 1200).is_ok(), "{len} B advised but refused");
        }
    }
}
