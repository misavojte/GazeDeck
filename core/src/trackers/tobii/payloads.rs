//! Tobii Pro Glasses 3 RTSP payload parser: the gaze media is a JSON text stream, one object per RTP packet. `gaze2d: [x, y]` is in normalised scene-camera coordinates [0, 1] (origin top-left), multiplied by `(W, H)` onto the H.264 frame as delivered, lens distortion included (`tobii/glasses3-pylib` `examples/streamgazertsp.py:42-46`).
//!
//! With no eyes detected `gaze2d` is absent (`g3pycontroller/__main__.py:550`): we emit a `valid: false` packet so the pipeline still gets a timestamp tick.
//!
//! The G3 has no wear detection and no eye-openness signal, so presence of `gaze2d` is all it can say: a blink, a pupil-detection failure and glasses on a table look alike (unlike the Neon's `worn` byte). `valid` means only that an estimate is available; the difference is a stated limitation, never a guess made here.
//!
//! Pupil diameter (`eyeleft`/`eyeright.pupildiameter`, mm) is read per eye into `RawGaze::eye`, recorded only, never a gate. An eye that is absent, not an object, or whose `pupildiameter` is absent, null, not a number or not finite once cast to f32 gives `None` for that eye and never refuses the sample: the lenient visitors consume what they reject, so the rest of the payload parses. The other 3D fields (`gaze3d`, `gazeorigin`, `gazedirection`) are skipped. The G3 has no eyelid aperture.

use std::fmt;

use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;

use crate::device::{EyeState, RawGaze};
use crate::telemetry::GazeRefusal;

#[derive(Debug, Deserialize)]
struct TobiiGazeJson {
    /// `[x, y]` in normalised scene-camera coordinates [0, 1]; absent when no gaze is detected.
    gaze2d: Option<[f64; 2]>,
    /// Pupil diameter of each eye, already reduced from the eye object. `default` is load-bearing: with `deserialize_with` serde treats a missing key as an error, and `{}` (a blink) would be refused.
    #[serde(default, deserialize_with = "eye_pupil")]
    eyeleft: Option<f32>,
    #[serde(default, deserialize_with = "eye_pupil")]
    eyeright: Option<f32>,
}

/// An eye object's `pupildiameter`, or `None` for anything else, consumed whole.
fn eye_pupil<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f32>, D::Error> {
    d.deserialize_any(Lenient { number: false })
}

/// The visitor for both levels: `number: false` reads an eye object, `number: true` its `pupildiameter`. A wrong-shaped value is `None`, never an error; a rejected sequence or map is drained with `IgnoredAny` so the parser is left after it (stopping partway would fail the whole payload).
struct Lenient {
    number: bool,
}

impl Lenient {
    /// Cast first, then check: `1e39` is a finite f64 and `inf` as f32.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn number(self, v: f64) -> Option<f32> {
        if self.number { Some(v as f32).filter(|p| p.is_finite()) } else { None }
    }
}

/// An eye object's key: only `pupildiameter` is read, so no key is allocated.
enum EyeKey {
    PupilDiameter,
    Other,
}

impl<'de> Deserialize<'de> for EyeKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl Visitor<'_> for KeyVisitor {
            type Value = EyeKey;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an eye object key")
            }
            fn visit_str<E>(self, v: &str) -> Result<EyeKey, E> {
                Ok(if v == "pupildiameter" { EyeKey::PupilDiameter } else { EyeKey::Other })
            }
        }
        d.deserialize_identifier(KeyVisitor)
    }
}

