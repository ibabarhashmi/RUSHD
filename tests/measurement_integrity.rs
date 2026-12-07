//! The swallowed-error budget for kv reads.
//!
//! `store::kv_get` folds three different answers into one: "the key is
//! absent", "the row is not valid JSON", and "the row holds the wrong type".
//! For a counter that means a corrupt row silently resets it.  The strict
//! readers (`kv_get_strict`, `kv_get_i64_strict`, `kv_get_u64_strict`) tell
//! those apart, so a corrupt row fails loudly instead of resetting state.
//!
//! Strict reads are the default.  Every lenient read that remains must be
//! listed in `ALLOWED` with its reason and the key it reads, and that list
//! must match exactly.  A new lenient read breaks this test until somebody
//! decides it, on the record, instead of leaving it invisible.
//!
//! The budget only tightens: fixing a lenient read means removing its entry.
//!
//! A strict read must propagate its error.  The accepted shapes are the ones
//! a scanner can verify: the error leaves the function with `?`, or a
//! `match`, `if let` or `let … else` arm hands it back.  Everything else is
//! refused, because a scanner cannot prove what a piece of code means and a
//! silent reset is worse than a broken build.
//!
//! The readers are found by shape, not by name: anything named
//! `kv_get_…_strict` is a strict read, and anything else named `kv_get…` is
//! a lenient one, so a new reader cannot slip past a list of names.
//!
//! The one escape hatch is the marker `strict-read: handled:` with a reason
//! next to it, in a comment.  A marker covers exactly one read, so it cannot
//! bless a second, unhandled read, and the markers are pinned per file in
//! `HANDLED`, so a new one is a decision somebody makes on the record.
//!
//! Scope: the scan covers the crate's `src/` tree, production code only.
//! `#[cfg(test)]` items are masked out, and `tests/` is not scanned, so a
//! unit test may use any reader it likes.

use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Lenient kv reads that are allowed, by file, with the key each one reads.
///
/// Pinning the key, not only the count: a file may not swap one lenient read
/// for another, and a new row may not join the list without a decision.
/// A key built with `format!` is pinned by its format string, so a reader
/// that changes the row it reads changes the list.  A read whose key is not
/// a literal at all is pinned as `<computed>`.
///
/// - `src/config.rs` — an absent **or malformed** setting falls back to the
///   default; an absent or malformed brain spec is the default brain.  Both
///   fall back on purpose.
/// - `src/doctor.rs` — an unreadable schema row falls back to the `meta`
///   table, then to `0`, which makes the schema check complain.
/// - `src/kernel.rs` — an unreadable scope falls back to the default project;
///   an unreadable policy allow-list stops nobody, so it fails closed; an
///   unreadable `stopped.*` row counts as "not stopped".
const ALLOWED: &[(&str, &[&str])] = &[
    ("src/config.rs", &["brain", "settings.{}"]),
    ("src/doctor.rs", &["schema"]),
    (
        "src/kernel.rs",
        &["settings.POLICY_ALLOW", "stopped.{}", "thread_scope.{}"],
    ),
];

/// The marker that lets a strict read handle its error on purpose.  It must
/// carry a reason, and it covers exactly one read: a scanner cannot prove
/// what a piece of code means, so the one legitimate swallow is an explicit,
/// greppable decision that a reviewer can see.
const HANDLED_PREFIX: &str = "strict-read: handled:";

/// The strict reads that handle their error on purpose, by file: how many
/// markers each file carries.  A new escape hatch is a decision somebody
/// makes on the record, so the count is pinned.
const HANDLED: &[(&str, usize)] = &[("src/doctor.rs", 2), ("src/loops.rs", 1)];

/// The key of a lenient read that is not a literal, so the allowlist has to
/// name it.
const COMPUTED_KEY: &str = "<computed>";

/// The readers that live in `store.rs`: the audited way to read the kv table.
///
/// Their query is the one query the SQL scan allows; a wrapper that reads the
/// value column behind them is still caught.
const CANONICAL_READERS: &[&str] = &[
    "kv_get",
    "kv_get_strict",
    "kv_get_i64_strict",
    "kv_get_u64_strict",
];

/// The methods that throw a `Result`'s error away.  A chain that ends in one
/// of them has lost the error, whatever follows it.
///
/// `or` and `or_else` are here because they take the *other* result when the
/// first one is an error: `reader(...).or(Ok(0))?` propagates a value the
/// reader never produced.
const FOLDING_METHODS: &[&str] = &[
    "ok",
    "unwrap",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
    "expect",
    "is_ok",
    "is_err",
    "err",
    "flatten",
    "or",
    "or_else",
    "map_or",
    "map_or_else",
];

// ---------------------------------------------------------------- masking

/// Blank out comments, string literals and char literals, keeping every byte
/// offset stable: a masked byte becomes a space.  The offset stability is
/// what lets the scan report the line of an offender.
///
/// `blank_strings` keeps string contents when false, which the SQL scan
/// needs: the SQL it looks for lives inside a string literal.
fn mask_code(text: &str, blank_strings: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                out[i] = b' ';
                out[i + 1] = b' ';
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        out[i] = b' ';
                        out[i + 1] = b' ';
                        i += 2;
                        break;
                    }
                    if bytes[i] != b'\n' {
                        out[i] = b' ';
                    }
                    i += 1;
                }
            }
            b'r' if raw_string_at(bytes, i) => {
                let (end, _) = raw_string_end(bytes, i);
                if blank_strings {
                    // The newlines stay: the line numbers must not move.
                    for byte in out.iter_mut().take(end).skip(i) {
                        if *byte != b'\n' {
                            *byte = b' ';
                        }
                    }
                }
                i = end;
            }
            b'"' => {
                let end = string_end(bytes, i);
                if blank_strings {
                    for byte in out.iter_mut().take(end).skip(i) {
                        if *byte != b'\n' {
                            *byte = b' ';
                        }
                    }
                }
                i = end;
            }
            b'\'' => {
                if let Some(end) = char_literal_end(bytes, i) {
                    out[i..end].fill(b' ');
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// A comment in the text: where it starts, where its content ends.
struct CommentSpan {
    /// The byte offset of the comment's first character.
    start: usize,
    /// The byte offset just past the comment's content: before `*/` for a
    /// block comment, before the newline for a line comment.
    content_end: usize,
}

/// The comments in the text.
///
/// Strings and char literals are skipped, so a marker inside a string is
/// text, not a decision.  The content ends before the comment terminator,
/// so the terminator can never be mistaken for the marker's reason.
fn comment_spans(text: &str) -> Vec<CommentSpan> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'r' if raw_string_at(bytes, i) => {
                let (end, _) = raw_string_end(bytes, i);
                i = end;
            }
            b'"' => {
                i = string_end(bytes, i);
            }
            b'\'' => {
                i = char_literal_end(bytes, i).unwrap_or(i + 1);
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let start = i;
                let mut j = i + 2;
                while j < bytes.len() && bytes[j] != b'\n' {
                    j += 1;
                }
                spans.push(CommentSpan {
                    start,
                    content_end: j,
                });
                i = j;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = i;
                let mut j = i + 2;
                let mut depth = 1;
                while j < bytes.len() {
                    if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                        depth += 1;
                        j += 2;
                        continue;
                    }
                    if bytes[j] == b'*' && bytes.get(j + 1) == Some(&b'/') {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        j += 2;
                        continue;
                    }
                    j += 1;
                }
                let content_end = j.min(bytes.len());
                spans.push(CommentSpan { start, content_end });
                i = (content_end + 2).min(bytes.len());
            }
            _ => i += 1,
        }
    }
    spans
}

/// Blank out `#[cfg(test)]` items: test code may use any reader it likes,
/// and a test that unwraps is not a production panic.
///
/// Only the item the attribute governs is blanked out.  An attribute on
/// something else (a `use`, a `const`) must not hide the production code
/// that follows it.
fn mask_test_modules(masked: &str) -> String {
    let bytes = masked.as_bytes();
    let mut out = bytes.to_vec();
    let mut at = 0;
    while let Some(found) = masked[at..].find("#[cfg(test)]") {
        let attr = at + found;
        let after_attr = attr + "#[cfg(test)]".len();
        let rest = &masked[after_attr..];
        let item = after_attr + (rest.len() - rest.trim_start().len());
        let trimmed = masked[item..].trim_start();
        if trimmed.starts_with("mod ") || trimmed.starts_with("fn ") {
            // A block: blank the whole item.
            let brace = match masked[item..].find('{') {
                Some(p) => item + p,
                None => {
                    at = after_attr;
                    continue;
                }
            };
            let mut depth = 0;
            let mut i = brace;
            while i < bytes.len() {
                match bytes[i] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                if bytes[i] != b'\n' {
                    out[i] = b' ';
                }
                i += 1;
            }
            at = i;
            continue;
        }
        // Any other item: blank that item only.
        let end = masked[item..]
            .find(';')
            .map(|p| item + p + 1)
            .or_else(|| masked[item..].find('\n').map(|p| item + p))
            .unwrap_or(masked.len());
        for i in item..end {
            if bytes[i] != b'\n' {
                out[i] = b' ';
            }
        }
        at = end;
    }
    String::from_utf8(out).unwrap_or_else(|_| masked.to_string())
}

