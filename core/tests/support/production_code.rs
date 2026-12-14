//! The one scanner the structure tests read source through.
//!
//! `hot_path`, `layering`, `vendor_isolation` and `code_layout` include this file with
//! `#[path = "support/production_code.rs"] mod production_code;`: one copy cannot drift.
//! A column-zero `#[cfg(test)]` does not mean "the rest of the file is tests": production
//! code after a mid-file test item is still checked.
//!
//! Pitfalls the lexer avoids:
//! - An LF-only `#[cfg(test)]` pattern matches nothing on a CRLF checkout, so test modules
//!   would be scanned as production code (phantom layering edges). This
//!   works on chars, and `str::lines()` drops the CR at the end.
//! - Breaking on any `#[cfg(test)]` silently truncates a file. A gated item is skipped
//!   alone, by delimiter depth counted outside literals and comments.
//!
//! `#[cfg(any(test, ..))]` / `all(test, ..)`: kept as production (conservative: may run outside tests).

/// What a char of source is once comments are gone.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Code,
    /// Inside a string, raw string, byte string or char literal: kept, never a delimiter.
    Literal,
}

/// How a skipped `#[cfg(test)]` thing ends.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// `let`, `const`, `static`, `type`, `use`: only at `;` at depth 0.
    Semicolon,
    /// An item with a body (`fn`, `impl`, `mod`, `struct`, ...) or a block expression
    /// (`if`, `match`, `{ }`): at `;` at depth 0 or the `}` that closes its body.
    Body,
    /// Anything else (struct field, parameter, struct-literal field, match arm, an
    /// expression statement): at `;` or `,` at depth 0, or before the closing delimiter
    /// of what encloses it.
    Element,
}