impl<'de> Visitor<'de> for Lenient {
    type Value = Option<f32>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any JSON value")
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }
    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(self.number(v as f64))
    }
    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(self.number(v as f64))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(self.number(v))
    }
    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut pupil = None;
        while let Some(key) = map.next_key::<EyeKey>()? {
            match key {
                EyeKey::PupilDiameter if !self.number => {
                    pupil = map.next_value_seed(LenientSeed)?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(if self.number { None } else { pupil })
    }
}

struct LenientSeed;

impl<'de> serde::de::DeserializeSeed<'de> for LenientSeed {
    type Value = Option<f32>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<f32>, D::Error> {
        d.deserialize_any(Lenient { number: true })
    }
}

/// Parse a Tobii G3 gaze RTP payload (JSON) into a [`GazeSample`]. Malformed JSON returns `Err(GazeRefusal::Unusable)` so the driver counts it into the footer (else a firmware schema change would give an undiagnosable `gazes: 0` session, as on the Neon). Absent `gaze2d` or a non-finite coordinate is not a refusal: a `valid=false` packet at the image centre keeps the timestamp tick.
///
/// Undistortion, normalisation order, timestamping and sequencing are the engine's ([`crate::device::gaze_stage::GazeStage`]); this is a pure function of the payload.
pub(crate) fn parse_gaze_payload(
    data: &[u8],
    scene_w_px: u32,
    scene_h_px: u32,
) -> Result<RawGaze, GazeRefusal> {
    let raw: TobiiGazeJson =
        serde_json::from_slice(data).map_err(|_| GazeRefusal::Unusable)?;

    let gaze = match raw.gaze2d {
        Some([nx, ny]) if nx.is_finite() && ny.is_finite() => {
            RawGaze::from_normalised(nx, ny, true, scene_w_px, scene_h_px)
        }
        // No gaze estimate (blink, pupil-detection failure, glasses off: the G3 does not distinguish them): image centre, so a consumer ignoring `valid` gets no stale value.
        _ => RawGaze::from_normalised(0.5, 0.5, false, scene_w_px, scene_h_px),
    };
    // Recorded, never a gate: an eye's pupil is kept even on a `valid=false` tick.
    Ok(RawGaze {
        eye: EyeState { eyelid_aperture_mm: None, pupil_diameter_mm: [raw.eyeleft, raw.eyeright] },
        ..gaze
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_gaze_sample_to_pixels() {
        let json = br#"{"gaze2d":[0.25,0.5],"gaze3d":[10.0,20.0,500.0]}"#;
        let pkt = parse_gaze_payload(json, 1920, 1080)
            .expect("should parse");
        assert!((pkt.x_px - 480.0).abs() < 1e-9);
        assert!((pkt.y_px - 540.0).abs() < 1e-9);
        assert!((pkt.x_norm - 0.25).abs() < 1e-9);
        assert!((pkt.y_norm - 0.5).abs() < 1e-9);
        assert!(pkt.valid);
    }

    #[test]
    fn missing_gaze2d_yields_invalid_at_image_centre() {
        // When pupil isn't detected Tobii sends an object without gaze2d.
        let json = br"{}";
        let pkt = parse_gaze_payload(json, 1920, 1080)
            .expect("empty object is valid JSON, must still produce a packet");
        assert!(!pkt.valid);
        assert!((pkt.x_px - 960.0).abs() < 1e-9);
        assert!((pkt.y_px - 540.0).abs() < 1e-9);
    }

    #[test]
    fn non_finite_coords_treated_as_invalid() {
        let json = br#"{"gaze2d":[NaN,0.5]}"#;
        // serde_json rejects bare NaN: malformed JSON, refused as Unusable and counted.
        let err = parse_gaze_payload(json, 1920, 1080)
            .expect_err("bare NaN is malformed JSON");
        assert_eq!(err, GazeRefusal::Unusable);
    }

    #[test]
    fn malformed_json_is_refused_as_unusable() {
        let err = parse_gaze_payload(b"not json", 1920, 1080)
            .expect_err("not JSON at all");
        assert_eq!(err, GazeRefusal::Unusable);
    }

    #[test]
    fn ignores_unknown_fields() {
        // Tobii sends gaze3d, eyeleft, eyeright too -- we must accept those.
        let json = br#"{"gaze2d":[0.0,0.0],"eyeleft":{"pupildiameter":3.5}}"#;
        let pkt = parse_gaze_payload(json, 1920, 1080)
            .expect("must accept extra fields");
        assert!(pkt.valid);
        assert!((pkt.x_px - 0.0).abs() < 1e-9);
        assert!((pkt.y_px - 0.0).abs() < 1e-9);
    }
    fn pupils(json: &[u8]) -> [Option<f32>; 2] {
        parse_gaze_payload(json, 1920, 1080)
            .unwrap_or_else(|e| panic!("{e:?} for {}", String::from_utf8_lossy(json)))
            .eye
            .pupil_diameter_mm
    }

    /// Per eye, mm, as sent; anything not a finite number in an eye object is `None` for that eye only, never a refusal.
    #[test]
    fn pupil_diameter_is_read_per_eye() {
        let full = br#"{"gaze2d":[0.5,0.5],"gaze3d":[1,2,3],"eyeleft":{"gazeorigin":[1,2,3],"gazedirection":[0,0,1],"pupildiameter":3.41},"eyeright":{"gazeorigin":[1,2,3],"pupildiameter":3.38,"gazedirection":[0,0,1]}}"#;
        assert_eq!(pupils(full), [Some(3.41), Some(3.38)]);
        assert_eq!(pupils(br#"{"gaze2d":[0.5,0.5],"eyeright":{"pupildiameter":3}}"#), [None, Some(3.0)]);
        for left in [
            r#""eyeleft":{},"#,
            r#""eyeleft":{"gazeorigin":[1,2,3]},"#,
            r#""eyeleft":{"pupildiameter":null},"#,
            r#""eyeleft":{"pupildiameter":"3.4"},"#,
            r#""eyeleft":{"pupildiameter":[3.4,{"a":[1]}]},"#,
            r#""eyeleft":{"pupildiameter":{"mm":3.4}},"#,
            r#""eyeleft":{"pupildiameter":true},"#,
            r#""eyeleft":{"pupildiameter":1e39},"#,
            r#""eyeleft":"open","#,
            r#""eyeleft":3.4,"#,
            r#""eyeleft":true,"#,
            r#""eyeleft":null,"#,
            r#""eyeleft":[1,[2,{"pupildiameter":3}]],"#,
            "",
        ] {
            let json = format!(r#"{{"gaze2d":[0.5,0.5],{left}"eyeright":{{"pupildiameter":3.5}}}}"#);
            let g = parse_gaze_payload(json.as_bytes(), 1920, 1080)
                .unwrap_or_else(|e| panic!("{e:?}: an eye must never refuse the sample: {json}"));
            assert_eq!(g.eye.pupil_diameter_mm, [None, Some(3.5)], "{json}");
            assert!(g.valid, "{json}");
        }
        // 0 and negative values are kept as sent; -0.0 and an underflow to 0 are finite.
        assert_eq!(pupils(br#"{"eyeleft":{"pupildiameter":0},"eyeright":{"pupildiameter":-1.5}}"#), [Some(0.0), Some(-1.5)]);
        assert_eq!(pupils(br#"{"eyeleft":{"pupildiameter":-0.0},"eyeright":{"pupildiameter":1e-46}}"#), [Some(-0.0), Some(0.0)]);
        // Finite as f64, inf as f32: the check runs after the cast.
        assert_eq!(pupils(br#"{"eyeleft":{"pupildiameter":1e39},"eyeright":{"pupildiameter":-1e39}}"#), [None, None]);
        // No gaze2d (a valid=false tick) keeps the eye that reported.
        let g = parse_gaze_payload(br#"{"eyeleft":{"pupildiameter":2.9}}"#, 1920, 1080).expect("no gaze2d is a tick");
        assert!(!g.valid);
        assert_eq!(g.eye.pupil_diameter_mm, [Some(2.9), None]);
        // `{}` stays a valid=false tick with no pupil.
        let g = parse_gaze_payload(b"{}", 1920, 1080).expect("a blink is a tick, not a refusal");
        assert!(!g.valid);
        assert_eq!(g.eye, EyeState::default());
    }

    /// Never a gate: with or without eye objects, every field but `eye` is the same.
    #[test]
    fn eye_objects_change_nothing_but_the_eye_state() {
        let eyes = [
            r#","eyeleft":{"pupildiameter":3.4},"eyeright":{"pupildiameter":3.5}"#,
            r#","eyeleft":{"pupildiameter":1e39},"eyeright":"x""#,
            r#","eyeleft":[1,2,{"a":3}],"eyeright":{"pupildiameter":{"b":[4]}}"#,
            r#","eyeleft":{},"eyeright":null"#,
        ];
        for gaze in [r#""gaze2d":[0.25,0.75]"#, r#""gaze3d":[1,2,3]"#, r#""gaze2d":[0.1,0.2],"gaze3d":[1,2,3]"#] {
            let bare = parse_gaze_payload(format!("{{{gaze}}}").as_bytes(), 1920, 1080).expect("bare parses");
            assert_eq!(bare.eye, EyeState::default());
            for eye in eyes {
                let json = format!("{{{gaze}{eye}}}");
                let g = parse_gaze_payload(json.as_bytes(), 1920, 1080)
                    .unwrap_or_else(|e| panic!("{e:?}: {json}"));
                assert_eq!(
                    (g.x_px, g.y_px, g.x_norm, g.y_norm, g.valid),
                    (bare.x_px, bare.y_px, bare.x_norm, bare.y_norm, bare.valid),
                    "{json}"
                );
                assert_eq!(g.eye.eyelid_aperture_mm, None, "{json}");
            }
        }
    }

    /// Parse cost of a full payload (gaze2d, gaze3d, both eye objects), ns per payload over 1e6 parses.
    #[test]
    #[ignore = "timing report: cargo test --release --lib parse_cost_report -- --ignored --nocapture"]
    fn parse_cost_report() {
        let json = br#"{"gaze2d":[0.4812,0.5237],"gaze3d":[12.31,-20.52,512.04],"eyeleft":{"gazeorigin":[31.02,-5.11,-24.85],"gazedirection":[-0.0421,0.0513,0.9978],"pupildiameter":3.412},"eyeright":{"gazeorigin":[-30.87,-4.96,-25.13],"gazedirection":[0.0612,0.0498,0.9969],"pupildiameter":3.378}}"#;
        let n = 1_000_000u32;
        let start = std::time::Instant::now();
        for _ in 0..n {
            let g = parse_gaze_payload(std::hint::black_box(&json[..]), 1920, 1080);
            std::hint::black_box(g).ok();
        }
        let ns = start.elapsed().as_nanos() as f64 / f64::from(n);
        println!("g3 full payload parse: {ns:.2} ns/payload");
    }
}
