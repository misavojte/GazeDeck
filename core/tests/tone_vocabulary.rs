//! Status colour in the GUI comes from one vocabulary, `tauri/app/lib/tone.ts`.
//!
//! A domain module returns a `Tone`; `tone.ts` alone decides what a tone looks like, and a
//! toned panel is `lib/ui/Notice.svelte`. This test scans every `.svelte`, `.ts`,
//! `.js`, `.css` and `.html` file under `tauri/app` (`tone.ts` exempt) for raw colour:
//! - a Tailwind colour in a chromatic hue (every palette but slate, gray, zinc, neutral and
//!   stone; the tinted neutrals mauve, olive, mist and taupe count), with any utility, variant (`hover:`, `class:`), `!`, or opacity (`/75`,
//!   `/[.3]`, `/(--a)`), and the Tailwind 4 variable `--color-<hue>-<shade>`;
//! - a hex literal (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`) unless r = g = b;
//! - every CSS colour function call (`rgb(`, `hsl(`, `oklch(`, `color-mix(`, ...).
//!
//! `_` is a separator, not part of a word: in a Tailwind arbitrary value it stands for a space,
//! so `shadow-[0_0_0_3px_#f59e0b]` and `shadow-[0_0_2px_rgb(225_29_72)]` count.
//!
//! Comments count like code. Brand (`--color-brand*`, `bg-brand`, ...) is app chrome, not a
//! status hue: it is not counted, and status never uses it.
//!
//! A **ratchet**. `KNOWN_RAW_COLOUR` holds, per
//! file, each normalised token and how often it occurs. A token not listed for its file, or
//! above its count, fails and lists every raw token of that file as `path:line token`. A count
//! below its entry fails with `lower the entry to N`; an entry for a token or file that is gone
//! fails with `remove the entry`. The list only shrinks.
//!
//! The way out of a failure: route the colour through a `TONE` role (or `Notice` for a panel),
//! then lower or remove the entry. Never raise one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const EXEMPT: &str = "tauri/app/lib/tone.ts";
const EXTENSIONS: &[&str] = &["svelte", "ts", "js", "css", "html"];

/// Tailwind's chromatic palettes, the tinted neutrals of 4.2 (mauve, olive, mist, taupe)
/// included. `palettes_match_installed_tailwind` fails when Tailwind adds one neither here nor
/// in `ACHROMATIC`.
const HUES: &[&str] = &[
    "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue",
    "indigo", "violet", "purple", "fuchsia", "pink", "rose", "mauve", "olive", "mist", "taupe",
];

/// Tailwind's achromatic palettes: not counted.
const ACHROMATIC: &[&str] = &["slate", "gray", "zinc", "neutral", "stone"];

/// CSS colour functions; every call counts, grey or not (a grey goes through a slate class).
const FUNCTIONS: &[&str] = &["rgb", "rgba", "hsl", "hsla", "oklch", "oklab", "lab", "lch", "hwb", "color-mix"];