/// Production code of `source`: comments dropped, every `#[cfg(test)]` item, statement,
/// field or parameter dropped together with the attributes around it, blank lines dropped.
/// Literals are kept verbatim. Panics, naming `path_for_errors`, on a gated item that
/// never ends.
pub fn production_code(path_for_errors: &str, source: &str) -> String {
    let text: String = production_chars(path_for_errors, source).into_iter().map(|(c, _)| c).collect();
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each string, raw string, byte string or char literal of [`production_code`], quotes and
/// prefix included.
#[allow(dead_code)]
pub fn production_literals(path_for_errors: &str, source: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for (c, kind) in production_chars(path_for_errors, source) {
        match (kind == Kind::Literal, open) {
            (true, true) => out.last_mut().expect("open literal").push(c),
            (true, false) => out.push(c.to_string()),
            (false, _) => {}
        }
        open = kind == Kind::Literal;
    }
    out
}

/// The kept chars behind [`production_code`] and [`production_literals`].
fn production_chars(path_for_errors: &str, source: &str) -> Vec<(char, Kind)> {
    let src = lex(source);
    let mut out: Vec<(char, Kind)> = Vec::with_capacity(src.len());
    // Output length where the current run of attributes began, if one is open.
    let mut attr_run_start: Option<usize> = None;
    let mut i = 0;
    while i < src.len() {
        let (c, kind) = src[i];
        if kind == Kind::Code && c == '#' {
            if let Some((inner, close)) = attribute_at(&src, i) {
                let text: String = src[i..=close]
                    .iter()
                    .map(|(c, _)| *c)
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if inner && text == "#![cfg(test)]" {
                    return Vec::new();
                }
                if !inner && text == "#[cfg(test)]" {
                    out.truncate(attr_run_start.unwrap_or(out.len()));
                    attr_run_start = None;
                    i = skip_gated(&src, close + 1, path_for_errors);
                    continue;
                }
                // An inner attribute belongs to the enclosing item, never to a gated item after it.
                if !inner {
                    attr_run_start.get_or_insert(out.len());
                }
                out.extend_from_slice(&src[i..=close]);
                i = close + 1;
                continue;
            }
        }
        if !c.is_whitespace() {
            attr_run_start = None;
        }
        out.push((c, kind));
        i += 1;
    }
    out
}

/// Source with comments removed (newlines inside block comments kept) and each char
/// marked as code or literal.
fn lex(source: &str) -> Vec<(char, Kind)> {
    let s: Vec<char> = source.chars().collect();
    let mut out = Vec::with_capacity(s.len());
    let at = |j: usize| s.get(j).copied();
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let prev_ident = i > 0 && ident(Some(s[i - 1]));
        if c == '/' && at(i + 1) == Some('/') {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && at(i + 1) == Some('*') {
            let mut depth = 0;
            while i < s.len() {
                if s[i] == '/' && at(i + 1) == Some('*') {
                    depth += 1;
                    i += 2;
                } else if s[i] == '*' && at(i + 1) == Some('/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if s[i] == '\n' {
                        out.push(('\n', Kind::Code));
                    }
                    i += 1;
                }
            }
            out.push((' ', Kind::Code));
            continue;
        }
        // A literal prefix (b, c, r, br, cr) counts only outside an identifier.
        let (prefix, raw) = if prev_ident {
            (0, false)
        } else {
            match (c, at(i + 1)) {
                ('r', Some('"' | '#')) => (1, true),
                ('b' | 'c', Some('r')) if matches!(at(i + 2), Some('"' | '#')) => (2, true),
                ('b' | 'c', Some('"')) | ('b', Some('\'')) => (1, false),
                _ => (0, false),
            }
        };
        let q = i + prefix;
        if raw {
            // Hashes, a quote; ends at a quote followed by as many hashes. `r#ident` is not one.
            let mut k = q;
            while at(k) == Some('#') {
                k += 1;
            }
            if at(k) == Some('"') {
                let hashes = k - q;
                let mut e = k + 1;
                while e < s.len() && !(s[e] == '"' && (1..=hashes).all(|h| at(e + h) == Some('#')))
                {
                    e += 1;
                }
                let e = (e + hashes + 1).min(s.len());
                out.extend(s[i..e].iter().map(|c| (*c, Kind::Literal)));
                i = e;
                continue;
            }
        } else if at(q) == Some('"') {
            let mut e = q + 1;
            while e < s.len() && s[e] != '"' {
                e += if s[e] == '\\' { 2 } else { 1 };
            }
            let e = (e + 1).min(s.len());
            out.extend(s[i..e].iter().map(|c| (*c, Kind::Literal)));
            i = e;
            continue;
        } else if at(q) == Some('\'') {
            // A char literal is a quote, an escape or one char, a quote; else a lifetime.
            let end = if at(q + 1) == Some('\\') {
                (q + 3..s.len()).find(|&e| s[e] == '\'')
            } else if at(q + 2) == Some('\'') {
                Some(q + 2)
            } else {
                None
            };
            if let Some(e) = end {
                out.extend(s[i..=e].iter().map(|c| (*c, Kind::Literal)));
                i = e + 1;
                continue;
            }
        }
        out.push((c, Kind::Code));
        i += 1;
    }
    out
}

/// If an attribute starts at `i` (`#[` or `#![`), whether it is inner and the index of its `]`.
fn attribute_at(src: &[(char, Kind)], i: usize) -> Option<(bool, usize)> {
    let mut j = next_code(src, i + 1)?;
    let inner = src[j].0 == '!';
    if inner {
        j = next_code(src, j + 1)?;
    }
    if src[j].0 != '[' {
        return None;
    }
    let mut depth = 0;
    for (k, (c, kind)) in src.iter().enumerate().skip(j) {
        if *kind != Kind::Code {
            continue;
        }
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, k));
                }
            }
            _ => {}
        }
    }
    None
}

/// Index of the first non-whitespace char at or after `i`.
fn next_code(src: &[(char, Kind)], i: usize) -> Option<usize> {
    (i..src.len()).find(|&k| !src[k].0.is_whitespace())
}

/// The identifier starting at `i`, if any.
fn word_at(src: &[(char, Kind)], i: usize) -> String {
    src[i..]
        .iter()
        .take_while(|(c, k)| *k == Kind::Code && (c.is_alphanumeric() || *c == '_'))
        .map(|(c, _)| *c)
        .collect()
}

