//! The output vocabulary check: every word a GazeDeck output writes is a `lib.rs`
//! glossary term or a declared plain word.
//!
//! `code_layout` includes this file with `#[path = "support/output_vocabulary.rs"]`. The
//! checker is pure ([`check`] over parsed [`Entry`]s, [`PLAIN_WORDS`] and [`Source`]s) so its
//! self-test runs it on synthetic inputs; the tree test feeds it the blessed goldens.
//!
//! Matching, in the order a name is read:
//! - A name splits into lowercase words at `_`, spaces and case changes; a run of capitals
//!   is one word (`RTP` is `rtp`, `NotClassified` is `not` `classified`).
//! - A multi-word glossary alias is a compound (`scene lag`, `TrackingLoss`, `c_rt`),
//!   consumed longest first, so `scene_lag_ms` is the compound plus `ms` and
//!   `tracking_loss` never reads as a plain `loss`.
//! - A single word is an alias (`held` is `hold / held`, nothing else), else a plain word,
//!   else an `s` plural of either with a stem of three letters or more. No other inflection is guessed: a new form is listed.
//! - A single-letter alias (`A`, `K`) is one only as the whole name or inside a compound the
//!   glossary lists (`a_ms`, `o_k`): elsewhere (`a_mm`) a letter means nothing, so a new name
//!   built on it fails until glossed.
//! - A word that is a glossed alias, part of a compound, or the plural of one may not also
//!   be plain: plain would hide the definition (`std` beside `rms`, `loss` beside its two
//!   meanings). A compound built on a letter (`a_ms`) glosses only its letters; its other
//!   words (`ms`) keep their plain meaning.

use std::collections::{BTreeMap, BTreeSet};

/// Words an output writes that need no glossary entry: English, units, statistics, and
/// names whose one meaning is the plain one. Sorted. A word here that no output uses fails
/// (stale), as does one the glossary also defines.
///
/// Single letters: `h` / `v` the eye angle's horizontal and vertical axes, `m` the
/// per-surface metric tensor (`m_xx`), `n` a count, `s` seconds, `x` / `y` the surface axes.
/// The latency letters (`A`, `B`, `K`, `c_rt`, `o_k`, `d1`) are glossed instead.
pub const PLAIN_WORDS: &[&str] = &[
    "admitted", "age", "angle", "aoi", "applied", "arrival", "at", "batches", "behind", "boundary",
    "by", "capture", "changed", "charging", "ci", "classifier", "clock", "complete", "completed", "conditions",
    "config", "consumer", "count", "csv", "decode", "deg", "detect", "disagreement", "disp", "dist",
    "distance", "do", "done", "downsample", "dur", "duration", "echo", "echoes", "edge", "eligible",
    "emit", "end", "estimator", "exchanges", "expected", "eye", "eyelid",
    "eyemovementtype", "fac", "factor", "flags", "for", "gain", "gap", "gate", "gaze",
    "h", "handoff", "head", "high", "host", "hz", "i2mc", "id", "interp", "invalid", "is",
    "journal", "label", "latency", "layout", "left", "leg", "lim", "lost", "low", "m", "mailbox",
    "match", "matched", "matching", "max", "mean", "measured", "median", "merge", "method", "min",
    "mm", "model", "most", "motion", "moved", "ms", "n", "name", "needed", "negative", "no", "nod",
    "none", "norm", "note", "of", "off", "onoffset", "operator", "origin", "overall", "p50", "p95",
    "p99", "pair", "pct", "peer", "ping", "plane", "point", "pong", "pose", "queue",
    "received", "recovered", "recv", "reference", "refusal", "rejected", "report", "reproject",
    "result", "return", "right", "row", "rtt", "s", "same", "sample", "sender", "share", "single",
    "source", "span", "spread", "stamp", "start", "status", "step", "target", "thresh", "threshold",
    "time", "timestamp", "total", "transit", "truncated", "ts", "type", "unattributed", "unmatched",
    "unused", "v", "valid", "value", "verdict", "viewing", "vor", "vs", "wall", "window", "with",
    "x", "xx", "xy", "y", "yy",
];

/// Words that must resolve to one glossary entry, never to plain
/// words: un-glossing one and listing it plain in the same edit passes [`check`] (the word
/// is then plain, used and glossed nowhere), so [`unglossed_required`] holds them. Each must
/// occur in some output, alone, inside a longer name or as an `s` plural (stale otherwise).
pub const MUST_BE_GLOSSED: &[&str] = &[
    "acc", "anchor", "bracketed", "carried", "data_loss", "episode", "held", "lag", "lead", "loss",
    "not_classified", "participant", "rms", "scene_lag", "segment", "std", "stimulus", "surface_loss",
    "tracking_loss",
];