/// Raw colour still in the GUI, waiting for its own fix (the live canvas, charts,
/// buttons). Measured by a scanner run, never computed by subtraction.
#[rustfmt::skip]
const KNOWN_RAW_COLOUR: &[(&str, &[(&str, usize)])] = &[
    ("tauri/app/app.css", &[("#1e293b", 1), ("#a20d03", 1), ("#cd1404", 1), ("#f1f5f9", 1), ("#fff1f2", 1)]),
    ("tauri/app/lib/profiles/editor/BroadcastStep.svelte", &[("text-rose-600", 1)]),
    ("tauri/app/lib/profiles/editor/NameStep.svelte", &[("text-amber-700", 1)]),
    ("tauri/app/lib/profiles/editor/ProfileEditorModal.svelte", &[("bg-emerald-300", 1), ("bg-emerald-500", 1), ("bg-emerald-600", 1), ("bg-emerald-700", 1), ("shadow-emerald-600", 1)]),
    ("tauri/app/lib/profiles/editor/SurfacesStep.svelte", &[("text-amber-700", 2), ("text-rose-600", 2)]),
    ("tauri/app/lib/profiles/editor/TagsStep.svelte", &[("text-rose-600", 4)]),
    ("tauri/app/lib/profiles/editor/TargetsStep.svelte", &[("text-amber-600", 1), ("text-amber-700", 1), ("text-rose-600", 4)]),
    ("tauri/app/lib/profiles/ProfileInspectorModal.svelte", &[("bg-rose-100", 1), ("bg-rose-50", 1), ("bg-rose-600", 1), ("bg-rose-700", 1), ("border-rose-200", 1), ("text-rose-700", 1)]),
    ("tauri/app/lib/profiles/SurfaceCard.svelte", &[("bg-emerald-500", 1), ("bg-rose-500", 1), ("bg-rose-600", 1), ("text-rose-600", 2)]),
    ("tauri/app/lib/profiles/SurfacePreview.svelte", &[("#047857", 1), ("#94a3b8", 1), ("#9a3412", 1), ("#c2410c", 1), ("#fb923c", 2), ("rgb(16 185 129 / 0.12)", 1), ("rgb(16 185 129 / 0.6)", 1)]),
    ("tauri/app/lib/recorder/SessionLoading.svelte", &[("bg-emerald-50", 1), ("ring-emerald-500", 1), ("text-emerald-600", 1)]),
];

/// One raw colour token on one line (1-based).
#[derive(Debug, Clone, PartialEq)]
struct Raw {
    line: usize,
    token: String,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A character a Tailwind class (with variants) is made of; brackets and parens end it.
fn is_class(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'!' | b'@')
}

/// Every raw colour token in `text`, in order.
fn scan(text: &str) -> Vec<Raw> {
    text.lines()
        .enumerate()
        .flat_map(|(i, l)| scan_line(l).into_iter().map(move |token| Raw { line: i + 1, token }))
        .collect()
}

fn scan_line(line: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    tailwind_tokens(line, &mut found);
    hex_tokens(line, &mut found);
    function_tokens(line, &mut found);
    found.sort_by_key(|(pos, _)| *pos);
    found.into_iter().map(|(_, t)| t).collect()
}

/// `<prefix>-<hue>-<shade>`: the hue is a whole segment, the shade digits end the class or meet
/// `/` (opacity in any form) or `!`. Normalised to utility-hue-shade, or `--color-hue-shade`.
fn tailwind_tokens(line: &str, found: &mut Vec<(usize, String)>) {
    let b = line.as_bytes();
    for i in 1..b.len() {
        if b[i - 1] != b'-' {
            continue;
        }
        let Some(hue) = HUES.iter().find(|h| b[i..].starts_with(h.as_bytes())) else { continue };
        let dash = i + hue.len();
        if b.get(dash) != Some(&b'-') {
            continue;
        }
        let digits = b[dash + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            continue;
        }
        let end = dash + 1 + digits;
        if b.get(end).is_some_and(|&c| is_word(c) || c == b'-') {
            continue;
        }
        let shade = &line[dash + 1..end];
        let mut start = i - 1;
        while start > 0 && is_class(b[start - 1]) {
            start -= 1;
        }
        let prefix = &line[start..i];
        let token = if prefix.ends_with("--color-") {
            format!("--color-{hue}-{shade}")
        } else {
            let utility = prefix.rsplit(':').next().unwrap_or(prefix).trim_start_matches('!');
            let utility = if utility.starts_with("--") { utility } else { utility.strip_prefix('-').unwrap_or(utility) };
            format!("{utility}{hue}-{shade}")
        };
        found.push((start, token));
    }
}

