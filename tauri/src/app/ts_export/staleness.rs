#![cfg(test)]
//! The bless command and the "committed file is current" tests.

use std::path::Path;

use super::blanks::render_blanks;
use super::command_wrappers::render_api;
use super::types_ts::render;
use super::wire_samples::render_samples;

pub(super) const BLESS: &str = "GAZEDECK_BLESS_TS=1 cargo test -p gazedeck-gui --lib ts_types_are_current";

pub(super) use gazedeck_contract::normalise;

fn check_current(path: &Path, rendered: &str, bless: bool) -> Result<(), String> {
    gazedeck_contract::check_current(path, rendered, bless, BLESS)
}

#[test]
fn ts_types_are_current() {
    let bless = std::env::var("GAZEDECK_BLESS_TS").as_deref() == Ok("1");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let errs: Vec<String> = [
        check_current(&dir.join("app/lib/types.ts"), &render(), bless),
        check_current(&dir.join("ui-review/wire-samples.ts"), &render_samples(), bless),
        check_current(&dir.join("app/lib/api.ts"), &render_api(), bless),
        check_current(&dir.join("ui-review/wire-blanks.ts"), &render_blanks(), bless),
    ]
    .into_iter()
    .filter_map(Result::err)
    .collect();
    assert!(errs.is_empty(), "{}", errs.join("\n"));
}

#[test]
fn a_stale_api_file_fails_with_the_bless_command() {
    let path = std::env::temp_dir().join(format!("gazedeck-api-{}.ts", std::process::id()));
    let current = render_api();
    let altered = current.replacen("deviceId", "deviceIdX", 1);
    assert_ne!(altered, current, "the api has a deviceId parameter");
    std::fs::write(&path, &altered).unwrap();
    let err = check_current(&path, &current, false).expect_err("a renamed parameter is stale");
    assert!(err.contains(BLESS), "{err}");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_stale_file_fails_with_the_bless_command() {
    let path = std::env::temp_dir().join(format!("gazedeck-ts-types-{}.ts", std::process::id()));
    let current = render();
    let at = current.find("export type").unwrap();
    let altered = format!("{}export type Stale = number;\n{}", &current[..at], &current[at..]);
    std::fs::write(&path, &altered).unwrap();
    let err = check_current(&path, &current, false).expect_err("an altered file is stale");
    assert!(err.contains(BLESS), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), altered, "a stale check must write nothing");
    std::fs::write(&path, current.replace('\n', "\r\n")).unwrap();
    assert_eq!(check_current(&path, &current, false), Ok(()), "a CRLF checkout of a current file is current");
    std::fs::write(&path, &altered).unwrap();
    assert_eq!(check_current(&path, &current, true), Ok(()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), current);
    assert_eq!(check_current(&path, &current, false), Ok(()));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn render_is_deterministic() {
    let (a, b) = (render(), render());
    assert_eq!(normalise(&a), normalise(&b));
    assert_eq!(render_samples(), render_samples());
    assert_eq!(render_api(), render_api());
    assert_eq!(render_blanks(), render_blanks());
    let names: Vec<&str> = a
        .lines()
        .filter_map(|l| l.strip_prefix("export type "))
        .filter(|r| !r.starts_with("AppEventMap") && !r.starts_with("AppCommandMap"))
        .map(|r| r.split([' ', '<']).next().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "declarations come out in name order");
}

/// A sample Rust cannot emit teaches the mock a wrong shape: a measured (good) lag always has its lag.
#[test]
fn wire_samples_never_pair_good_lag_with_missing_lag_ms() {
    fn walk(name: &str, v: &serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                if m.get("status").and_then(serde_json::Value::as_str) == Some("good") {
                    if let Some(lag) = m.get("lag_ms") {
                        assert!(lag.is_number(), "{name}: good lag with lag_ms {lag}");
                    }
                }
                m.values().for_each(|x| walk(name, x));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(name, x)),
            _ => {}
        }
    }
    for s in super::wire_samples::samples() {
        walk(s.name, &s.json);
    }
}