/// The text the scan reads: no comments, no literals, no test modules.
fn masked_code(text: &str) -> String {
    mask_test_modules(&mask_code(text, true))
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            b'\n' => return i,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn raw_string_at(bytes: &[u8], i: usize) -> bool {
    let mut j = i + 1;
    while bytes.get(j) == Some(&b'#') {
        j += 1;
    }
    bytes.get(j) == Some(&b'"')
}

fn raw_string_end(bytes: &[u8], start: usize) -> (usize, usize) {
    let mut j = start + 1;
    let mut hashes = 0;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    let mut i = j + 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut k = i + 1;
            let mut n = 0;
            while n < hashes && bytes.get(k) == Some(&b'#') {
                n += 1;
                k += 1;
            }
            if n == hashes {
                return (k, hashes);
            }
        }
        i += 1;
    }
    (bytes.len(), hashes)
}

/// The end of a char literal, or `None` for a lifetime (`'a`, `'static`).
fn char_literal_end(bytes: &[u8], start: usize) -> Option<usize> {
    let rest = std::str::from_utf8(&bytes[start + 1..]).ok()?;
    let mut chars = rest.chars();
    let ch = chars.next()?;
    if ch == '\\' {
        let escaped = chars.next()?;
        let idx = start + 1 + ch.len_utf8() + escaped.len_utf8();
        if bytes.get(idx) == Some(&b'\'') {
            Some(idx + 1)
        } else {
            None
        }
    } else {
        let idx = start + 1 + ch.len_utf8();
        if bytes.get(idx) == Some(&b'\'') {
            Some(idx + 1)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------- scanning

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
            out.push(path);
        }
    }
}

fn brace_depth(masked: &str, offset: usize) -> i32 {
    let mut d = 0;
    for b in masked.as_bytes()[..offset].iter() {
        if *b == b'{' {
            d += 1;
        } else if *b == b'}' {
            d -= 1;
        }
    }
    d
}

/// The start of the statement that holds `offset`.
fn statement_start(masked: &str, offset: usize) -> usize {
    let bytes = masked.as_bytes();
    let target = brace_depth(masked, offset);
    let mut d = target;
    let mut i = offset;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'}' => d += 1,
            b'{' => {
                if d == target {
                    return i + 1;
                }
                d -= 1;
            }
            b';' | b',' if d == target => return i + 1,
            b';' | b',' => {}
            _ => {}
        }
    }
    0
}

/// The end of the statement that holds `offset`.
fn statement_end(masked: &str, offset: usize) -> usize {
    let bytes = masked.as_bytes();
    let target = brace_depth(masked, offset);
    let mut d = target;
    for (i, byte) in bytes.iter().enumerate().skip(offset) {
        match *byte {
            b'{' => d += 1,
            b'}' => {
                d -= 1;
                if d < target {
                    return i;
                }
            }
            b';' if d == target => return i + 1,
            b';' => {}
            _ => {}
        }
    }
    bytes.len()
}

/// The end of the call that starts at `offset`, counting nested parentheses.
/// The search stops at the end of the statement, so a reader used as a value
/// finds no call instead of a parenthesis from further down the file.
fn call_end(masked: &str, offset: usize, limit: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut i = offset;
    while i < limit && bytes[i] != b'(' {
        i += 1;
    }
    if i >= limit {
        return None;
    }
    let mut depth = 0;
    while i < limit {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The end of the block that starts at or after `from`.
fn block_end(masked: &str, from: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let open = masked[from..].find('{')? + from;
    let mut depth = 0;
    for (i, byte) in bytes.iter().enumerate().skip(open) {
        match *byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ident(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

/// True when `word` sits at `offset` as a whole word.
fn is_word_at(text: &str, offset: usize, word: &str) -> bool {
    let bytes = text.as_bytes();
    if !text[offset..].starts_with(word) {
        return false;
    }
    let before = offset.checked_sub(1).and_then(|i| bytes.get(i));
    let after = bytes.get(offset + word.len());
    before.map(|b| !is_ident(*b)).unwrap_or(true) && after.map(|b| !is_ident(*b)).unwrap_or(true)
}

/// The identifier that starts at `offset`, and where it ends.
fn identifier_at(masked: &str, offset: usize) -> (&str, usize) {
    let bytes = masked.as_bytes();
    let mut end = offset;
    while end < bytes.len() && is_ident(bytes[end]) {
        end += 1;
    }
    (&masked[offset..end], end)
}

/// The string literals in a span of text.
fn string_literals(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'r' if raw_string_at(bytes, i) => {
                let (end, _) = raw_string_end(bytes, i);
                let inner = text[i..end].trim_start_matches('r');
                out.push(inner.trim_matches('#').trim_matches('"').to_string());
                i = end;
            }
            b'"' => {
                let end = string_end(bytes, i);
                let inner = &text[i + 1..end.saturating_sub(1)];
                out.push(inner.replace("\\\"", "\""));
                i = end;
            }
            _ => i += 1,
        }
    }
    out
}

/// A lenient kv read: which key it reads.
struct LenientSite {
    keys: Vec<String>,
}

/// Every lenient kv read in the text.
///
/// The readers are found by shape: anything named `kv_get…` that is not a
/// strict reader (`kv_get…_strict`) is a lenient read, wherever it is used
/// — a call, a function pointer, an import, or a macro token.  A definition
/// (`fn kv_get(`) is not a read site.
fn lenient_read_sites(text: &str) -> Vec<LenientSite> {
    let masked = masked_code(text);
    let mut sites = Vec::new();
    let mut at = 0;
    while let Some(found) = masked[at..].find("kv_get") {
        let start = at + found;
        let (name, end) = identifier_at(&masked, start);
        let is_definition = masked[..start].trim_end().ends_with("fn");
        if !name.ends_with("_strict") && !is_definition {
            // The key is what the call reads, so the pin is the key argument
            // and not every literal in the call.
            let to = statement_end(&masked, start);
            let key = key_pin(&masked, text, start, to);
            sites.push(LenientSite { keys: vec![key] });
        }
        at = end.max(start + 1);
    }
    sites
}

/// The byte ranges of the arguments of a call, in the masked text.
fn call_arg_ranges(masked: &str, offset: usize, limit: usize) -> Vec<std::ops::Range<usize>> {
    let bytes = masked.as_bytes();
    let mut i = offset;
    while i < limit && bytes[i] != b'(' {
        i += 1;
    }
    if i >= limit {
        return Vec::new();
    }
    let Some(end) = call_end(masked, offset, limit) else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    let mut depth = 0i32;
    let mut start = i + 1;
    let mut j = i + 1;
    while j < end.saturating_sub(1) {
        match bytes[j] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                ranges.push(start..j);
                start = j + 1;
            }
            _ => {}
        }
        j += 1;
    }
    if start < end.saturating_sub(1) {
        ranges.push(start..end.saturating_sub(1));
    }
    ranges
}

/// The key a lenient read may touch.
///
/// The key is the second argument of the reader, and it must name itself: a
/// literal, or a `format!` whose format string is a literal.  A key that is
/// built from anything else is `<computed>`, and a computed key is not
/// allowed: the allowlist has to name the row, and a key that comes from
/// somewhere else names no row at all.
fn key_pin(masked: &str, original: &str, start: usize, limit: usize) -> String {
    let ranges = call_arg_ranges(masked, start, limit);
    let Some(key_range) = ranges.get(1) else {
        return COMPUTED_KEY.to_string();
    };
    let raw = original[key_range.clone()].trim();
    let raw = raw.strip_prefix('&').unwrap_or(raw).trim();
    // A plain literal.
    if raw.starts_with('"') {
        let literals = string_literals(raw);
        if literals.len() == 1 && raw.matches('"').count() == 2 {
            return literals[0].clone();
        }
        return COMPUTED_KEY.to_string();
    }
    // `format!("…")`: the format string names the family of keys.
    if let Some(rest) = raw.strip_prefix("format!(") {
        if let Some(inner) = rest.strip_suffix(')') {
            let first = inner.split(',').next().unwrap_or("").trim();
            let literals = string_literals(first);
            if literals.len() == 1 && first.matches('"').count() == 2 {
                return literals[0].clone();
            }
        }
    }
    COMPUTED_KEY.to_string()
}

/// True when the reader is the subject of a `match`: `match store::kv_get(…)`.
fn is_match_subject(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    let idx = match trimmed.rfind("match") {
        Some(i) => i,
        None => return false,
    };
    // `match` must be a whole word.
    if idx > 0 {
        let before = trimmed.as_bytes()[idx - 1];
        if is_ident(before) {
            return false;
        }
    }
    let between = &trimmed[idx + "match".len()..];
    between
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == ':' || c.is_whitespace())
}

