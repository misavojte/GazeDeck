//! `Golden`: the revision guard over the offline analyses' output.
//!
//! Each golden file stores what an analysis wrote for a fixed input; its sidecar `<golden>.revision` stores the revision constant it was blessed at. A golden passes only when its stamp equals the constant and the output is unchanged. So a rule change that moves an output must bump the constant (`FIXATIONS_REVISION`, `DELIVERY_REVISION`), and a bump forces every golden of that constant to be re-stamped. One sidecar per golden, never one shared table: tests run in parallel.
//!
//! `GAZEDECK_BLESS=1` writes a golden whose stamp is below the constant (or missing), changed or not, then fails asking for a rerun. It refuses an output change at an equal stamp ("bump the constant") and any stamp above the constant. A deliberate change to a fixture's input is blessed by deleting that golden and its sidecar first. A shape-only change (a JSON golden that only gains keys, every stored value equal) is re-written at the same revision, so a new report field never reads as a rules change.
//!
//! Outside the guard: rules a fixture does not exercise, app-side inputs, and float output on platforms other than the one blessed on (Windows x86_64): a difference at an equal stamp there is float drift, not a reason to bump.

use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Pass,
    Write,
    /// Bless at an equal stamp when the output only gains JSON keys: write at the same revision.
    ShapeOnly,
    Fail(String),
}

pub(crate) struct Golden;

impl Golden {
    /// The pure rule. `golden` is the stored output, `stamp` its sidecar's revision, `current` the constant named `name`.
    pub(crate) fn judge(
        output: &str,
        golden: Option<&str>,
        stamp: Option<u32>,
        current: u32,
        bless: bool,
        name: &str,
    ) -> Verdict {
        if let Some(s) = stamp.filter(|&s| s > current) {
            return Verdict::Fail(format!(
                "golden blessed at {s}, above {name} {current}: a revision never goes down, raise {name} above {s}"
            ));
        }
        let (Some(golden), Some(stamp)) = (golden, stamp) else {
            return if bless {
                Verdict::Write
            } else {
                Verdict::Fail(format!("no golden or no stamp: bless it at {name} {current} with GAZEDECK_BLESS=1"))
            };
        };
        if stamp < current {
            return if bless {
                Verdict::Write
            } else {
                Verdict::Fail(format!(
                    "golden blessed at {stamp}, {name} is {current}: rerun with GAZEDECK_BLESS=1 to re-stamp every golden of {name}"
                ))
            };
        }
        if output == golden {
            return Verdict::Pass;
        }
        if gains_keys_only(output, golden) {
            return if bless {
                Verdict::ShapeOnly
            } else {
                Verdict::Fail(format!(
                    "new keys only, every stored value equal: a shape change, not a rule; \
                     GAZEDECK_BLESS=1 re-writes it at {name} {current}, do not bump"
                ))
            };
        }
        let why = format!(
            "output changed with {name} unchanged at {current}: a rule change must bump {name} (then bless). \
             If no rule changed and this is not the platform the goldens were blessed on (Windows x86_64), \
             this is float drift: do not bump. Only a deliberate change to the fixture's input (never a rule) \
             is blessed by deleting this golden and its sidecar first"
        );
        Verdict::Fail(if bless { format!("refusing to bless: {why}") } else { why })
    }

    fn stamp_path(golden: &Path) -> PathBuf {
        let mut p = golden.as_os_str().to_owned();
        p.push(".revision");
        PathBuf::from(p)
    }

    /// Check `output` against the golden `file` in `core/tests/fixtures`, blessing under `GAZEDECK_BLESS`. `Err` on every verdict but `Pass` (after writing, for `Write`), so a test checks all its goldens before [`Self::assert_all`] fails it.
    pub(crate) fn check(file: &str, output: &str, current: u32, name: &str) -> Result<(), String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(file);
        let stamp_path = Self::stamp_path(&path);
        // A Windows checkout with core.autocrlf turns LF into CRLF.
        let golden = std::fs::read_to_string(&path).ok().map(|g| g.replace("\r\n", "\n"));
        let stamp = match std::fs::read_to_string(&stamp_path) {
            Ok(s) => Some(s.trim().parse::<u32>().map_err(|_| {
                format!("{}: unreadable revision stamp {s:?}", stamp_path.display())
            })?),
            Err(_) => None,
        };
        let bless = std::env::var_os("GAZEDECK_BLESS").is_some();
        match Self::judge(output, golden.as_deref(), stamp, current, bless, name) {
            Verdict::Pass => Ok(()),
            Verdict::Write | Verdict::ShapeOnly => {
                std::fs::write(&path, output).unwrap();
                std::fs::write(&stamp_path, format!("{current}\n")).unwrap();
                Err(format!("blessed {} at {name} {current}; rerun without GAZEDECK_BLESS", path.display()))
            }
            Verdict::Fail(why) => Err(format!("{}: {why}", path.display())),
        }
    }

    pub(crate) fn assert_all(results: &[Result<(), String>]) {
        let errors: Vec<&str> = results.iter().filter_map(|r| r.as_ref().err()).map(String::as_str).collect();
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    /// A report's numbers as stable text: provenance, shape and prose dropped (`generated_at`, `gazedeck_version`, `build_commit`, `session_id`, `analysis_revision`, `schema_version`, `recording_format`, `definitions`); every string holding whitespace replaced by [`TEXT`] (identifiers such as `offset_source` stay; a text field that appears or goes is still seen, so `flags` keeps its count, since every value a flag states is also a numeric field); every float rounded to 1e-6; pretty JSON.
    pub(crate) fn reduce_report(mut report: Value) -> String {
        if let Some(o) = report.as_object_mut() {
            for key in [
                "generated_at",
                "gazedeck_version",
                "build_commit",
                "session_id",
                "analysis_revision",
                "schema_version",
                "recording_format",
                "definitions",
            ] {
                o.remove(key);
            }
        }
        round(&mut report);
        let mut s = serde_json::to_string_pretty(&report).unwrap();
        s.push('\n');
        s
    }
}