/// Where a failure message sends the reader.
const GLOSSARY: &str = "core/src/lib.rs";
const PLAIN_LIST: &str = "PLAIN_WORDS in core/tests/support/output_vocabulary.rs";

/// One glossary entry: its name as written between `**`, each alias as lowercase words,
/// and its text after the separator.
#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub aliases: Vec<Vec<String>>,
    pub text: String,
}

/// One output the check reads: what it is called in a failure, and every name it writes.
/// Empty `names` is a failure: the source went missing or yields nothing.
pub struct Source {
    pub name: String,
    pub names: Vec<String>,
}

/// What one word of an output name resolved to.
#[derive(Debug, Clone, PartialEq)]
pub enum Meaning {
    /// The glossary entry named, through an alias or a compound.
    Glossed(String),
    /// A `PLAIN_WORDS` entry, the one named (an `s` plural names its singular).
    Plain(String),
    Unknown,
}

/// The glossary entries of `lib_rs`: each `//! - **term** — text` or `//! - **term**: text`
/// after the `# Glossary` heading, continued over indented doc lines up to the next entry
/// or a blank `//!` line, so a paragraph after the list is not part of the last entry.
pub fn glossary(lib_rs: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut current: Option<String> = None;
    let mut in_glossary = false;
    for line in lib_rs.lines() {
        let Some(doc) = line.trim_start().strip_prefix("//!") else {
            flush(&mut current, &mut entries);
            continue;
        };
        let doc = doc.trim();
        if doc.starts_with('#') {
            flush(&mut current, &mut entries);
            in_glossary = doc.contains("Glossary");
        } else if let Some(entry) = doc.strip_prefix("- **").filter(|_| in_glossary) {
            flush(&mut current, &mut entries);
            current = Some(entry.to_string());
        } else if doc.is_empty() {
            flush(&mut current, &mut entries);
        } else if let Some(c) = current.as_mut() {
            c.push(' ');
            c.push_str(doc);
        }
    }
    flush(&mut current, &mut entries);
    entries
}

fn flush(current: &mut Option<String>, entries: &mut Vec<Entry>) {
    let Some(raw) = current.take() else { return };
    let (name, rest) = raw.split_once("**").unwrap_or((raw.as_str(), ""));
    let rest = rest.trim_start();
    let text = rest.strip_prefix('\u{2014}').or_else(|| rest.strip_prefix(':')).unwrap_or(rest).trim();
    let aliases = name
        .split(" / ")
        .map(|alias| {
            // "inside a surface": the article starts a qualifier, which is not part of the term.
            let mut kept = Vec::new();
            for (i, token) in alias.split_whitespace().enumerate() {
                if i > 0 && matches!(token, "a" | "an" | "the") {
                    break;
                }
                kept.extend(words(token));
            }
            kept
        })
        .filter(|a| !a.is_empty())
        .collect();
    entries.push(Entry { name: name.to_string(), aliases, text: text.to_string() });
}

/// `name` as lowercase words: split at anything not alphanumeric and at case changes. A run
/// of capitals is one word, its last capital starting the next word when a lowercase follows
/// (`RTPName` is `rtp` `name`). Digits stay with the word they follow (`p50`, `d1`).
pub fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let chars: Vec<char> = piece.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1);
            let boundary = c.is_ascii_uppercase()
                && prev.is_some_and(|p| {
                    p.is_ascii_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_ascii_uppercase() && next.is_some_and(char::is_ascii_lowercase))
                });
            if boundary && !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
        }
        if !word.is_empty() {
            out.push(word);
        }
    }
    out
}

/// Each word of `name` and what it means: a compound as its words joined by `_`.
pub fn resolve(glossary: &[Entry], plain: &[&str], name: &str) -> Vec<(String, Meaning)> {
    let ws = words(name);
    let mut compounds: Vec<(&[String], &str)> = glossary
        .iter()
        .flat_map(|e| e.aliases.iter().filter(|a| a.len() > 1).map(move |a| (a.as_slice(), e.name.as_str())))
        .collect();
    compounds.sort_by_key(|(a, _)| std::cmp::Reverse(a.len()));
    let whole = ws.len() == 1;
    let single = |w: &str| {
        if w.len() == 1 && !whole {
            return None;
        }
        glossary.iter().find(|e| e.aliases.iter().any(|a| a.len() == 1 && a[0] == w)).map(|e| e.name.clone())
    };
    let mut out = Vec::new();
    let mut i = 0;
    'words: while i < ws.len() {
        for (alias, entry) in &compounds {
            if ws[i..].starts_with(alias) {
                out.push((alias.join("_"), Meaning::Glossed((*entry).to_string())));
                i += alias.len();
                continue 'words;
            }
        }
        let w = ws[i].as_str();
        let stem = plural_stem(w);
        let meaning = if let Some(e) = single(w) {
            Meaning::Glossed(e)
        } else if plain.contains(&w) {
            Meaning::Plain(w.to_string())
        } else if let Some(e) = stem.and_then(single) {
            Meaning::Glossed(e)
        } else if let Some(s) = stem.filter(|s| plain.contains(s)) {
            Meaning::Plain(s.to_string())
        } else {
            Meaning::Unknown
        };
        out.push((w.to_string(), meaning));
        i += 1;
    }
    out
}

