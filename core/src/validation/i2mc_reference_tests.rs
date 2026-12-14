//! The port against I2MC_Python itself, stage by stage.
//!
//! `core/tests/fixtures/i2mc_reference.json` is what the reference (I2MC 2.2.8) returned on synthetic traces at every supported rate; `tools/i2mc_reference.py` regenerates it. Each stage is fed the reference's own input for that stage, so a mismatch names the stage that differs. The weighting and fixation stages ran with the reference's random 2-means replaced by a port of [`kmeans2_labels`] (see the script); the 2-means is compared on its own, on windows whose partition is unique. Besides hand-written traces, every stage runs on random gap patterns, some runs left unbridged for the weighting to skip; `steffen_interp` is compared on random tables (reference search start corrected, see the script).

use serde::Deserialize;

use super::*;
use crate::clock::DeviceTime;

#[derive(Deserialize)]
struct Reference {
    edge_samples: usize,
    par: Par,
    cases: Vec<Case>,
    kmeans: Vec<KmeansCase>,
    steffen: Vec<SteffenCase>,
}

#[derive(Deserialize)]
struct SteffenCase {
    x: Vec<f64>,
    y: Vec<f64>,
    q: Vec<f64>,
    yi: Vec<f64>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct Par {
    maxdisp: f64,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    ts: Vec<f64>,
    x: Vec<Option<f64>>,
    y: Vec<Option<f64>>,
    lost: Vec<bool>,
    window_n: usize,
    step_n: usize,
    interp_gap_n: usize,
    downsamples: Vec<usize>,
    interp_x: Vec<Option<f64>>,
    interp_y: Vec<Option<f64>>,
    interp_missing: Vec<bool>,
    weights: Vec<Option<f64>>,
    /// `None` where the reference's is NaN (no weights).
    cutoff: Option<f64>,
    fix_start: Vec<usize>,
    fix_end: Vec<usize>,
    fix_dur_ms: Vec<f64>,
    fix_x: Vec<f64>,
    fix_y: Vec<f64>,
}

#[derive(Deserialize)]
struct KmeansCase {
    pts: Vec<(f64, f64)>,
    labels: Vec<u8>,
}

fn reference() -> Reference {
    serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/i2mc_reference.json"))).expect("fixture parses")
}

fn nan(v: &[Option<f64>]) -> Vec<f64> {
    v.iter().map(|o| o.unwrap_or(f64::NAN)).collect()
}

/// Equal as the reference would print them: both NaN, or within `tol`
/// relative to the magnitude.
fn same(a: f64, b: f64, tol: f64) -> bool {
    (a.is_nan() && b.is_nan()) || (a - b).abs() <= tol * a.abs().max(b.abs()).max(1.0)
}

fn samples(c: &Case) -> Vec<GazeSampleMm> {
    (0..c.ts.len())
        .map(|i| GazeSampleMm {
            surface: 0,
            device_ts: DeviceTime(c.ts[i]),
            x_mm: c.x[i].unwrap_or(f64::NAN),
            y_mm: c.y[i].unwrap_or(f64::NAN),
            distance_mm: if c.lost[i] { f64::NAN } else { 600.0 },
            r_obj_to_cam: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            t_obj_to_cam: [0.0, 0.0, 600.0],
            lost: c.lost[i],
        })
        .collect()
}

/// The reference's gates: poster mm at the 600 mm the fixtures are posed at.
/// [`Gate::Flat`] is monotone in mm, so this is its comparison exactly.
fn flat(maxdisp_mm: f64) -> DispGate<'static> {
    DispGate { gate: Gate::Flat(GV_DESIGN_DISTANCE_MM), seg: &[], max_deg: deg_at_design_distance(maxdisp_mm) }
}

fn own_rate(samples: &[GazeSampleMm]) -> GazeRate {
    GazeRate::of_samples(samples)
}

fn flat_classify(samples: &[GazeSampleMm]) -> Vec<Fixation> {
    classify_with(samples, std::slice::from_ref(&(0..samples.len())), &I2mcConfig::default(), &own_rate(samples), Gate::Flat(GV_DESIGN_DISTANCE_MM))
}

/// The one documented deviation (module docs): a missing run starting
/// exactly `edgeSampInterp` samples into the data, which the reference's
/// off-by-one leaves unbridged. Compared by the assertion naming it.
const EDGE_DEVIATION: &str = "loss_at_edge_200hz";

fn report(stage: &str, diffs: &[String]) {
    assert!(diffs.is_empty(), "{stage} differs from I2MC_Python:\n{}", diffs.join("\n"));
}