/// Skips the thing a `#[cfg(test)]` gates, starting right after that attribute; returns
/// the index where production code resumes.
fn skip_gated(src: &[(char, Kind)], mut i: usize, path_for_errors: &str) -> usize {
    let unclosed = || -> ! {
        panic!("{path_for_errors}: a #[cfg(test)] item never ends; the structure scan cannot tell test code from production")
    };
    // Further attributes on the same thing.
    loop {
        let Some(j) = next_code(src, i) else {
            unclosed()
        };
        match (src[j].0 == '#').then(|| attribute_at(src, j)).flatten() {
            Some((_, close)) => i = close + 1,
            None => {
                i = j;
                break;
            }
        }
    }
    let end = classify(src, i);
    let mut depth = 0usize;
    // In an `Element`, a `{` at depth 0 after `!` or `=>` (a brace macro, a match arm body)
    // ends the element when it closes.
    let mut body_ends_element = false;
    // Generic angles at depth 0 (`HashMap<u8, Instant>`): their comma does not end an `Element`.
    let mut angle = 0usize;
    let mut last_code = ' ';
    let mut k = i;
    while k < src.len() {
        let (c, kind) = src[k];
        if kind == Kind::Literal {
            last_code = '"';
            k += 1;
            continue;
        }
        match c {
            '(' | '[' | '{' => {
                if c == '{' && depth == 0 && end == End::Element {
                    body_ends_element = last_code == '!'
                        || (last_code == '>' && k >= 2 && prev_is_fat_arrow(src, k));
                }
                depth += 1;
            }
            ')' | ']' | '}' => {
                if depth == 0 {
                    return k;
                }
                depth -= 1;
                if depth == 0
                    && c == '}'
                    && (end == End::Body || (end == End::Element && body_ends_element))
                {
                    // `if .. { } else { }`: the else belongs to the gated statement.
                    match next_code(src, k + 1) {
                        Some(n) if word_at(src, n) == "else" => {}
                        _ => return k + 1,
                    }
                }
            }
            ';' if depth == 0 => return k + 1,
            // Raw previous char, not `last_code`: a spaced comparison `a < b` never opens.
            '<' if depth == 0
                && k > 0
                && src[k - 1].1 == Kind::Code
                && (src[k - 1].0.is_alphanumeric() || matches!(src[k - 1].0, '_' | ':')) =>
            {
                angle += 1
            }
            '>' if depth == 0
                && angle > 0
                && !(src[k - 1].1 == Kind::Code && matches!(src[k - 1].0, '-' | '=')) =>
            {
                angle -= 1
            }
            ',' if depth == 0 && angle == 0 && end == End::Element => return k + 1,
            _ => {}
        }
        if !c.is_whitespace() {
            last_code = c;
        }
        k += 1;
    }
    unclosed()
}

fn prev_is_fat_arrow(src: &[(char, Kind)], brace: usize) -> bool {
    let mut k = brace;
    while k > 0 {
        k -= 1;
        if !src[k].0.is_whitespace() {
            return src[k].0 == '>' && k > 0 && src[k - 1].0 == '=';
        }
    }
    false
}

/// How the gated thing starting at `i` ends, from its leading words.
fn classify(src: &[(char, Kind)], mut i: usize) -> End {
    loop {
        let Some(j) = next_code(src, i) else {
            return End::Element;
        };
        if src[j].0 == '{' {
            return End::Body;
        }
        let w = word_at(src, j);
        i = j + w.chars().count();
        match w.as_str() {
            "pub" => {
                // pub(crate), pub(super), pub(in path)
                if let Some(p) = next_code(src, i).filter(|&p| src[p].0 == '(') {
                    let close = (p..src.len()).find(|&q| src[q].0 == ')').unwrap_or(p);
                    i = close + 1;
                }
            }
            "async" | "unsafe" | "default" | "extern" => {
                // `extern "C"`: the ABI string is a literal.
                while let Some(p) = next_code(src, i).filter(|&p| src[p].1 == Kind::Literal) {
                    i = p + 1;
                }
            }
            "let" | "static" | "type" | "use" => return End::Semicolon,
            "const" => {
                let next = next_code(src, i)
                    .map(|n| word_at(src, n))
                    .unwrap_or_default();
                return if matches!(next.as_str(), "fn" | "unsafe" | "async" | "extern") {
                    End::Body
                } else {
                    End::Semicolon
                };
            }
            "fn" | "impl" | "mod" | "struct" | "enum" | "trait" | "union" | "macro_rules"
            | "if" | "match" | "for" | "while" | "loop" => return End::Body,
            _ => return End::Element,
        }
    }
}