/// The singular an `s` plural reads as. Three letters at least, so `vs` is not a plural of
/// the axis `v` and `ms` not one of the metric `m`.
fn plural_stem(word: &str) -> Option<&str> {
    word.strip_suffix('s').filter(|s| s.len() >= 3)
}

/// Every failure, one line each, each naming what to do. Empty when the outputs, the
/// glossary and `plain` agree.
pub fn check(glossary: &[Entry], plain: &[&str], sources: &[Source]) -> Vec<String> {
    let mut failures = Vec::new();
    let mut unknown: BTreeMap<String, String> = BTreeMap::new();
    let mut used_plain = BTreeSet::new();
    for source in sources {
        if source.names.is_empty() {
            failures.push(format!(
                "source `{}` is missing or yields no terms: restore it, or drop it from the check with a reason",
                source.name
            ));
        }
        for name in &source.names {
            for (word, meaning) in resolve(glossary, plain, name) {
                match meaning {
                    Meaning::Glossed(_) => {}
                    Meaning::Plain(p) => {
                        used_plain.insert(p);
                    }
                    Meaning::Unknown => {
                        unknown.entry(word).or_insert_with(|| format!("`{name}` in {}", source.name));
                    }
                }
            }
        }
    }
    for (word, at) in unknown {
        failures.push(format!(
            "output word `{word}` ({at}) has no glossary entry: gloss it in {GLOSSARY} (say what it is here and what it is not), or add it to {PLAIN_LIST} if its plain meaning is the only one"
        ));
    }
    let lettered = |a: &&Vec<String>| a.len() > 1 && a.iter().any(|w| w.len() == 1);
    let glossed: BTreeMap<&str, &str> = glossary
        .iter()
        .flat_map(|e| {
            e.aliases
                .iter()
                .flat_map(move |a| a.iter().filter(move |w| !lettered(&a) || w.len() == 1))
                .map(move |w| (w.as_str(), e.name.as_str()))
        })
        .collect();
    for p in plain {
        let hit = glossed.get(p).or_else(|| plural_stem(p).and_then(|s| glossed.get(s)));
        if let Some(entry) = hit {
            failures.push(format!(
                "`{p}` is both on {PLAIN_LIST} and glossed by `{entry}` in {GLOSSARY}: a plain listing hides the definition; remove it from PLAIN_WORDS"
            ));
        }
    }
    for p in plain {
        if !used_plain.contains(*p) {
            failures.push(format!("{PLAIN_LIST} lists `{p}`, which no output writes (stale): remove it"));
        }
    }
    failures
}

/// Each `required` name that does not resolve to exactly one glossed term or compound, and
/// each no output in `sources` uses (stale): no source word is its term or that term's plural.
pub fn unglossed_required(glossary: &[Entry], plain: &[&str], required: &[&str], sources: &[Source]) -> Vec<String> {
    let used: BTreeSet<String> = sources
        .iter()
        .flat_map(|s| &s.names)
        .flat_map(|n| resolve(glossary, plain, n))
        .flat_map(|(w, _)| [plural_stem(&w).map(str::to_string), Some(w)])
        .flatten()
        .collect();
    let mut failures = Vec::new();
    for name in required {
        let meanings = resolve(glossary, plain, name);
        match meanings.as_slice() {
            [(term, Meaning::Glossed(_))] if !used.contains(term) => failures.push(format!(
                "`{name}` is on MUST_BE_GLOSSED but no output writes it (stale): remove it from MUST_BE_GLOSSED"
            )),
            [(_, Meaning::Glossed(_))] => {}
            _ => failures.push(format!(
                "`{name}` must stay glossed (MUST_BE_GLOSSED) but resolves to {meanings:?}: restore its entry in {GLOSSARY} and remove it from {PLAIN_LIST}"
            )),
        }
    }
    failures
}