/// `#` after a non-word character other than `&` (an HTML entity), 3, 4, 6 or 8 hex digits,
/// then neither a word character nor `-` (`#add-panel` is an id). Counted unless r = g = b.
fn hex_tokens(line: &str, found: &mut Vec<(usize, String)>) {
    let b = line.as_bytes();
    for i in 0..b.len() {
        if b[i] != b'#' {
            continue;
        }
        let prev = if i == 0 { None } else { Some(b[i - 1]) };
        if prev.is_some_and(|c| c.is_ascii_alphanumeric()) || prev == Some(b'&') {
            continue;
        }
        let n = b[i + 1..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        if !matches!(n, 3 | 4 | 6 | 8) || b.get(i + 1 + n).is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'-') {
            continue;
        }
        let hex = line[i + 1..i + 1 + n].to_ascii_lowercase();
        let h = hex.as_bytes();
        let grey = if n <= 4 { h[0] == h[1] && h[1] == h[2] } else { h[0..2] == h[2..4] && h[2..4] == h[4..6] };
        if !grey {
            found.push((i, format!("#{hex}")));
        }
    }
}

/// `name(` not inside a longer identifier; the token is the call with its arguments up to the
/// matching `)` (or the line end), whitespace collapsed.
fn function_tokens(line: &str, found: &mut Vec<(usize, String)>) {
    let b = line.as_bytes();
    for name in FUNCTIONS {
        let mut from = 0;
        while let Some(off) = line[from..].find(&format!("{name}(")) {
            let i = from + off;
            from = i + 1;
            if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-') {
                continue;
            }
            let open = i + name.len();
            let mut depth = 0usize;
            let mut close = b.len();
            for (j, &c) in b.iter().enumerate().skip(open) {
                match c {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = j;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let args = &line[open + 1..close];
            let args = args.split_whitespace().collect::<Vec<_>>().join(" ");
            found.push((i, format!("{name}({args})")));
        }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn gui_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            gui_files(&path, out);
        } else if path.extension().is_some_and(|e| EXTENSIONS.iter().any(|x| e == *x)) {
            out.push(path);
        }
    }
}

fn rel(p: &Path) -> String {
    p.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/")
}

/// Every problem the allow-list has with what the scan observed, as the lines a failure prints.
fn report(observed: &BTreeMap<String, Vec<Raw>>, known: &[(&str, &[(&str, usize)])]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen_files: Vec<&str> = Vec::new();
    for (file, tokens) in known {
        if seen_files.contains(file) {
            problems.push(format!("{file}: listed twice; merge the entries"));
        }
        seen_files.push(file);
        let raws = observed.get(*file).map(Vec::as_slice).unwrap_or(&[]);
        if raws.is_empty() {
            problems.push(format!("{file}: no raw colour left; remove the entry"));
            continue;
        }
        for (k, (token, allowed)) in tokens.iter().enumerate() {
            if tokens[..k].iter().any(|(t, _)| t == token) {
                problems.push(format!("{file} {token}: listed twice; merge the entries"));
                continue;
            }
            let n = raws.iter().filter(|r| r.token == *token).count();
            if n == 0 {
                problems.push(format!("{file} {token}: not in the file; remove the entry"));
            } else if n < *allowed {
                problems.push(format!("{file} {token}: {n} left of {allowed}; lower the entry to {n}"));
            }
        }
    }
    for (file, raws) in observed {
        let allowed: &[(&str, usize)] = known.iter().find(|(f, _)| f == file).map(|(_, t)| *t).unwrap_or(&[]);
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for r in raws {
            *counts.entry(r.token.as_str()).or_default() += 1;
        }
        let over: Vec<String> = counts
            .iter()
            .filter_map(|(token, &n)| {
                let a = allowed.iter().find(|(t, _)| t == token).map_or(0, |(_, a)| *a);
                (n > a).then(|| format!("{token} ({n}, allowed {a})"))
            })
            .collect();
        if over.is_empty() {
            continue;
        }
        let mut msg = format!(
            "{file}: raw colour not allowed: {}. Route it through a TONE role or Notice (tauri/app/lib/tone.ts). Every raw token of the file:",
            over.join(", ")
        );
        for r in raws {
            msg.push_str(&format!("\n  {file}:{} {}", r.line, r.token));
        }
        problems.push(msg);
    }
    problems
}