#[test]
fn interpolation_matches_the_reference() {
    let r = reference();
    let mut diffs = Vec::new();
    for c in r.cases.iter().filter(|c| c.name != EDGE_DEVIATION) {
        let (mut xs, mut ys) = (nan(&c.x), nan(&c.y));
        let mut missing = c.lost.clone();
        interpolate_gaps(&mut xs, &mut ys, &mut missing, c.interp_gap_n, r.edge_samples, flat(r.par.maxdisp));
        let (rx, ry) = (nan(&c.interp_x), nan(&c.interp_y));
        let bad: Vec<usize> = (0..xs.len())
            .filter(|&i| missing[i] != c.interp_missing[i] || !same(xs[i], rx[i], 1e-12) || !same(ys[i], ry[i], 1e-12))
            .collect();
        if !bad.is_empty() {
            diffs.push(format!("{}: {} samples, first at {} (port missing {}, reference {})",
                c.name, bad.len(), bad[0], missing[bad[0]], c.interp_missing[bad[0]]));
        }
    }
    report("interpolation", &diffs);
}

#[test]
fn transition_weights_match_the_reference() {
    let r = reference();
    let mut diffs = Vec::new();
    for c in &r.cases {
        let (xs, ys) = (nan(&c.interp_x), nan(&c.interp_y));
        let w = two_cluster_weighting(&xs, &ys, &c.interp_missing, c.window_n, c.step_n, &c.downsamples);
        let rw = nan(&c.weights);
        let cutoff = weight_cutoff(rw.iter(), 2.0);
        let agree = match (cutoff, c.cutoff) {
            (Some(p), Some(r)) => same(p, r, 1e-12),
            (p, r) => p == r,
        };
        if !agree {
            diffs.push(format!("{}: cutoff port {cutoff:?}, reference {:?}", c.name, c.cutoff));
        }
        let bad: Vec<usize> = (0..w.len()).filter(|&i| !same(w[i], rw[i], 1e-12)).collect();
        if !bad.is_empty() {
            diffs.push(format!("{}: {} of {} weights, first at {} (port {}, reference {})",
                c.name, bad.len(), w.len(), bad[0], w[bad[0]], rw[bad[0]]));
        }
    }
    report("transition weighting", &diffs);
}

#[test]
fn steffen_matches_the_reference() {
    for (k, c) in reference().steffen.iter().enumerate() {
        let yi = steffen_interp(&c.x, &c.y, &c.q);
        for (j, (&got, &want)) in yi.iter().zip(&c.yi).enumerate() {
            assert!(same(got, want, 1e-12), "table {k} query {} : port {got}, reference {want}", c.q[j]);
        }
    }
}

/// The sample counts the port derives from the configured times, against
/// the reference's (`int(t·f)` for the window and step, Python `round`, half
/// to even, for the interpolation limit).
#[test]
fn sample_counts_match_the_reference() {
    let r = reference();
    let cfg = I2mcConfig::default();
    let mut diffs = Vec::new();
    for c in &r.cases {
        let freq = own_rate(&samples(c)).classifier_hz;
        let counts = sample_counts(&cfg, freq);
        let factors = effective_factors(&cfg.downsample_factors, freq, counts.0);
        if counts != (c.window_n, c.step_n, c.interp_gap_n) || factors != c.downsamples {
            diffs.push(format!("{} at {freq} Hz: port window/step/interp {counts:?} factors {factors:?}, reference {:?} {:?}",
                c.name, (c.window_n, c.step_n, c.interp_gap_n), c.downsamples));
        }
    }
    report("sample counts", &diffs);
}

#[test]
fn fixations_match_the_reference() {
    let r = reference();
    let mut diffs = Vec::new();
    for c in r.cases.iter().filter(|c| c.name != EDGE_DEVIATION) {
        let fx = flat_classify(&samples(c));
        let port: Vec<(usize, usize)> = fx.iter().map(|f| (f.start_idx, f.end_idx)).collect();
        let refr: Vec<(usize, usize)> = c.fix_start.iter().copied().zip(c.fix_end.iter().copied()).collect();
        if port != refr {
            diffs.push(format!("{}: port {port:?}, reference {refr:?} (cutoff {:?})", c.name, c.cutoff));
            continue;
        }
        for (k, f) in fx.iter().enumerate() {
            // Stamps near 1.77e9 s resolve to 2.4e-4 ms in f64, in both
            // implementations: durations agree to that, not better.
            if (f.duration_ms - c.fix_dur_ms[k]).abs() > 1e-3 || !same(f.pos_x_mm, c.fix_x[k], 1e-12) || !same(f.pos_y_mm, c.fix_y[k], 1e-12) {
                diffs.push(format!("{} fixation {k}: port ({:.6} ms, {:.6}, {:.6}), reference ({:.6} ms, {:.6}, {:.6})",
                    c.name, f.duration_ms, f.pos_x_mm, f.pos_y_mm, c.fix_dur_ms[k], c.fix_x[k], c.fix_y[k]));
            }
        }
    }
    report("fixations", &diffs);
}