/// Whether `text` holds a clause denying a rival meaning: after a sentence break a clause
/// starting `Not` or `Never` (a `No ...` sentence can deny without naming a rival: "No gate
/// applies."); after `;` or `,` one starting `not` or `never` (a mid-
/// sentence "no margin" describes, it does not deny). Code spans are dropped first, so
/// punctuation inside backticks starts nothing. The clause must go on to name something.
pub fn denies_a_rival(text: &str) -> bool {
    let prose: String = text.split('`').step_by(2).collect::<Vec<_>>().join("");
    let chars: Vec<char> = prose.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let sentence = matches!(c, '.' | '!' | '?');
        if !(sentence || matches!(c, ';' | ',')) || !chars.get(i + 1).is_some_and(|n| n.is_whitespace()) {
            continue;
        }
        let rest: String = chars[i + 1..].iter().collect();
        let mut tokens = rest.split_whitespace();
        let Some(first) = tokens.next() else { continue };
        let denial = if sentence { matches!(first, "Not" | "Never") } else { matches!(first, "not" | "never") };
        let names_something = tokens.next().is_some_and(|t| t.chars().any(char::is_alphabetic));
        if denial && names_something {
            return true;
        }
    }
    false
}

const SYNTHETIC_LIB_RS: &str = "//! Crate docs.
//!
//! # Glossary
//!
//! - **tracker** \u{2014} a model of hardware. Not an object
//!   tracker.
//! - **on / inside a surface**: on its ranked surface; inside within its extent,
//!   `[0, w]` mm, no margin. Not the same test.
//! - **scene lag / lag**: added to every gaze stamp. Not a network lag.
//! - **data loss / loss**: samples with no point. Not a row.
//! - **TrackingLoss / tracking_loss**: a row. Not a tag track.
//! - **SurfaceLoss / surface_loss**: a row. Not data loss.
//! - **NotClassified / not_classified**: outside fixations. Not a saccade.
//! - **hold / held**: one pose as measured. Not delayed.
//! - **A / B / c_rt / o_k / K / a_ms / a_rows / a_negative_rows / b_ms**: latency legs. Not letters.
//! - **bracket**: two poses around a sample. No freshness gate applies.
//! - **std**: standard deviation of offsets, ddof 0, no margin for doubt.
//!
//! Banned as module or file names: pipeline, fusion.
pub mod a;
";