#[test]
fn no_raw_status_colour_outside_tone_ts() {
    let mut files = Vec::new();
    gui_files(&repo().join("tauri/app"), &mut files);
    assert!(files.len() >= 20, "scanned only {} GUI files: is the tauri/app root right?", files.len());
    let mut observed: BTreeMap<String, Vec<Raw>> = BTreeMap::new();
    let mut exempt_tokens = None;
    for f in &files {
        let r = rel(f);
        let raws = scan(&std::fs::read_to_string(f).unwrap());
        if r == EXEMPT {
            exempt_tokens = Some(raws.len());
        } else if !raws.is_empty() {
            observed.insert(r, raws);
        }
    }
    assert!(
        exempt_tokens.is_some_and(|n| n > 0),
        "{EXEMPT} was not scanned or holds no tone classes: the scanner or the root is wrong"
    );
    let problems = report(&observed, KNOWN_RAW_COLOUR);
    assert!(problems.is_empty(), "raw colour outside tone.ts (U58):\n{}", problems.join("\n"));
}

#[test]
fn scanner_reads_every_form() {
    let counted = [
        "hover:bg-amber-100",
        "bg-amber-50/75",
        "bg-amber-500/[.3]",
        "bg-amber-50/(--a)",
        "ring-emerald-500/10",
        "!text-rose-700",
        "text-rose-700!",
        "border-t-sky-300",
        "class:text-rose-700={x}",
        "bg-[#fb923c]",
        "const c = \"#fb7185\";",
        "#94a3b8",
        "rgb(16 185 129 / 0.6)",
        "hsl(38 92% 50%)",
        "oklch(0.77 0.16 70)",
        "var(--color-amber-500)",
        "bg-(--color-rose-600)",
        "text-[var(--color-sky-500)]",
        "<!-- text-rose-700 -->",
        "// bg-sky-50",
        "<meta name=\"theme-color\" content=\"#f59e0b\">",
        "fill=\"rgb(245 158 11)\"",
        "shadow-[0_0_0_3px_#f59e0b]",
        "shadow-[0_0_0_3px_#f59e0b_inset]",
        "shadow-[0_0_0_3px_rgb(245_158_11)]",
        "drop-shadow-[0_0_2px_rgb(225_29_72)]",
        "text-olive-700",
        "var(--color-mauve-500)",
    ];
    for s in counted {
        assert_eq!(scan_line(s).len(), 1, "{s:?} must count once, got {:?}", scan_line(s));
    }
    let not_counted = [
        "text-slate-600",
        "bg-white",
        "#fff",
        "#888888",
        "var(--color-slate-200)",
        "var(--color-brand)",
        "bg-brand",
        "{#each items as i}",
        "{#await p}",
        "href=\"#top\"",
        "href=\"#add-panel\"",
        "&#215;",
        "&#8203;",
    ];
    for s in not_counted {
        assert!(scan_line(s).is_empty(), "{s:?} must not count, got {:?}", scan_line(s));
    }
    // Normalisation drops variants, `!` and opacity, so the allow-list sees one token.
    assert_eq!(scan_line("hover:bg-amber-100/50"), ["bg-amber-100"]);
    assert_eq!(scan_line("!text-rose-700"), ["text-rose-700"]);
    assert_eq!(scan_line("bg-(--color-rose-600)"), ["--color-rose-600"]);
    assert_eq!(scan_line("bg-[#FB923C]"), ["#fb923c"]);
    assert_eq!(scan_line("rgb(16  185 129 / 0.6)"), ["rgb(16 185 129 / 0.6)"]);
    assert_eq!(scan("a\n  b text-sky-700")[0], Raw { line: 2, token: "text-sky-700".into() });
}