/// The production gate (angles under each sample's head-on 600 mm pose) on
/// the same cases: it differs from the flat one only off axis, where a
/// millimetre subtends less (about 1 % at 60 mm off the axis), so every case
/// keeps the reference's fixations. A head-on check only: it says nothing
/// about a tilt, which the tilted tests in `i2mc.rs` cover.
#[test]
fn the_angular_gate_keeps_every_reference_fixation() {
    let r = reference();
    let mut diffs = Vec::new();
    for c in r.cases.iter().filter(|c| c.name != EDGE_DEVIATION) {
        let port: Vec<(usize, usize)> = { let s = samples(c); classify(&s, &I2mcConfig::default(), &own_rate(&s)) }.iter().map(|f| (f.start_idx, f.end_idx)).collect();
        let refr: Vec<(usize, usize)> = c.fix_start.iter().copied().zip(c.fix_end.iter().copied()).collect();
        if port != refr {
            diffs.push(format!("{}: angular {port:?}, reference {refr:?}", c.name));
        }
    }
    report("fixations under the angular gate", &diffs);
}

/// On two separated blobs the 2-means partition is unique, so the
/// deterministic init must find the one the reference's random init finds.
#[test]
fn two_means_labels_match_the_reference_on_separated_blobs() {
    let r = reference();
    for (k, c) in r.kmeans.iter().enumerate() {
        let mut l = kmeans2_labels(&c.pts);
        if l[0] != 0 {
            l.iter_mut().for_each(|v| *v = 1 - *v);
        }
        assert_eq!(l, c.labels, "window {k}");
    }
}

/// Windows end before the last sample (`while eind < n`, as the reference), so its weight is NaN and no fixation ends on it, in the port or the reference: the end extension is always the next sample's time; the reference's previous-step fallback at the end of data is never reached.
#[test]
fn no_fixation_ends_on_the_last_sample() {
    let r = reference();
    for c in &r.cases {
        let s = samples(c);
        assert!(c.fix_end.iter().all(|&e| e + 1 < s.len()), "{}: reference", c.name);
        assert!(flat_classify(&s).iter().all(|f| f.end_idx + 1 < s.len()), "{}: port", c.name);
        let segs = weigh(&s, &I2mcConfig::default(), own_rate(&s).classifier_hz, Gate::Flat(GV_DESIGN_DISTANCE_MM));
        assert!(segs.iter().all(|sd| sd.weights.last().is_some_and(|w| w.is_nan())), "{}: last weight", c.name);
    }
}

/// No fixation ends on a segment's last sample, so an end always extends to
/// the next sample's stamp (the CSV row end), never by one interval or the
/// last step. Jittering the last sample, with a rate and without (interval 0),
/// moves only a fixation ending just before it, by exactly the jitter.
#[test]
fn a_fixation_end_extends_to_the_next_sample_with_or_without_rate() {
    let r = reference();
    for c in r.cases.iter().filter(|c| c.name != EDGE_DEVIATION) {
        let mut s = samples(c);
        let n = s.len();
        let step = s[n - 1].device_ts.0 - s[n - 2].device_ts.0;
        let shift_ms = 0.37 * step * 1000.0;
        s[n - 1].device_ts = DeviceTime(s[n - 2].device_ts.0 + 1.37 * step);
        let rate = own_rate(&s);
        let no_rate = GazeRate { hz: None, classifier_hz: rate.classifier_hz };
        for (label, rt) in [("rate", &rate), ("no rate", &no_rate)] {
            let fx = classify_with(&s, std::slice::from_ref(&(0..n)), &I2mcConfig::default(), rt, Gate::Flat(GV_DESIGN_DISTANCE_MM));
            assert_eq!(fx.len(), c.fix_dur_ms.len(), "{} {label}", c.name);
            for (f, d) in fx.iter().zip(&c.fix_dur_ms) {
                let want = if f.end_idx + 2 == n { d + shift_ms } else { *d };
                assert!((f.duration_ms - want).abs() <= 1e-3, "{} {label}: {} vs {want}", c.name, f.duration_ms);
            }
        }
    }
}

/// The deviation itself: the reference leaves the run at `edgeSampInterp`
/// missing and starts the first fixation after it; the port bridges it and
/// starts the fixation at the first sample. Everything after agrees.
#[test]
fn a_run_starting_at_the_edge_window_is_the_one_documented_deviation() {
    let r = reference();
    let c = r.cases.iter().find(|c| c.name == EDGE_DEVIATION).expect("case present");
    let (mut xs, mut ys) = (nan(&c.x), nan(&c.y));
    let mut missing = c.lost.clone();
    interpolate_gaps(&mut xs, &mut ys, &mut missing, c.interp_gap_n, r.edge_samples, flat(r.par.maxdisp));
    let run: Vec<usize> = (0..c.lost.len()).filter(|&i| c.lost[i]).collect();
    assert_eq!(run.first(), Some(&r.edge_samples), "the run starts at the edge window");
    assert!(run.iter().all(|&i| c.interp_missing[i] && !missing[i]), "reference leaves it, port bridges it");
    let fx = flat_classify(&samples(c));
    let port: Vec<(usize, usize)> = fx.iter().map(|f| (f.start_idx, f.end_idx)).collect();
    assert_eq!(port[0].0, 0);
    assert_eq!(c.fix_start[0], run.last().unwrap() + 1);
    assert_eq!(&port[..], &[(0, c.fix_end[0]), (c.fix_start[1], c.fix_end[1])]);
}