/// True when the reader is the subject of an `if let Err(…) =` or
/// `while let Err(…) =`.
fn is_error_binding_subject(prefix: &str) -> bool {
    prefix.contains("let Err(")
}

/// True when the reader is the subject of a `let … else` binding.
fn is_let_else_subject(prefix: &str) -> bool {
    prefix.contains("let ")
}

/// True when the result is bound to a name that starts with `_`: the value is
/// dropped on purpose.
fn binding_is_underscore(prefix: &str) -> bool {
    let let_at = match prefix.rfind("let ") {
        Some(p) => p,
        None => return false,
    };
    let binding = prefix[let_at + 4..].trim_start();
    let name: String = binding
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    name.starts_with('_')
}

// ------------------------------------------------------------- closures

/// True when a `|` at `offset` can start a closure header.
///
/// A pipe in the middle of an expression is a bitwise or (`a | b`), not a
/// closure, so the pipe must sit where an expression may start.
fn closure_position_ok(masked: &str, offset: usize) -> bool {
    let bytes = masked.as_bytes();
    let mut i = offset;
    while i > 0 {
        i -= 1;
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'='
            || b == b'('
            || b == b','
            || b == b'{'
            || b == b';'
            || b == b'['
            || b == b':'
            || b == b'&'
            || b == b'>'
            || b == b'|'
        {
            return true;
        }
        // `move |…|`, `async |…|` and `return |…|` are closures too.
        if is_ident(b) {
            let mut start = i;
            while start > 0 && is_ident(bytes[start - 1]) {
                start -= 1;
            }
            let word = &masked[start..=i];
            return matches!(word, "move" | "async" | "return");
        }
        return false;
    }
    true
}

/// True when the text between two pipes is a parameter list.
///
/// The list may hold any type (`|x: fn(u8) -> u8|`), but it may not hold
/// the punctuation of an expression: a parameter list is not a statement.
/// An empty list is a parameter list: `| |` is a closure with no parameters.
fn params_are_param_like(params: &str) -> bool {
    let params = params.trim();
    if params.is_empty() {
        return true;
    }
    !params.contains(';')
        && !params.contains('{')
        && !params.contains('}')
        && !params.contains('=')
        && !params.contains("&&")
        && !params.contains("||")
}

/// The end of an expression that starts at `from`: the end of the statement,
/// of the enclosing argument list, or of the enclosing item.
fn expression_end(masked: &str, from: usize) -> usize {
    let bytes = masked.as_bytes();
    let mut depth = 0;
    for (i, byte) in bytes.iter().enumerate().skip(from) {
        match *byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
            }
            b';' | b',' if depth == 0 => return i,
            _ => {}
        }
    }
    bytes.len()
}

/// The bodies of the closures in the text, as byte ranges.
///
/// A `?` inside a closure body leaves the closure, not the function that
/// owns it, so a strict read inside a closure body cannot propagate its
/// error to the caller.
fn closure_body_ranges(masked: &str) -> Vec<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'|' || !closure_position_ok(masked, i) {
            i += 1;
            continue;
        }
        // The parameter list.
        let header_end = if bytes.get(i + 1) == Some(&b'|') {
            i + 2
        } else {
            match masked[i + 1..].find('|') {
                Some(p) => {
                    let params = &masked[i + 1..i + 1 + p];
                    if !params_are_param_like(params) {
                        i += 1;
                        continue;
                    }
                    i + 1 + p + 1
                }
                None => {
                    i += 1;
                    continue;
                }
            }
        };
        let rest = &masked[header_end..];
        let trimmed = rest.trim_start();
        let body_start = header_end + (rest.len() - trimmed.len());
        if trimmed.starts_with('{') {
            // A block body.
            if let Some(end) = block_end(masked, body_start) {
                ranges.push((body_start, end));
            }
            i = header_end;
            continue;
        }
        if trimmed.starts_with("->") {
            // A return type, then a block.
            let arrow = body_start + 2;
            let mut j = arrow;
            while j < bytes.len() {
                match bytes[j] {
                    b'{' => {
                        if let Some(end) = block_end(masked, j) {
                            ranges.push((j, end));
                        }
                        break;
                    }
                    b';' => break,
                    _ => j += 1,
                }
            }
            i = header_end;
            continue;
        }
        // An expression body.  A pattern arm (`| A | B => …`) is not a
        // closure: the `=>` gives it away.
        let arrow = masked[body_start..].find("=>");
        let semi = masked[body_start..].find(';');
        let is_arm = match (arrow, semi) {
            (Some(a), Some(s)) => a < s,
            (Some(_), None) => true,
            _ => false,
        };
        if !is_arm {
            ranges.push((body_start, expression_end(masked, body_start)));
        }
        i = header_end;
    }
    ranges
}

/// True when the offset sits inside a closure body.
fn inside_closure_body(masked: &str, offset: usize) -> bool {
    closure_body_ranges(masked)
        .iter()
        .any(|(start, end)| offset >= *start && offset < *end)
}

/// The bodies of the async blocks in the text, as byte ranges.
///
/// A `?` inside an async block leaves the block, not the function that owns
/// it, so a strict read inside an async block cannot propagate its error to
/// the caller.
fn async_block_ranges(masked: &str) -> Vec<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    while let Some(found) = masked[i..].find("async") {
        let at = i + found;
        i = at + "async".len();
        if !is_word_at(masked, at, "async") {
            continue;
        }
        let mut j = at + "async".len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        // `async move { ... }`.
        if masked[j..].starts_with("move") && is_word_at(masked, j, "move") {
            j += "move".len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
        }
        if j < bytes.len() && bytes[j] == b'{' {
            if let Some(end) = block_end(masked, j) {
                ranges.push((j, end));
            }
        }
    }
    ranges
}

/// True when the offset sits inside an async block.
fn inside_async_block(masked: &str, offset: usize) -> bool {
    async_block_ranges(masked)
        .iter()
        .any(|(start, end)| offset >= *start && offset < *end)
}

// -------------------------------------------------------------- the chain

/// What the method chain after a call does with the error.
#[derive(PartialEq)]
enum Chain {
    /// The error leaves the enclosing function: a `?` follows the chain.
    Propagates,
    /// The chain folds the error away, or ends without a `?`.
    Folds,
}