/// The checker on synthetic inputs, one case per failure it must report (`code_layout`'s
/// `output_vocabulary_checker_reports_each_failure`).
pub fn checker_self_test() {
    let g = glossary(SYNTHETIC_LIB_RS);
    let names: Vec<&str> = g.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names.len(), 11, "{names:?}");
    // Both separators; an entry ends at the blank line, not at the paragraph after it.
    assert_eq!(g[0].text, "a model of hardware. Not an object tracker.");
    assert!(g[1].text.starts_with("on its ranked") && !g[10].text.contains("Banned"), "{g:?}");
    // A qualifier after the term is not part of it.
    assert_eq!(g[1].aliases, vec![vec!["on".to_string()], vec!["inside".to_string()]]);

    let w = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    assert_eq!(words("RTP"), w("rtp"));
    assert_eq!(words("RTPName"), w("rtp name"));
    assert_eq!(words("NotClassified"), words("not_classified"));
    assert_eq!(words("eye_h_deg"), w("eye h deg"));

    let plain = ["mm", "ms", "pct", "x"];
    let glossed = |e: &str| Meaning::Glossed(e.to_string());
    let one = |name: &str, word: &str, m: Meaning| assert_eq!(resolve(&g, &plain, name), vec![(word.to_string(), m)], "{name}");
    one("tracking_loss", "tracking_loss", glossed("TrackingLoss / tracking_loss"));
    one("TrackingLoss", "tracking_loss", glossed("TrackingLoss / tracking_loss"));
    one("SurfaceLoss", "surface_loss", glossed("SurfaceLoss / surface_loss"));
    one("NotClassified", "not_classified", glossed("NotClassified / not_classified"));
    one("not_classified", "not_classified", glossed("NotClassified / not_classified"));
    one("held", "held", glossed("hold / held"));
    one("holding", "holding", Meaning::Unknown);
    assert_eq!(resolve(&g, &["v"], "vs"), vec![("vs".to_string(), Meaning::Unknown)], "no plural of one letter");
    assert_eq!(resolve(&g, &["row"], "rows"), vec![("rows".to_string(), Meaning::Plain("row".into()))]);
    assert_eq!(
        resolve(&g, &plain, "scene_lag_ms"),
        vec![("scene_lag".to_string(), glossed("scene lag / lag")), ("ms".to_string(), Meaning::Plain("ms".into()))]
    );
    assert_eq!(resolve(&g, &plain, "loss_tracker_pct")[0], ("loss".to_string(), glossed("data loss / loss")));
    // A latency letter: whole, or inside a listed compound; never a token of another name.
    let latency = names[8];
    for name in ["A", "K", "a_ms", "a_rows", "a_negative_rows", "b_ms", "c_rt", "o_k"] {
        assert!(resolve(&g, &plain, name).iter().all(|(_, m)| *m == glossed(latency)), "{name}: {:?}", resolve(&g, &plain, name));
    }
    assert_eq!(resolve(&g, &plain, "a_mm"), vec![("a".to_string(), Meaning::Unknown), ("mm".to_string(), Meaning::Plain("mm".into()))]);

    // Accepted: a compound plus a plain unit, a letter's compound beside its plain unit, and every plain word used.
    let source = |name: &str, names: &[&str]| Source { name: name.into(), names: names.iter().map(|s| s.to_string()).collect() };
    assert_eq!(check(&g, &["ms"], &[source("ok.csv", &["scene_lag_ms", "tracking_loss", "lag_ms", "a_ms"])]), Vec::<String>::new());

    let has = |failures: &[String], needles: &[&str]| {
        assert!(failures.iter().any(|f| needles.iter().all(|n| f.contains(n))), "no failure with {needles:?} in {failures:#?}");
    };
    // Unglossed: names the word, the output name, the source, and both remedies.
    let f = check(&g, &plain, &[source("syn.csv", &["wobble_ms", "x_pct", "a_mm"])]);
    has(&f, &["`wobble`", "`wobble_ms`", "syn.csv", "core/src/lib.rs", "PLAIN_WORDS"]);
    has(&f, &["`a`", "`a_mm`", "has no glossary entry"]);
    // A missing or empty source.
    let f = check(&g, &["ms"], &[source("ok.csv", &["lag_ms"]), source("gone.json", &[])]);
    has(&f, &["gone.json", "missing or yields no terms"]);
    // Stale: a plain word no output writes.
    has(&check(&g, &plain, &[source("syn.csv", &["lag_ms", "loss_pct"])]), &["`x`", "stale"]);
    // Glossed and plain: an alias, a compound's part, and the plural of an alias.
    for word in ["loss", "std", "scene", "classified", "helds"] {
        let names = [format!("{word}_ms")];
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        has(&check(&g, &["ms", word], &[source("syn.csv", &names)]), &[&format!("`{word}` is both"), "PLAIN_WORDS"]);
    }

    // Un-glossed and listed plain in one edit: check passes, the required list does not.
    let used = [source("syn.csv", &["std_ms", "scene_lag_ms", "TrackingLoss", "not_classified", "lags_ms"])];
    let mut no_std = glossary(SYNTHETIC_LIB_RS);
    no_std.retain(|e| e.name != "std");
    assert_eq!(check(&no_std, &["ms", "std"], &[source("syn.csv", &["std_ms"])]), Vec::<String>::new());
    has(&unglossed_required(&no_std, &["ms", "std"], &["std"], &used), &["`std` must stay glossed", "PLAIN_WORDS"]);
    // Used alone, inside a compound name or as a plural: not stale.
    let required = ["std", "scene_lag", "tracking_loss", "not_classified", "lag"];
    assert_eq!(unglossed_required(&g, &plain, &required, &used), Vec::<String>::new());
    // Required but written by no output: stale.
    let f = unglossed_required(&g, &plain, &required, &[source("syn.csv", &["scene_lag_ms", "tracking_loss", "not_classified", "lag_ms"])]);
    assert_eq!(f.len(), 1, "{f:#?}");
    has(&f, &["`std`", "no output writes it (stale)", "MUST_BE_GLOSSED"]);

    // A denial starts a clause; a "no" inside a description does not count, nor a `No` sentence naming no rival.
    assert!(denies_a_rival("a model. Not an object tracker."));
    assert!(denies_a_rival("a model, not an object tracker."));
    assert!(!denies_a_rival("within its extent, `[0, w]` mm, no margin (the inside rule)."));
    assert!(!denies_a_rival("Not at the start of the text, nor anywhere after."));
    assert!(!denies_a_rival("two poses around a sample. No freshness gate applies."));
    let undenied: Vec<&str> = g.iter().filter(|e| !denies_a_rival(&e.text)).map(|e| e.name.as_str()).collect();
    assert_eq!(undenied, ["bracket", "std"]);
}