pub(crate) const TEXT: &str = "<text>";

/// `output` is `golden` plus new object keys: every value the golden holds equal, arrays of equal length.
fn gains_keys_only(output: &str, golden: &str) -> bool {
    fn within(g: &Value, o: &Value) -> bool {
        match (g, o) {
            (Value::Object(g), Value::Object(o)) => g.iter().all(|(k, gv)| o.get(k).is_some_and(|ov| within(gv, ov))),
            (Value::Array(g), Value::Array(o)) => g.len() == o.len() && g.iter().zip(o).all(|(g, o)| within(g, o)),
            _ => g == o,
        }
    }
    match (serde_json::from_str::<Value>(output), serde_json::from_str::<Value>(golden)) {
        (Ok(o), Ok(g)) => g.is_object() && within(&g, &o),
        _ => false,
    }
}

fn round(v: &mut Value) {
    match v {
        Value::String(s) if s.contains(char::is_whitespace) => *v = Value::String(TEXT.into()),
        Value::Number(n) if !(n.is_i64() || n.is_u64()) => {
            if let Some(x) = n.as_f64() {
                let r = (x * 1e6).round() / 1e6;
                *v = serde_json::Number::from_f64(if r == 0.0 { 0.0 } else { r }).map_or(Value::Null, Value::Number);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(round),
        Value::Object(o) => o.values_mut().for_each(round),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: &str = "FIXATIONS_REVISION";

    fn judge(output: &str, golden: Option<&str>, stamp: Option<u32>, current: u32, bless: bool) -> Verdict {
        Golden::judge(output, golden, stamp, current, bless, N)
    }

    fn fails(v: &Verdict, needle: &str) -> bool {
        matches!(v, Verdict::Fail(m) if m.contains(needle))
    }

    #[test]
    fn a_golden_stamped_below_the_revision_fails_with_unchanged_output() {
        let v = judge("rows", Some("rows"), Some(9), 10, false);
        assert!(fails(&v, "re-stamp every golden of FIXATIONS_REVISION"), "{v:?}");
        assert_eq!(judge("rows", Some("rows"), Some(9), 10, true), Verdict::Write, "bless re-stamps it");
        assert_eq!(judge("rows", Some("rows"), Some(10), 10, false), Verdict::Pass);
    }

    /// Golden A changes under a bump and is blessed; golden B, unchanged, is re-stamped by the same bless; a later change to B without a bump fails and bless refuses it.
    #[test]
    fn an_unbumped_change_after_another_goldens_bump_refuses_to_bless() {
        // Both blessed at 9; the constant goes to 10 and A's output moves.
        assert_eq!(judge("a2", Some("a1"), Some(9), 10, true), Verdict::Write);
        assert_eq!(judge("b1", Some("b1"), Some(9), 10, true), Verdict::Write, "B is re-stamped although unchanged");
        // Now both carry 10. B's output changes with the constant still 10.
        let v = judge("b2", Some("b1"), Some(10), 10, false);
        assert!(fails(&v, "bump FIXATIONS_REVISION"), "{v:?}");
        let v = judge("b2", Some("b1"), Some(10), 10, true);
        assert!(fails(&v, "refusing to bless"), "{v:?}");
        // B left at 9 (a filtered bless run) still fails loudly.
        assert!(fails(&judge("b1", Some("b1"), Some(9), 10, false), "re-stamp"));
    }

    #[test]
    fn a_stamp_above_the_constant_fails_with_or_without_bless() {
        for bless in [false, true] {
            let v = judge("x", Some("x"), Some(10), 9, bless);
            assert!(fails(&v, "a revision never goes down"), "{v:?}");
        }
    }

    #[test]
    fn a_missing_golden_or_stamp_is_written_only_under_bless() {
        assert!(fails(&judge("x", None, None, 9, false), "GAZEDECK_BLESS"));
        assert!(fails(&judge("x", Some("x"), None, 9, false), "no stamp"));
        assert_eq!(judge("x", None, None, 9, true), Verdict::Write);
        assert_eq!(judge("x", Some("y"), None, 9, true), Verdict::Write);
    }

    #[test]
    fn an_output_change_at_an_equal_stamp_names_float_drift_too() {
        let v = judge("x", Some("y"), Some(9), 9, false);
        assert!(fails(&v, "float drift: do not bump"), "{v:?}");
        assert_eq!(judge("x", Some("x"), Some(9), 9, true), Verdict::Pass, "bless at an equal stamp, unchanged");
    }

    #[test]
    fn a_wording_only_delivery_edit_keeps_the_numeric_golden() {
        let report = |definition: &str, flag: &str, p50: f64| {
            serde_json::json!({
                "schema_version": 5, "generated_at": "2026-11-07T10:00:00+01:00", "gazedeck_version": "0.1.0",
                "build_commit": "abc", "analysis_revision": 4, "session_id": "s",
                "definitions": { "a_ms": definition },
                "devices": [{ "a_ms": { "p50": p50, "n": 3 }, "a_negative_rows": 2, "offset_source": "two_way_probe",
                    "offset": { "estimator": "two-way minimum delay: (min forward − min return)/2, symmetric floors" } }],
                "flags": [flag, "Pupil Neon 1: 2 sample(s) arrived before capture"],
            })
        };
        let base = Golden::reduce_report(report("glasses + phone", "SR transit measured 17–70 ms (2026-09-15)", 101.5));
        assert_eq!(base, Golden::reduce_report(report("glasses, phone and network", "SR transit measured 17–70 ms (2026-09-15)", 101.5)), "definitions wording");
        assert_eq!(base, Golden::reduce_report(report("glasses + phone", "Sender Report transit: 17-90 ms, 2026-11-07", 101.5)), "flag wording and a literal number in its prose");
        assert_eq!(base, Golden::reduce_report(report("glasses + phone", "SR transit measured 17–70 ms (2026-09-15)", 101.500_000_1)), "below 1e-6");
        assert_ne!(base, Golden::reduce_report(report("glasses + phone", "SR transit measured 17–70 ms (2026-09-15)", 101.6)), "a percentile moved");
        let mut fewer = report("glasses + phone", "x", 101.5);
        fewer["flags"].as_array_mut().unwrap().pop();
        assert_ne!(base, Golden::reduce_report(fewer), "a flag that no longer fires");
        for gone in ["generated_at", "build_commit", "analysis_revision", "session_id", "definitions", "gazedeck_version", "schema_version"] {
            assert!(!base.contains(gone), "{gone} is not in the golden");
        }
        let edit = |f: &dyn Fn(&mut Value)| {
            let mut r = report("glasses + phone", "SR transit measured 17–70 ms (2026-09-15)", 101.5);
            f(&mut r);
            Golden::reduce_report(r)
        };
        assert_eq!(base, edit(&|r| r["schema_version"] = 6.into()), "a schema bump alone");
        assert_eq!(
            base,
            edit(&|r| r["devices"][0]["offset"]["estimator"] = "two-way probe: half the smallest round trip".into()),
            "estimator sentence reworded"
        );
        assert_ne!(base, edit(&|r| r["devices"][0]["offset_source"] = "sender_report".into()), "the estimator chosen");
        assert_ne!(
            base,
            edit(&|r| {
                r["devices"][0]["offset"].as_object_mut().unwrap().remove("estimator");
            }),
            "a text field that goes"
        );
    }

    #[test]
    fn a_report_that_only_gains_keys_is_a_shape_change_not_a_rule() {
        let golden = "{
  \"devices\": [{ \"p50\": 101.5 }],
  \"n\": 3
}
";
        let added = "{
  \"devices\": [{ \"p50\": 101.5, \"p95\": 140.0 }],
  \"n\": 3,
  \"extra\": \"x\"
}
";
        let v = judge(added, Some(golden), Some(9), 9, false);
        assert!(fails(&v, "a shape change, not a rule"), "{v:?}");
        assert!(!fails(&v, "must bump"), "{v:?}");
        assert_eq!(judge(added, Some(golden), Some(9), 9, true), Verdict::ShapeOnly, "bless writes at the same revision");
        let moved = "{
  \"devices\": [{ \"p50\": 101.6, \"p95\": 140.0 }],
  \"n\": 3
}
";
        assert!(fails(&judge(moved, Some(golden), Some(9), 9, false), "must bump FIXATIONS_REVISION"));
        assert!(fails(&judge(moved, Some(golden), Some(9), 9, true), "refusing to bless"));
        let dropped = "{
  \"devices\": [{ \"p50\": 101.5 }]
}
";
        assert!(fails(&judge(dropped, Some(golden), Some(9), 9, false), "must bump"), "a key that goes is not shape only");
        let longer = "{
  \"devices\": [{ \"p50\": 101.5 }, { \"p50\": 1.0 }],
  \"n\": 3
}
";
        assert!(fails(&judge(longer, Some(golden), Some(9), 9, false), "must bump"), "a new row is not shape only");
        assert!(fails(&judge("a,b
1,3
", Some("a,b
1,2
"), Some(9), 9, true), "refusing to bless"), "CSV");
    }
}