/// Walk the method chain that follows a call.
///
/// Only a `?` chained onto the call counts as propagation: a `?` that
/// belongs to another expression in the same statement does not.  A
/// combinator that folds the error away (`.ok()`, `.unwrap_or*`) ends the
/// walk, because whatever follows belongs to the folded value.
fn chain_propagates(tail: &str) -> Chain {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'?' => return Chain::Propagates,
            b'.' => {
                let name_start = i + 1;
                let mut j = name_start;
                while j < bytes.len() && is_ident(bytes[j]) {
                    j += 1;
                }
                if j == name_start {
                    return Chain::Folds;
                }
                let name = &tail[name_start..j];
                // The argument list, if any.
                let mut k = j;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b'(' {
                    let mut depth = 0;
                    while k < bytes.len() {
                        match bytes[k] {
                            b'(' => depth += 1,
                            b')' => {
                                depth -= 1;
                                if depth == 0 {
                                    k += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        k += 1;
                    }
                }
                if FOLDING_METHODS.contains(&name) {
                    return Chain::Folds;
                }
                i = k;
            }
            _ => return Chain::Folds,
        }
    }
    Chain::Folds
}

// --------------------------------------------------------------- markers

/// True when a function starts between two offsets.
///
/// The keyword is looked for as a word, so `fn\nname()` and `fn\tname()` are
/// boundaries too: the function boundary is not a spelling.
fn has_fn_between(masked: &str, from: usize, to: usize) -> bool {
    let mut at = from;
    while at < to {
        let Some(found) = masked[at..to].find("fn") else {
            return false;
        };
        let start = at + found;
        if is_word_at(masked, start, "fn") {
            return true;
        }
        at = start + 2;
    }
    false
}

/// A marker in the source: where it is, and whether it carries a reason.
struct Marker {
    offset: usize,
    line: usize,
    has_reason: bool,
}

/// The markers in the original text.
///
/// A marker is a comment: a marker inside a string literal is text, not a
/// decision.  The reason is the rest of the marker's line inside the
/// comment, so the comment terminator (`*/`) is never the reason.
fn marker_occurrences(original: &str) -> Vec<Marker> {
    let mut out = Vec::new();
    for span in comment_spans(original) {
        let comment = &original[span.start..span.content_end];
        let mut at = 0;
        while let Some(found) = comment[at..].find(HANDLED_PREFIX) {
            let offset = span.start + at + found;
            let after = &comment[at + found + HANDLED_PREFIX.len()..];
            let reason = after.lines().next().unwrap_or("").trim();
            out.push(Marker {
                offset,
                line: line_of(original, offset),
                has_reason: !reason.is_empty(),
            });
            at += found + HANDLED_PREFIX.len();
        }
    }
    out
}

/// The read each marker covers, and whether that marker carries a reason.
///
/// A marker covers the nearest read on its own line, or the next read below
/// it when there is none.  One marker covers one read, so a marker cannot
/// bless a second, unhandled read in the same statement.  A marker never
/// reaches into another function: the decision it records belongs to the
/// code around it.
fn marker_claims(masked: &str, reads: &[usize], markers: &[Marker]) -> HashMap<usize, bool> {
    let mut claims: HashMap<usize, bool> = HashMap::new();
    let mut taken: Vec<usize> = Vec::new();
    for marker in markers {
        let on_line: Vec<usize> = reads
            .iter()
            .copied()
            .filter(|r| line_of(masked, *r) == marker.line && !taken.contains(r))
            .collect();
        let claim = if on_line.len() == 1 {
            Some(on_line[0])
        } else if on_line.is_empty() {
            // The next read below the marker, with no other marker in
            // between and no function in between: two markers cannot cover
            // the same read, and a marker cannot bless another function.
            reads
                .iter()
                .copied()
                .filter(|r| *r > marker.offset && line_of(masked, *r) > marker.line)
                .find(|r| {
                    !taken.contains(r)
                        && !markers
                            .iter()
                            .any(|m| m.offset > marker.offset && m.offset < *r)
                        && !has_fn_between(masked, marker.offset, *r)
                })
        } else {
            // Two reads on the marker line: the marker is ambiguous, so it
            // covers neither.
            None
        };
        if let Some(read) = claim {
            taken.push(read);
            claims.insert(read, marker.has_reason);
        }
    }
    claims
}

// ------------------------------------------------------------ the reads

/// The offsets of the strict reads in the text.
///
/// The readers are found by shape: any name ending in `_strict` is a strict
/// read, so a new reader cannot slip past a list of names.  A function that
/// wraps a strict read must carry the same suffix, so its call sites are
/// checked too: a wrapper that folds the error at its call site is the same
/// hole as folding it at the read.
fn strict_sites(masked: &str) -> Vec<usize> {
    let mut reads = Vec::new();
    let mut at = 0;
    while let Some(found) = masked[at..].find("_strict") {
        let end = at + found + "_strict".len();
        // Walk back to the start of the identifier.
        let mut start = at + found;
        while start > 0 && is_ident(masked.as_bytes()[start - 1]) {
            start -= 1;
        }
        let (name, _) = identifier_at(masked, start);
        let is_definition = masked[..start].trim_end().ends_with("fn");
        if name.ends_with("_strict") && !is_definition {
            reads.push(start);
        }
        at = end;
    }
    reads.sort_unstable();
    reads.dedup();
    reads
}

/// The body of the `Err` arm of a match, if the call is the subject of the
/// match.
///
/// The arm must be the match's *own* arm: an `Err` pattern nested in another
/// arm's body belongs to that body's match, not to this one.  Picking the
/// first `Err` in the block would read a nested match as if it were this
/// match's arm.
fn err_arm_body(masked: &str, call: usize, end: usize) -> Option<&str> {
    let block = block_end(masked, call).unwrap_or(end);
    let arm = &masked[call..block];
    let open = arm.find('{')?;
    let body = &arm[open + 1..];
    let bytes = body.as_bytes();
    let mut depth = 0i32;
    let mut arm_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => depth -= 1,
            b',' if depth == 0 => {
                if let Some(found) = err_arm_of(&body[arm_start..i]) {
                    return Some(found);
                }
                arm_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    err_arm_of(&body[arm_start..])
}

/// The body of one arm, if the arm's pattern is an `Err`.
fn err_arm_of(arm: &str) -> Option<&str> {
    let arrow = arm.find("=>")?;
    let pattern = arm[..arrow].trim();
    if !pattern.starts_with("Err") {
        return None;
    }
    Some(arm[arrow + 2..].trim())
}

/// True when an arm hands the error back.
///
/// The arm body must *be* the return: an error that is returned only in one
/// branch of the arm is dropped in the others.
fn arm_hands_the_error_back(body: &str) -> bool {
    let trimmed = body.trim();
    let inner = match (trimmed.starts_with('{'), trimmed.ends_with('}')) {
        (true, true) => trimmed[1..trimmed.len() - 1].trim(),
        _ => trimmed,
    };
    inner.starts_with("return Err") || inner.starts_with("Err(")
}

/// True when the statement observes the error of a strict read.
///
/// The accepted shapes are narrow, because the shape that matters is the one
/// that drops the error:
///
/// - the error is propagated: the call is followed by `?`, and the `?` leaves
///   the enclosing function rather than a closure
/// - the call is the subject of a `match`, an `if let Err(…)` or a
///   `let … else` whose arm hands the error back
///
/// A call that folds the error away (`.ok()`, `.unwrap_or*`, `.is_ok()`), a
/// result bound to `_`, an arm that returns a default, an arm that returns
/// the error only in one branch, a `?` that only leaves a closure, and a
/// panic (`.unwrap()`, `.expect()`) are all refused.
///
/// The escape hatch is checked last: the read carries the
/// `strict-read: handled` marker, with a reason next to it.
fn strict_error_is_handled(masked: &str, offset: usize, marked: bool) -> bool {
    let start = statement_start(masked, offset);
    let prefix = &masked[start..offset];
    let end = statement_end(masked, offset);
    let call = match call_end(masked, offset, end) {
        Some(c) => c,
        None => return false,
    };
    // The result is dropped on purpose.
    if binding_is_underscore(prefix) {
        return false;
    }
    let tail = &masked[call..end];
    // The error is propagated with `?`.  This wins over the match shape:
    // `match kv_get_strict(conn, k)? { … }` propagates the error and then
    // matches the value.
    //
    // A `?` that only leaves a closure or an async block does not propagate:
    // it leaves that block, and the caller of the block never sees the error.
    if chain_propagates(tail) == Chain::Propagates
        && !inside_closure_body(masked, offset)
        && !inside_async_block(masked, offset)
    {
        return true;
    }
    // The error is handled by a match arm that hands it back.
    if is_match_subject(prefix) {
        if let Some(body) = err_arm_body(masked, call, end) {
            if arm_hands_the_error_back(body) {
                return true;
            }
        }
    }
    // The error is handled by an if-let that hands it back.
    if is_error_binding_subject(prefix) {
        if let Some(block_end_at) = block_end(masked, call) {
            if arm_hands_the_error_back(&masked[call..block_end_at]) {
                return true;
            }
        }
    }
    // The error is handled by a let-else that returns an error, not a
    // default: a default is the silent reset this decision removes.
    if is_let_else_subject(prefix) {
        if let Some(else_at) = tail.find("else") {
            let block_start = call + else_at;
            if let Some(block_end_at) = block_end(masked, block_start) {
                let block = masked[block_start..block_end_at].trim();
                if block.contains("return Err") && !block.contains("return Ok") {
                    return true;
                }
            }
        }
    }
    // The escape hatch: a deliberate, written-down decision.
    marked
}

/// Every strict read in the file whose error is not handled.
fn unhandled_strict_reads(text: &str) -> Vec<(usize, String)> {
    let masked = masked_code(text);
    let reads = strict_sites(&masked);
    let markers = marker_occurrences(text);
    let claims = marker_claims(&masked, &reads, &markers);
    let mut offenders: Vec<(usize, String)> = Vec::new();
    for start in reads {
        let marked = claims.get(&start).copied().unwrap_or(false);
        if strict_error_is_handled(&masked, start, marked) {
            continue;
        }
        let from = statement_start(&masked, start);
        let to = statement_end(&masked, start);
        offenders.push((start, masked[from..to].trim().to_string()));
    }
    offenders.sort_by_key(|(offset, _)| *offset);
    offenders
}

// --------------------------------------------------- the value handoff

/// A named function in the text.
struct FnDef {
    name: String,
    /// The offset of the body's opening brace.
    body_start: usize,
    /// The offset just past the body's closing brace.
    body_end: usize,
}

/// The named functions in the text.
///
/// The body is the block after the name: a function's own block, so a nested
/// function is found on its own.
fn fn_definitions(masked: &str) -> Vec<FnDef> {
    let bytes = masked.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(found) = masked[i..].find("fn") {
        let at = i + found;
        i = at + 2;
        if !is_word_at(masked, at, "fn") {
            continue;
        }
        let mut j = at + 2;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        // A generic parameter list comes before the name.
        if j < bytes.len() && bytes[j] == b'<' {
            let mut depth = 0i32;
            while j < bytes.len() {
                match bytes[j] {
                    b'<' => depth += 1,
                    b'>' => {
                        depth -= 1;
                        if depth == 0 {
                            j += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
        }
        let (name, after) = identifier_at(masked, j);
        if name.is_empty() {
            continue;
        }
        let Some(brace) = masked[after..].find('{').map(|p| after + p) else {
            continue;
        };
        let Some(end) = block_end(masked, brace) else {
            continue;
        };
        out.push(FnDef {
            name: name.to_string(),
            body_start: brace,
            body_end: end,
        });
    }
    out
}

/// The name a strict read is bound to, if it is bound to a plain name.
fn binding_name(masked: &str, site: usize) -> Option<String> {
    let start = statement_start(masked, site);
    let prefix = masked[start..site].trim_start();
    let rest = prefix.strip_prefix("let ")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        return None;
    }
    let after = rest[name.len()..].trim_start();
    // A plain binding: the name is followed by `=` or by a type and then `=`.
    // A pattern (`let Ok(v) = …`) is not a plain binding.
    let next = after.chars().next();
    if !matches!(next, Some('=') | Some(':')) {
        return None;
    }
    if next == Some(':') && !after.contains('=') {
        return None;
    }
    Some(name)
}

/// The tail expression of a function body: what the function hands back.
///
/// The tail is what follows the last statement.  A block statement at the
/// end (`for … { }`) is not the tail: the expression after it is.
fn fn_tail(masked: &str, body_start: usize, body_end: usize) -> std::ops::Range<usize> {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut last_semi = body_start;
    let mut last_block = body_start;
    let mut i = body_start;
    while i < body_end {
        match bytes[i] {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => {
                if depth == 1 && bytes[i] == b'}' && i + 1 < body_end {
                    // A block that ends the body: the tail is after it.  The
                    // body's own closing brace is not one of them.
                    last_block = i;
                }
                depth -= 1;
            }
            b';' if depth == 1 => last_semi = i,
            _ => {}
        }
        i += 1;
    }
    // The body ends with its closing brace; the tail is what is before it.
    let end = body_end.saturating_sub(1);
    let start = (last_semi.max(last_block) + 1).min(end);
    start..end
}

/// True when the tail hands the value over unchanged.
///
/// A function that returns the value it read gives its caller a value beside
/// an error, and the caller can keep the value and drop the error: that is
/// the silent reset this decision removes.  A function that *uses* the value
/// (`.is_some()`, a parse, a comparison) returns something else, and the
/// caller cannot keep the row it never got.
fn is_plain_handoff(tail: &str, value: &str) -> bool {
    // The `?` is the propagation marker, not part of the value.
    let t = tail.trim().replace('?', "");
    let v = value.trim().replace('?', "");
    if ends_with_value(&t, &v) {
        return true;
    }
    for (open, close) in [
        ("Ok(", ")"),
        ("Some(", ")"),
        ("Ok(Some(", "))"),
        ("Result::Ok(", ")"),
    ] {
        if let Some(inner) = t.strip_prefix(open) {
            if let Some(inner) = inner.strip_suffix(close) {
                if ends_with_value(inner.trim(), &v) {
                    return true;
                }
            }
        }
    }
    false
}

/// True when the text is the value, with only a path in front of it.
fn ends_with_value(text: &str, value: &str) -> bool {
    if text == value {
        return true;
    }
    if !text.ends_with(value) {
        return false;
    }
    let before = &text[..text.len() - value.len()];
    before.is_empty() || before.ends_with(':')
}

/// Every strict read whose value is handed to the caller.
///
/// A function that wraps a strict read must be strict-named, so its call
/// sites are checked too: a wrapper that folds the error at its call site is
/// the same hole as folding it at the read.
fn value_handoffs(text: &str) -> Vec<(usize, String)> {
    let masked = masked_code(text);
    let mut out = Vec::new();
    for def in fn_definitions(&masked) {
        if def.name.ends_with("_strict") {
            continue;
        }
        let tail = fn_tail(&masked, def.body_start, def.body_end);
        let tail_text = &masked[tail.clone()];
        for site in strict_sites(&masked) {
            if site < def.body_start || site >= def.body_end {
                continue;
            }
            // The value the read produces: the name it is bound to, or the
            // call itself when it is not bound.
            let value = match binding_name(&masked, site) {
                Some(name) => name,
                None => {
                    let end = statement_end(&masked, site);
                    match call_end(&masked, site, end) {
                        Some(call) => masked[site..call].trim().to_string(),
                        None => continue,
                    }
                }
            };
            if is_plain_handoff(tail_text, &value) {
                out.push((site, format!("{} returns the value it read", def.name)));
            }
        }
    }
    out.sort_by_key(|(offset, _)| *offset);
    out
}

// ------------------------------------------------------------ the SQL scan

/// Normalise the SQL in the text: lower case, no quoting around the table
/// name, no string literals, one space between words.
///
/// SQLite accepts the table name quoted (`"kv"`, `` `kv` ``, `[kv]`) or
/// qualified (`main.kv`, `main."kv"`), and a reader that hides behind one of
/// those spellings is still a reader.
fn normalize_sql(text: &str) -> String {
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // The quotes and the backslashes are syntax, not part of the
            // name.
            b'"' | b'`' | b'[' | b']' | b'\\' => i += 1,
            b'\'' => {
                // A string literal: blank its contents, so a value inside it
                // is not read as a column.  An unmatched quote (a Rust
                // lifetime) is left alone.
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                    out.push(b' ');
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'\'' {
                    out.push(b' ');
                    i = j + 1;
                } else {
                    out.push(b'\'');
                    i += 1;
                }
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    let text = String::from_utf8(out).unwrap_or(lower);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // A qualified name may be written with spaces around the dot
    // (`main . kv` is valid SQL), so the spaces go.
    text.replace(" .", ".").replace(". ", ".")
}

/// True when the text names the value column `v`.
fn mentions_value_column(text: &str) -> bool {
    let bytes = text.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'v' {
            continue;
        }
        let before_ok = i == 0 || !is_ident(bytes[i - 1]);
        let after_ok = i + 1 >= bytes.len() || !is_ident(bytes[i + 1]);
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

/// True when the select list has a `*` outside any parentheses: it reads
/// every column, the value column among them.
fn has_top_level_star(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut depth = 0;
    for b in bytes {
        match *b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b'*' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// True when a select statement reads the value column of `kv`.
fn select_reads_kv_value(statement: &str) -> bool {
    let Some(select_at) = statement.find("select") else {
        return false;
    };
    if !is_word_at(statement, select_at, "select") {
        return false;
    }
    // The select list: from `select` to the first `from` at the top level.
    let list_end = top_level_from(statement, select_at).unwrap_or(statement.len());
    let list = &statement[select_at + "select".len()..list_end];
    let reads_value = mentions_value_column(list) || has_top_level_star(list);
    // A select list built at runtime: the fragments are in the statement, so
    // the value column may be in one of them.
    if list.contains("{}") && mentions_value_column(statement) {
        return true;
    }
    let mut from_at = 0;
    let mut saw_from = false;
    while let Some(found) = statement[from_at..].find("from") {
        let pos = from_at + found;
        from_at = pos + "from".len();
        if !is_word_at(statement, pos, "from") {
            continue;
        }
        saw_from = true;
        let after = statement[pos + "from".len()..].trim_start();
        let name_end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(after.len());
        let table = &after[..name_end];
        if table.is_empty() {
            // The table is assembled at run time — the fragment stops at the
            // `from` — so the value column may be the one that is read.
            return true;
        }
        if table.contains("{}") {
            // The table name is built at run time: it may be the kv table.
            return reads_value || mentions_value_column(statement);
        }
        if table == "kv" || table.ends_with(".kv") {
            // The rest of the statement: a where clause can read the value
            // column too.
            if reads_value || mentions_value_column(&after[name_end..]) {
                return true;
            }
        }
    }
    if !saw_from && reads_value {
        // A select with no table at all: the value column may be the one that
        // is read.
        return true;
    }
    false
}

/// The offset of the first `from` that belongs to the select, not to a
/// sub-select in its list.
fn top_level_from(statement: &str, from: usize) -> Option<usize> {
    let bytes = statement.as_bytes();
    let mut depth = 0i32;
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b'f' if depth == 0 && is_word_at(statement, i, "from") => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// True when the file reads the `v` column of `kv` without going through
/// `store::kv_get`, which would be a lenient read the scan cannot see.
///
/// The canonical readers in `store.rs` are the one place the query may live;
/// their bodies are masked before the scan, so a wrapper that reads the value
/// column behind them is still caught.
fn reads_kv_value_directly(text: &str) -> bool {
    let masked = mask_test_modules(&mask_code(text, false));
    let masked = mask_canonical_readers(&masked);
    let sql = normalize_sql(&masked);
    let mut at = 0;
    while let Some(found) = sql[at..].find("select") {
        let start = at + found;
        if !is_word_at(&sql, start, "select") {
            at = start + 1;
            continue;
        }
        let end = sql[start..]
            .find(';')
            .map(|p| start + p)
            .unwrap_or(sql.len());
        if select_reads_kv_value(&sql[start..end]) {
            return true;
        }
        at = start + "select".len();
    }
    false
}

/// Blank out the bodies of the canonical readers.
///
/// The readers are the audited way to read the kv table; their query is the
/// one query the scan allows.  Everything else in the file is scanned.
fn mask_canonical_readers(masked: &str) -> String {
    let mut out = masked.as_bytes().to_vec();
    for def in fn_definitions(masked) {
        if !CANONICAL_READERS.contains(&def.name.as_str()) {
            continue;
        }
        for byte in out.iter_mut().take(def.body_end).skip(def.body_start) {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| masked.to_string())
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset].lines().count().max(1)
}

// ---------------------------------------------------------------- the tests

#[test]
fn lenient_kv_reads_stay_inside_the_allowlist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_sources(&root.join("src"), &mut files);
    files.sort();
    assert!(!files.is_empty(), "the scan found no source files");

    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let mut keys: Vec<String> = Vec::new();
        for site in lenient_read_sites(&text) {
            keys.extend(site.keys);
        }
        if !keys.is_empty() {
            let rel = file
                .strip_prefix(root)
                .unwrap_or(file)
                .to_string_lossy()
                .to_string();
            keys.sort();
            found.push((rel, keys));
        }
    }

    let mut expected: Vec<(String, Vec<String>)> = ALLOWED
        .iter()
        .map(|(file, keys)| {
            (
                file.to_string(),
                keys.iter().map(|k| k.to_string()).collect::<Vec<String>>(),
            )
        })
        .collect();
    for (_, keys) in expected.iter_mut() {
        keys.sort();
    }

    assert_eq!(
        found, expected,
        "the set of lenient kv reads changed.  A new one must be either fixed \
         (use kv_get_strict / kv_get_i64_strict / kv_get_u64_strict) or listed \
         in ALLOWED with the reason it is safe.  A removed one must be deleted \
         from ALLOWED: the budget only tightens."
    );
    assert!(
        !ALLOWED.iter().any(|(_, keys)| keys.contains(&COMPUTED_KEY)),
        "a computed key may not be allowlisted: the allowlist has to name the \
         row, and a key that comes from somewhere else names no row at all"
    );
}

#[test]
fn a_strict_kv_read_never_drops_its_error() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_sources(&root.join("src"), &mut files);
    let mut offenders: Vec<String> = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for (offset, statement) in unhandled_strict_reads(&text) {
            offenders.push(format!(
                "{}:{}: {}",
                file.display(),
                line_of(&text, offset),
                statement
            ));
        }
        for (offset, what) in value_handoffs(&text) {
            offenders.push(format!(
                "{}:{}: {}",
                file.display(),
                line_of(&text, offset),
                what
            ));
        }
    }
    assert!(
        offenders.is_empty(),
        "a strict kv read drops its error here:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_handled_reads_are_pinned() {
    // The escape hatch is a decision somebody makes on the record: the
    // markers are counted per file, so a new one breaks the build until it
    // is written down in HANDLED.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_sources(&root.join("src"), &mut files);
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut faults: Vec<String> = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let markers = marker_occurrences(&text);
        if markers.is_empty() {
            continue;
        }
        let rel = file
            .strip_prefix(root)
            .unwrap_or(file)
            .to_string_lossy()
            .to_string();
        found.push((rel.clone(), markers.len()));
        for marker in &markers {
            if !marker.has_reason {
                faults.push(format!(
                    "{}:{}: the marker has no reason next to it",
                    rel, marker.line
                ));
            }
        }
        // Every marker must cover a read: a marker that covers nothing is a
        // decision that does not do anything.
        let masked = masked_code(&text);
        let reads = strict_sites(&masked);
        let claims = marker_claims(&masked, &reads, &markers);
        if claims.len() != markers.len() {
            faults.push(format!(
                "{}: {} marker(s) cover {} read(s): one marker covers one read",
                rel,
                markers.len(),
                claims.len()
            ));
        }
    }
    found.sort();

    let mut expected: Vec<(String, usize)> = HANDLED
        .iter()
        .map(|(file, count)| (file.to_string(), *count))
        .collect();
    expected.sort();

    assert!(
        faults.is_empty(),
        "a handled marker is not usable:\n{}",
        faults.join("\n")
    );
    assert_eq!(
        found, expected,
        "the set of handled strict reads changed.  A new one must be written \
         down in HANDLED with its reason, and a removed one must be deleted \
         from HANDLED: the budget only tightens."
    );
}

#[test]
fn no_file_reads_the_kv_value_column_behind_the_scan() {
    // A reader with another name would hide from the allowlist.  Reading the
    // value column directly is the same mistake under another spelling.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_sources(&root.join("src"), &mut files);
    let mut offenders: Vec<String> = Vec::new();
    for file in &files {
        if file.file_name().map(|n| n == "store.rs").unwrap_or(false) {
            continue;
        }
        let text = std::fs::read_to_string(file).unwrap();
        if reads_kv_value_directly(&text) {
            offenders.push(file.display().to_string());
        }
    }
    assert!(
        offenders.is_empty(),
        "this file reads the kv value column directly, so the allowlist cannot \
         see it:\n{}",
        offenders.join("\n")
    );
}

// The scanner above is the tripwire, so the tripwire needs its own tests.
// Each case below is a way to lose the error that the guard must catch.

#[test]
fn the_scanner_catches_a_discarded_strict_read() {
    let cases = [
        // the error folded away
        "let v = store::kv_get_u64_strict(conn, \"k\").ok().flatten().unwrap_or(0);",
        // the error dropped entirely
        "let _ = store::kv_get_i64_strict(conn, \"k\");",
        // the error dropped across lines
        "let v = store::kv_get_strict(conn, \"k\")\n    .ok()\n    .flatten();",
        // the error replaced by a default
        "let v = store::kv_get_i64_strict(conn, \"k\").unwrap_or(0);",
        // the error swallowed by a closure that ignores it
        "let v = store::kv_get_i64_strict(conn, \"k\").unwrap_or_else(|e| 0);",
        // the error ignored by an if-let with no error arm
        "if let Ok(v) = store::kv_get_i64_strict(conn, \"k\") { use_it(v); }",
        // the error arm throws the error away
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(_) => 0 };",
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => 0 };",
        // the error arm only logs it
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { eprintln!(\"{}\", e); 0 } };",
        // the error arm has an unrelated question mark
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(_) => { let x = other()?; 0 } };",
        // the error is returned only in one branch of the arm
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { if e.to_string().is_empty() { return Err(e); } 0 } };",
        // the error is returned inside a closure whose result is dropped
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { (|| { return Err(e); })(); 0 } };",
        // a panic is not a handled error
        "let v = store::kv_get_i64_strict(conn, \"k\").unwrap();",
        "let v = store::kv_get_i64_strict(conn, \"k\").expect(\"a row\");",
        // a question mark inside the key is not a propagated error
        "let v = store::kv_get_u64_strict(conn, \"k?\").ok().flatten().unwrap_or(0);",
        // an unrelated question mark later in the statement does not help
        "let v = store::kv_get_i64_strict(conn, \"k\").unwrap_or(0) + other()?;",
        // the error is inspected and the answer is used as a default
        "let good = store::kv_get_u64_strict(conn, &key).is_ok();",
        "let failed = store::kv_get_i64_strict(conn, \"k\").is_err();",
        "let e = store::kv_get_i64_strict(conn, \"k\").err();",
        // the inspected error is then dropped
        "let _err = store::kv_get_i64_strict(conn, \"k\").err();",
        "let _ok = store::kv_get_i64_strict(conn, \"k\").is_ok();",
        // the if-let keeps the error without giving it back
        "if let Err(e) = store::kv_get_i64_strict(conn, \"k\") { log(e); }",
        // the let-else answers with a default instead of the error
        "let Ok(v) = store::kv_get_i64_strict(conn, \"k\") else { return Ok(0); };",
        "let Ok(v) = store::kv_get_u64_strict(conn, &key) else { return Ok(None); };",
        // a reader with a name the scan does not know is still a strict read
        "let v = store::kv_get_bool_strict(conn, \"k\").unwrap_or_default();",
        // the error is replaced by another result and the question mark
        // propagates that one
        "let holder = store::kv_get_i64_strict(conn, \"instance.pid\").or(Ok(0))?;",
        "let holder = store::kv_get_i64_strict(conn, \"instance.pid\").map_or(Ok(0), Ok)?;",
        // a nested match hides the arm that throws the error away
        "let holder = match store::kv_get_i64_strict(conn, \"instance.pid\") { Ok(v) => match other() { Err(e) => return Err(e), Ok(x) => x }, Err(_) => 0 };",
        // the let-else answers with a default in one branch
        "let Ok(holder) = store::kv_get_i64_strict(conn, \"instance.pid\") else { if condition { return Err(crate::Error::Msg(\"lost\".into())); } return Ok(0); };",
    ];
    for case in cases {
        assert!(
            !unhandled_strict_reads(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
}

#[test]
fn the_scanner_catches_a_question_mark_that_only_leaves_an_async_block() {
    // A `?` inside an async block leaves the block, not the function that
    // owns it, so the error never reaches the caller.
    let cases = [
        "let _future = async { store::kv_get_i64_strict(conn, \"k\")?; Ok(()) };",
        "let _future = async move { store::kv_get_i64_strict(conn, \"k\")?; Ok(()) };",
        "let _future = async { let v = store::kv_get_i64_strict(conn, \"k\")?; Ok(v) };",
    ];
    for case in cases {
        assert!(
            !unhandled_strict_reads(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
}

#[test]
fn the_scanner_catches_a_wrapper_that_hands_the_value_to_its_caller() {
    // A function that returns the value it read gives its caller a value
    // beside an error, and the caller can keep the value and drop the error.
    let cases = [
        // the read is bound and the binding is returned
        "fn read_offset(conn: &Connection, k: &str) -> R<Option<u64>> { let v = store::kv_get_u64_strict(conn, k)?; Ok(v) }",
        // the read is the tail expression
        "fn read_offset(conn: &Connection, k: &str) -> R<Option<u64>> { store::kv_get_u64_strict(conn, k) }",
        // the read is returned inside a wrapper
        "fn read_offset(conn: &Connection, k: &str) -> R<Option<u64>> { Ok(store::kv_get_u64_strict(conn, k)?) }",
    ];
    for case in cases {
        assert!(
            !value_handoffs(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
    // A function that propagates the error and returns something else is
    // fine: the caller cannot keep a value it never got.
    let fine = [
        "fn claim(conn: &Connection) -> R<bool> { let holder = store::kv_get_i64_strict(conn, \"instance.pid\")?; Ok(holder.is_some()) }",
        "fn check(conn: &Connection) -> R<bool> { store::kv_get_i64_strict(conn, \"instance.pid\").is_ok() }",
        // A strict-named wrapper is checked at its call sites instead.
        "fn read_offset_strict(conn: &Connection, k: &str) -> R<Option<u64>> { Ok(store::kv_get_u64_strict(conn, k)?) }",
    ];
    for case in fine {
        assert!(
            value_handoffs(case).is_empty(),
            "the scanner flagged a sound function: {case}"
        );
    }
}

#[test]
fn the_scanner_catches_a_strict_wrapper_that_folds_at_its_call_site() {
    // A wrapper that folds the error at its call site is the same hole as
    // folding it at the read, so a strict-named wrapper is a strict read.
    let cases = [
        "let offset = store::read_offset_strict(conn, &key).unwrap_or(None).unwrap_or(0) as usize;",
        "let offset = store::read_offset_strict(conn, &key).ok().flatten().unwrap_or(0);",
        "let offset = match store::read_offset_strict(conn, &key) { Ok(v) => v, Err(_) => 0 };",
    ];
    for case in cases {
        assert!(
            !unhandled_strict_reads(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
}

#[test]
fn the_scanner_catches_a_question_mark_that_only_leaves_a_closure() {
    // A `?` inside a closure leaves the closure, not the function that owns
    // it, so the error never reaches the caller.
    let cases = [
        "sink(|| store::kv_get_i64_strict(conn, \"k\")?);",
        "let f = || { store::kv_get_i64_strict(conn, \"k\")?; Ok(()) };",
        "let f = |x: u8| { store::kv_get_i64_strict(conn, \"k\")?; Ok(x) };",
        "let _ = (|| -> Result<i64, crate::Error> { Ok(store::kv_get_i64_strict(conn, \"k\")?) })();",
        "sink(|x: Result<(), E>| store::kv_get_i64_strict(conn, \"k\")?);",
        "sink(|x: fn(u8) -> u8| store::kv_get_i64_strict(conn, \"k\")?);",
        "let v = iter.map(|x| store::kv_get_i64_strict(conn, \"k\")?).collect();",
        // a closure with no parameters is still a closure
        "sink(| | { store::kv_get_i64_strict(conn, \"k\")?; Ok(()) });",
        "sink(| | store::kv_get_i64_strict(conn, \"k\")?);",
    ];
    for case in cases {
        assert!(
            !unhandled_strict_reads(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
}

#[test]
fn the_scanner_refuses_a_marker_that_is_not_usable() {
    let cases = [
        // the marker has no reason
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { // strict-read: handled\n 0 } };",
        // the marker has an empty reason
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { // strict-read: handled: \n 0 } };",
        // the reason is the comment terminator
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { /* strict-read: handled: */ 0 } };",
        // the marker is text, not a decision
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { let m = \"strict-read: handled: a reason\"; 0 } };",
        // one marker cannot bless a second read
        "let (a, b) = (store::kv_get_i64_strict(conn, \"a\")?, store::kv_get_i64_strict(conn, \"b\").unwrap() /* strict-read: handled: a reason */);",
        // a marker cannot reach into another function
        "fn a() { /* strict-read: handled: a reason */ }\nfn b() { let v = store::kv_get_i64_strict(conn, \"k\").unwrap(); }",
        // the function boundary is not a spelling: `fn` and the name may be
        // on different lines
        "fn a() { /* strict-read: handled: a reason */ }\nfn\nb() { let v = store::kv_get_i64_strict(conn, \"k\").unwrap(); }",
        "fn a() { /* strict-read: handled: a reason */ }\nfn\tb() { let v = store::kv_get_i64_strict(conn, \"k\").unwrap(); }",
    ];
    for case in cases {
        assert!(
            !unhandled_strict_reads(case).is_empty(),
            "the scanner missed: {case}"
        );
    }
}

#[test]
fn the_scanner_accepts_a_handled_strict_read() {
    let cases = [
        // the error is propagated
        "let v = store::kv_get_u64_strict(conn, \"k\")?.unwrap_or(0) as usize;",
        "let v = store::kv_get_i64_strict(conn, \"k\")?;",
        // the error is propagated after a method chain
        "let v = store::kv_get_strict(conn, \"k\").map_err(crate::Error::Msg)?;",
        // the error is propagated by a match arm
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => return Err(e) };",
        // the error is propagated by an if-let
        "if let Err(e) = store::kv_get_i64_strict(conn, \"k\") { return Err(e); }",
        // the error is propagated by a let-else
        "let Ok(v) = store::kv_get_i64_strict(conn, \"k\") else { return Err(crate::Error::Msg(\"no row\".into())); };",
        // the error is handled on purpose, with the marker and the reason
        "let v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { // strict-read: handled: the row is repaired here\n 0 } };",
        // the marker may sit on the line below the read
        "// strict-read: handled: the row is repaired here\nlet v = match store::kv_get_i64_strict(conn, \"k\") { Ok(v) => v, Err(e) => { 0 } };",
        // the marker may sit at the end of the read's line
        "let readable = store::kv_get_i64_strict(conn, \"k\").is_ok(); // strict-read: handled: the row is named",
    ];
    for case in cases {
        assert!(
            unhandled_strict_reads(case).is_empty(),
            "the scanner flagged a handled read: {case}"
        );
    }
}

#[test]
fn the_scanner_counts_a_lenient_read_however_it_is_written() {
    assert_eq!(
        lenient_read_sites("let v = store::kv_get(conn, \"k\");").len(),
        1
    );
    assert_eq!(
        lenient_read_sites("use crate::store::kv_get as lenient;").len(),
        1
    );
    assert_eq!(lenient_read_sites("let f = store::kv_get;").len(), 1);
    assert_eq!(lenient_read_sites("r!(kv_get)").len(), 1);
    // the definition is not a read site
    assert_eq!(
        lenient_read_sites("pub fn kv_get(conn: &Connection) -> u64 { 0 }").len(),
        0
    );
    // the strict readers are not lenient reads
    assert_eq!(
        lenient_read_sites("let v = store::kv_get_strict(conn, \"k\")?;").len(),
        0
    );
    assert_eq!(
        lenient_read_sites("let v = store::kv_get_i64_strict(conn, \"k\")?;").len(),
        0
    );
    assert_eq!(
        lenient_read_sites("let v = store::kv_get_u64_strict(conn, \"k\")?;").len(),
        0
    );
    // a reader the scan does not know is a lenient read: it must be listed
    assert_eq!(
        lenient_read_sites("let v = store::kv_get_bool(conn, \"k\");").len(),
        1
    );
    // a comment is not a read site
    assert_eq!(
        lenient_read_sites("// the old kv_get(conn, k) was lenient").len(),
        0
    );
    // a string is not a read site
    assert_eq!(lenient_read_sites("let m = \"kv_get(conn, k)\";").len(), 0);
}

#[test]
fn the_scanner_pins_the_key_a_lenient_read_may_touch() {
    let sites = lenient_read_sites("let v = store::kv_get(conn, \"settings.RETENTION_DAYS\");");
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].keys, vec!["settings.RETENTION_DAYS".to_string()]);
    // A read with no literal key is still a read, so it is marked as one and
    // the file has to be listed in the allowlist.
    let sites = lenient_read_sites("let v = store::kv_get(conn, &key);");
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].keys, vec![COMPUTED_KEY.to_string()]);
    // A reader used as a value is a read too.
    let sites = lenient_read_sites("use crate::store::kv_get as lenient;");
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].keys, vec![COMPUTED_KEY.to_string()]);
    // A key built with `format!` is pinned by its format string.
    let sites = lenient_read_sites("let v = store::kv_get(conn, &format!(\"settings.{}\", k));");
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].keys, vec!["settings.{}".to_string()]);
    // A key that is built from something else names no row: it is computed,
    // and a computed key may not be allowlisted.
    let sites = lenient_read_sites(
        "let get = |k: &str| crate::store::kv_get(conn, &if k.is_empty() { \"settings.{}\" } else { k });",
    );
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].keys, vec![COMPUTED_KEY.to_string()]);
    // A literal in the connection argument is not the key.
    let sites = lenient_read_sites("let v = store::kv_get(conn, \"settings.RETENTION_DAYS\");");
    assert_eq!(sites[0].keys, vec!["settings.RETENTION_DAYS".to_string()]);
}

#[test]
fn the_scanner_catches_a_direct_kv_value_read() {
    let cases = [
        "conn.query_row(\"SELECT v FROM kv WHERE k='x'\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT k, v FROM kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT * FROM kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v AS x FROM kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"select  v  from  kv\", [], |r| r.get::<_, String>(0));",
        // the table name may be quoted or qualified
        "conn.query_row(\"SELECT v FROM \\\"kv\\\"\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM `kv`\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM [kv]\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM main.kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM main.\\\"kv\\\"\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM main.[kv]\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v FROM \\\"main\\\".\\\"kv\\\"\", [], |r| r.get::<_, String>(0));",
        // the value column may sit inside an expression
        "conn.query_row(\"SELECT length(v) FROM kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT v+1 FROM kv\", [], |r| r.get::<_, String>(0));",
        "conn.query_row(\"SELECT json_extract(v, '$.x') FROM kv\", [], |r| r.get::<_, String>(0));",
        // or in the where clause
        "conn.query_row(\"SELECT COUNT(*) FROM kv WHERE v IS NULL\", [], |r| r.get::<_, String>(0));",
        // or in a query built at runtime
        "conn.query_row(&format!(\"SELECT {} FROM {}\", \"v\", \"kv\"), [], |r| r.get::<_, String>(0));",
        // the table name may be written with spaces around the dot
        "conn.query_row(\"SELECT v FROM main . kv\", [], |r| r.get::<_, String>(0));",
        // the table may be assembled at run time
        "let sql = \"SELECT v FROM \"; let sql = format!(\"{sql}kv\"); conn.query_row(&sql, [], |r| r.get::<_, String>(0));",
        // a raw string is a string
        "conn.query_row(r#\"SELECT v FROM kv WHERE k='instance.pid'\"#, [], |r| r.get::<_, String>(0));",
    ];
    for case in cases {
        assert!(
            reads_kv_value_directly(case),
            "the scanner missed a direct kv read: {case}"
        );
    }
    // A query that reads only the key column is not a value read.
    assert!(!reads_kv_value_directly(
        "conn.prepare(\"SELECT k FROM kv WHERE k LIKE 'source.%'\")"
    ));
    // A count of the rows does not read the value column.
    assert!(!reads_kv_value_directly(
        "conn.query_row(\"SELECT COUNT(*) FROM kv\", [], |r| r.get::<_, i64>(0))"
    ));
}

#[test]
fn the_scanner_catches_a_wrapper_that_reads_the_value_column_in_store_rs() {
    // The canonical readers are the audited way to read the kv table, so
    // their query is the one query the scan allows.  A wrapper in `store.rs`
    // that reads the value column behind them is still a lenient read, so the
    // scan catches it.
    let text = r#"
fn kv_get(conn: &Connection, k: &str) -> Option<Value> {
    conn.query_row("SELECT v FROM kv WHERE k=?1", params![k], |r| r.get(0)).ok()
}
fn read_raw(conn: &Connection, k: &str) -> R<String> {
    let v: String = conn.query_row("SELECT v FROM kv WHERE k=?1", params![k], |r| r.get(0))?;
    Ok(v)
}
"#;
    assert!(
        reads_kv_value_directly(text),
        "the scanner missed the wrapper that reads the value column"
    );
    // The canonical readers alone are fine: their query is the audited one.
    let canonical = r#"
fn kv_get(conn: &Connection, k: &str) -> Option<Value> {
    conn.query_row("SELECT v FROM kv WHERE k=?1", params![k], |r| r.get(0)).ok()
}
"#;
    assert!(
        !reads_kv_value_directly(canonical),
        "the scanner flagged the canonical reader"
    );
}

#[test]
fn the_scanner_masks_test_modules() {
    // A test may unwrap; the guard polices production code only.
    let text = "#[cfg(test)]\nmod tests {\n    fn t() { let v = store::kv_get_i64_strict(c, \"k\").unwrap(); }\n}\n";
    assert!(unhandled_strict_reads(text).is_empty());
    // but production code may not
    let text = "fn t() { let v = store::kv_get_i64_strict(c, \"k\").unwrap(); }";
    assert!(!unhandled_strict_reads(text).is_empty());
    // an attribute on something else must not hide the production code that
    // follows it
    let text = "#[cfg(test)]\nuse std::collections::HashMap;\n\nfn t() { let v = store::kv_get_i64_strict(c, \"k\").unwrap(); }\n";
    assert!(!unhandled_strict_reads(text).is_empty());
    // the same holds for a direct value read
    let text = "#[cfg(test)]\nmod tests {\n    fn t(c: &Connection) { c.query_row(\"SELECT v FROM kv\", [], |r| r.get::<_, String>(0)); }\n}\n";
    assert!(!reads_kv_value_directly(text));
}

fn mem() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(rushd::store::DDL_FOR_TESTS).unwrap();
    conn
}

#[test]
fn a_strict_counter_read_tells_absent_from_malformed() {
    let conn = mem();
    assert_eq!(
        rushd::store::kv_get_i64_strict(&conn, "nope").unwrap(),
        None
    );
    assert_eq!(
        rushd::store::kv_get_u64_strict(&conn, "nope").unwrap(),
        None
    );

    rushd::store::kv_set(&conn, "good", &serde_json::json!(7)).unwrap();
    assert_eq!(
        rushd::store::kv_get_i64_strict(&conn, "good").unwrap(),
        Some(7)
    );
    assert_eq!(
        rushd::store::kv_get_u64_strict(&conn, "good").unwrap(),
        Some(7)
    );

    // A row that is not valid JSON.
    conn.execute(
        "INSERT INTO kv(k,v) VALUES(?1,?2)",
        rusqlite::params!["broken", "{oops"],
    )
    .unwrap();
    let err = rushd::store::kv_get_i64_strict(&conn, "broken").unwrap_err();
    assert!(
        err.to_string().contains("broken"),
        "the error must name the key: {err}"
    );

    // A valid JSON row of the wrong type.
    rushd::store::kv_set(&conn, "text", &serde_json::json!("seven")).unwrap();
    let err = rushd::store::kv_get_i64_strict(&conn, "text").unwrap_err();
    assert!(
        err.to_string().contains("text"),
        "the error must name the key: {err}"
    );
    let err = rushd::store::kv_get_u64_strict(&conn, "text").unwrap_err();
    assert!(
        err.to_string().contains("text"),
        "the error must name the key: {err}"
    );

    // A negative number cannot be an unsigned counter.
    rushd::store::kv_set(&conn, "minus", &serde_json::json!(-1)).unwrap();
    assert!(rushd::store::kv_get_u64_strict(&conn, "minus").is_err());
}