#[test]
fn report_says_what_to_do() {
    let raw = |line, t: &str| Raw { line, token: t.into() };
    let notice = "tauri/app/lib/ui/Notice.svelte";
    let listed = "tauri/app/lib/ui/Listed.svelte";
    let mut observed = BTreeMap::new();
    observed.insert(notice.to_string(), vec![raw(3, "bg-amber-50")]);
    observed.insert(listed.to_string(), vec![raw(7, "bg-amber-600"), raw(9, "bg-amber-600")]);
    let text = |known: &[(&str, &[(&str, usize)])]| report(&observed, known).join("\n");

    // A token not listed: every raw token of the file, as path:line token.
    let t = text(&[(listed, &[("bg-amber-600", 2)])]);
    assert!(t.contains(&format!("{notice}:3 bg-amber-50")), "{t}");
    // Exact counts pass.
    assert!(text(&[(listed, &[("bg-amber-600", 2)]), (notice, &[("bg-amber-50", 1)])]).is_empty());
    // A count above what the file holds.
    let t = text(&[(listed, &[("bg-amber-600", 3)]), (notice, &[("bg-amber-50", 1)])]);
    assert!(t.contains("lower the entry to 2"), "{t}");
    // A hue swapped in a listed file, same count: the new token fails, the old one is gone.
    let t = text(&[(listed, &[("bg-violet-600", 2)]), (notice, &[("bg-amber-50", 1)])]);
    assert!(t.contains(&format!("{listed}:7 bg-amber-600")) && t.contains("bg-violet-600: not in the file; remove the entry"), "{t}");
    // An entry for a missing file, and for a token the file does not hold.
    let gone = "tauri/app/lib/ui/Gone.svelte";
    let t = text(&[(listed, &[("bg-amber-600", 2)]), (notice, &[("bg-amber-50", 1)]), (gone, &[("text-rose-700", 1)])]);
    assert!(t.contains(&format!("{gone}: no raw colour left; remove the entry")), "{t}");
    let t = text(&[(listed, &[("bg-amber-600", 2)]), (notice, &[("bg-amber-50", 1), ("text-sky-700", 1)])]);
    assert!(t.contains("text-sky-700: not in the file; remove the entry"), "{t}");
    // One token listed twice in one file's entry.
    let t = text(&[(listed, &[("bg-amber-600", 2), ("bg-amber-600", 2)]), (notice, &[("bg-amber-50", 1)])]);
    assert!(t.contains("bg-amber-600: listed twice; merge the entries"), "{t}");
}

/// Every palette the installed Tailwind defines is either chromatic (`HUES`) or achromatic, so
/// a palette added by an upgrade cannot pass the scan unseen.
#[test]
fn palettes_match_installed_tailwind() {
    let theme = repo().join("tauri/node_modules/tailwindcss/theme.css");
    let Ok(css) = std::fs::read_to_string(&theme) else {
        eprintln!("SKIPPED palettes_match_installed_tailwind: {} missing (run npm install in tauri/)", theme.display());
        return;
    };
    let mut palettes: Vec<&str> = css
        .split("--color-")
        .skip(1)
        .filter_map(|rest| rest.split_once("-500:").map(|(name, _)| name))
        .filter(|name| name.bytes().all(|c| c.is_ascii_lowercase()))
        .collect();
    palettes.dedup();
    assert!(palettes.len() >= 22, "found only {palettes:?} in {}: is the parse right?", theme.display());
    let unknown: Vec<&&str> = palettes.iter().filter(|p| !HUES.contains(p) && !ACHROMATIC.contains(p)).collect();
    assert!(unknown.is_empty(), "Tailwind palettes neither in HUES nor ACHROMATIC: {unknown:?}");
}
