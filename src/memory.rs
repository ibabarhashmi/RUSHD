//! Permanent memory: an append-only log plus a lazily built binary summary
//! tree, read through a budgeted cover.
//!
//! One identity can keep several logs (global, project, ticket) that share the
//! same math.
//!
//!   memory(scope, seq, day, text)   append-only; `seq` is the identity
//!   block(scope, lo, hi, text)      a cache of aligned power-of-two ranges
//!
//! `cover(T, budget)` tiles `[0,T)` with aligned pow-2 blocks, at most `budget`
//! of them, keeping recent memories verbatim and collapsing old ones. The log is
//! the only truth: `forget` drops a summary and the next nap rebuilds it.

use crate::config::Settings;
use crate::store::R;
use crate::util;
use rusqlite::{params, Connection};

pub const RAW_MAX: i64 = 16; // blocks up to this many memories compress from the raw log

// ---------------------------------------------------------------- cover math

/// Tile `[0,T)` with aligned power-of-two blocks; keep a block whole iff its
/// size is at most `alpha` times its age.
pub fn cover_raw(t: i64, alpha: f64) -> Vec<(i64, i64)> {
    if t <= 0 {
        return Vec::new();
    }
    let mut root = 1i64;
    while root < t {
        root *= 2;
    }
    let mut out: Vec<(i64, i64)> = Vec::new();
    let mut stack: Vec<(i64, i64)> = vec![(0, root)];
    while let Some((lo, hi)) = stack.pop() {
        if lo >= t {
            continue;
        }
        let size = hi - lo;
        if size > 1 && (hi > t || (size as f64) > alpha * ((t - lo) as f64)) {
            let mid = (lo + hi) / 2;
            stack.push((mid, hi));
            stack.push((lo, mid));
        } else {
            out.push((lo, hi));
        }
    }
    out.sort_unstable();
    out
}

/// The blocks `wake` prints: at most `budget`, finest near `T`.
pub fn cover(t: i64, budget: usize) -> Vec<(i64, i64)> {
    if t <= 0 || budget == 0 {
        return Vec::new();
    }
    if t as usize <= budget {
        return (0..t).map(|i| (i, i + 1)).collect();
    }
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if cover_raw(t, mid).len() > budget {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut out = cover_raw(t, hi);
    // Block sizes jump in powers of two, so alpha alone can undershoot the
    // budget. Spend what is left on the present, where detail is worth most.
    while out.len() < budget {
        match out.iter().rposition(|b| b.1 - b.0 > 1) {
            Some(i) => {
                let (a, b) = out[i];
                let mid = (a + b) / 2;
                out.splice(i..i + 1, [(a, mid), (mid, b)]);
            }
            None => break,
        }
    }
    out
}

pub fn is_aligned(lo: i64, hi: i64) -> bool {
    let size = hi - lo;
    size >= 1 && size.count_ones() == 1 && lo % size == 0
}

// ---------------------------------------------------------------- the store

pub fn len(conn: &Connection, scope: &str) -> R<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM memory WHERE scope=?1",
        params![scope],
        |r| r.get(0),
    )?)
}

pub fn max_entry_chars() -> usize {
    280
}

/// Fit one entry to a byte limit on a character boundary.
pub fn fit_entry(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let ell = "…".len();
    let mut end = if limit > ell { limit - ell } else { limit };
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_string();
    if limit > ell && !out.is_empty() && out.len() + ell <= limit {
        out.push('…');
    }
    out
}

pub fn check(text: &str) -> R<String> {
    check_with(text, max_entry_chars())
}

pub fn check_with(text: &str, limit: usize) -> R<String> {
    let text = text.trim();
    if text.is_empty() {
        return crate::die("Empty. A memory is one line of text.");
    }
    if text.contains('\n') || text.contains('\r') {
        return crate::die("A memory is one line: merge them, or note them separately.");
    }
    if text.len() > limit {
        return crate::die(format!(
            "Too long: {} bytes, limit {}. Compress it further.",
            text.len(),
            limit
        ));
    }
    Ok(text.to_string())
}

/// Append one memory. `seq` is assigned inside the same statement, so parallel
/// sessions cannot be handed the same id.
pub fn append(conn: &Connection, scope: &str, day: &str, text: &str) -> R<i64> {
    let text = check_with(text, Settings::load(conn).entry_chars)?;
    let seq: i64 = conn.query_row(
        "INSERT INTO memory(scope,seq,day,text)
         SELECT ?1, COALESCE(MAX(seq),-1)+1, ?2, ?3 FROM memory WHERE scope=?1
         RETURNING seq",
        params![scope, day, text],
        |r| r.get(0),
    )?;
    crate::store::emit(
        conn,
        "memory.noted",
        Some(&format!("{}#{}", scope, seq)),
        serde_json::json!({"scope": scope, "seq": seq}),
    )?;
    Ok(seq)
}

pub fn get(conn: &Connection, scope: &str, seq: i64) -> R<Option<(String, String)>> {
    let mut st = conn.prepare("SELECT day, text FROM memory WHERE scope=?1 AND seq=?2")?;
    let mut rows = st.query(params![scope, seq])?;
    match rows.next()? {
        Some(r) => Ok(Some((r.get(0)?, r.get(1)?))),
        None => Ok(None),
    }
}

pub fn slice(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<Vec<(i64, String, String)>> {
    let mut st = conn.prepare(
        "SELECT seq, day, text FROM memory WHERE scope=?1 AND seq>=?2 AND seq<?3 ORDER BY seq",
    )?;
    let rows = st.query_map(params![scope, lo, hi], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn block_get(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<Option<String>> {
    let mut st = conn.prepare("SELECT text FROM block WHERE scope=?1 AND lo=?2 AND hi=?3")?;
    let mut rows = st.query(params![scope, lo, hi])?;
    match rows.next()? {
        Some(r) => Ok(Some(r.get(0)?)),
        None => Ok(None),
    }
}

/// Blocks are built in order, so this only ever adds the next one.
pub fn block_put(conn: &Connection, scope: &str, lo: i64, hi: i64, text: &str) -> R<bool> {
    if !is_aligned(lo, hi) || hi - lo < 2 {
        return crate::die(format!("{} is not a block.", fmt_block(lo, hi - 1)));
    }
    let text = check_with(text, Settings::load(conn).entry_chars)?;
    let t = len(conn, scope)?;
    let todo = pending(conn, scope, t)?;
    if todo.first() != Some(&(lo, hi)) {
        return Ok(false);
    }
    conn.execute(
        "INSERT OR REPLACE INTO block(scope,lo,hi,text) VALUES(?1,?2,?3,?4)",
        params![scope, lo, hi, text],
    )?;
    crate::store::emit(
        conn,
        "memory.napped",
        Some(&format!("{}#{}", scope, fmt_block(lo, hi - 1))),
        serde_json::json!({"scope": scope, "lo": lo, "hi": hi}),
    )?;
    Ok(true)
}

/// Drop a summary and everything built on top of it. The log is untouched.
///
/// A parent that needed the dropped half cannot survive: it would be a block
/// with a missing half (I3), and the rebuild would ask for a summary that
/// no longer exists.
pub fn block_drop(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<Vec<(i64, i64)>> {
    if !is_aligned(lo, hi) || hi - lo < 2 {
        return crate::die(format!("{} is not a block.", fmt_block(lo, hi - 1)));
    }
    let t = len(conn, scope)?;
    let mut gone = Vec::new();
    let mut size = hi - lo;
    while size <= t {
        let mut st = conn.prepare(
            "SELECT lo, hi FROM block WHERE scope=?1 AND hi-lo=?2 AND lo<=?3 AND hi>=?4 ORDER BY lo",
        )?;
        let rows = st.query_map(params![scope, size, lo, hi], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        let drop: Vec<(i64, i64)> = rows.collect::<Result<Vec<_>, _>>()?;
        for (a, b) in drop {
            conn.execute(
                "DELETE FROM block WHERE scope=?1 AND lo=?2 AND hi=?3",
                params![scope, a, b],
            )?;
            gone.push((a, b));
        }
        size *= 2;
    }
    Ok(gone)
}

/// Blocks that can be built and have not been, smallest first.
/// Checks for actual missing slots by querying existing `lo` values, not just counts.
pub fn pending(conn: &Connection, scope: &str, t: i64) -> R<Vec<(i64, i64)>> {
    let mut todo = Vec::new();
    let mut size = 2i64;
    while size <= t {
        // Find which slots of this size exist by querying their `lo` values.
        let expected_slots = t / size;
        let have: std::collections::HashSet<i64> = {
            let mut st =
                conn.prepare("SELECT lo FROM block WHERE scope=?1 AND hi-lo=?2 ORDER BY lo")?;
            let rows = st.query_map(params![scope, size], |r| r.get(0))?;
            rows.collect::<Result<std::collections::HashSet<_>, _>>()?
        };
        // Find missing slots by checking each expected position.
        for k in 0..expected_slots {
            let expected_lo = k * size;
            if !have.contains(&expected_lo) {
                todo.push((expected_lo, (k + 1) * size));
            }
        }
        size *= 2;
    }
    Ok(todo)
}

pub fn pending_count(conn: &Connection, scope: &str, t: i64) -> R<usize> {
    Ok(pending(conn, scope, t)?.len())
}

pub fn fmt_block(lo: i64, hi_inclusive: i64) -> String {
    format!("{}-{}", lo, hi_inclusive)
}

pub fn parse_block(text: &str) -> R<(i64, i64)> {
    let (a, b) = text
        .split_once('-')
        .ok_or_else(|| crate::Error::Msg(format!("'{}' is not a block id.", text)))?;
    let lo: i64 = a
        .parse()
        .map_err(|_| crate::Error::Msg(format!("'{}' is not a block id.", text)))?;
    let hi_incl: i64 = b
        .parse()
        .map_err(|_| crate::Error::Msg(format!("'{}' is not a block id.", text)))?;
    let (lo, hi) = (lo, hi_incl + 1);
    if !is_aligned(lo, hi) || hi - lo < 2 {
        return crate::die(format!(
            "{} is not a block. Copy the id printed by wake, like 16-31.",
            text
        ));
    }
    Ok((lo, hi))
}

// ---------------------------------------------------------------- naps

pub fn nap_prompt(conn: &Connection, scope: &str, lo: i64, hi: i64, left: usize) -> R<String> {
    let body = if hi - lo <= RAW_MAX {
        slice(conn, scope, lo, hi)?
            .into_iter()
            .map(|(seq, day, text)| format!("  #{} {} {}", seq, day, text))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        let mid = (lo + hi) / 2;
        let mut parts = Vec::new();
        for (a, b) in [(lo, mid), (mid, hi)] {
            match block_get(conn, scope, a, b)? {
                Some(text) => parts.push(format!("  #{}-{} {}", a, b - 1, text)),
                None => {
                    return crate::die(format!(
                        "The summary of #{}-{} is blank. Run: rushd forget {}-{}",
                        a,
                        b - 1,
                        a,
                        b - 1
                    ))
                }
            }
        }
        parts.join("\n")
    };
    let tail = if left == 0 {
        String::new()
    } else if left == 1 {
        "\n1 compression remains after this one.".to_string()
    } else {
        format!("\n{} compressions remain after this one.", left)
    };
    Ok(format!(
        "Compress memories #{} of scope `{}` into one line of at most {} bytes.\n\
         Keep what has lasting effect, drop what does not. Invent nothing.\n\n{}\n{}\n\
         Run: rushd nap {} \"<your line>\" --scope {}",
        fmt_block(lo, hi - 1),
        scope,
        Settings::load(conn).entry_chars,
        body,
        tail,
        fmt_block(lo, hi - 1),
        scope
    ))
}

pub fn next_nap(conn: &Connection, scope: &str) -> R<Option<String>> {
    let t = len(conn, scope)?;
    let todo = pending(conn, scope, t)?;
    match todo.first() {
        Some(&(lo, hi)) => Ok(Some(nap_prompt(conn, scope, lo, hi, todo.len() - 1)?)),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------- reading

fn render_block(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<Option<String>> {
    if hi - lo == 1 {
        return Ok(get(conn, scope, lo)?.map(|(day, text)| format!("#{} {} {}", lo, day, text)));
    }
    Ok(block_get(conn, scope, lo, hi)?.map(|text| format!("#{}-{} {}", lo, hi - 1, text)))
}

fn cover_lines(
    conn: &Connection,
    scope: &str,
    budget: usize,
    t: i64,
) -> R<Result<Vec<String>, String>> {
    let mut lines: Vec<String> = Vec::new();
    for (lo, hi) in cover(t, budget) {
        match render_block(conn, scope, lo, hi)? {
            Some(line) => lines.push(line),
            None => {
                let nap = next_nap(conn, scope)?;
                let pending = pending_count(conn, scope, t)?;
                return Ok(Err(format!(
                    "Cannot wake: the memory context needs #{}, which is not compressed yet.\n\
                     Do the {} below, then run `rushd wake` again.\n\n{}",
                    fmt_block(lo, hi - 1),
                    plural(pending, "compression"),
                    nap.unwrap_or_default()
                )));
            }
        }
    }
    Ok(Ok(lines))
}

/// Read the memory. Returns the full document, already paged.
pub fn wake(
    conn: &Connection,
    scope: &str,
    budget: usize,
    part: usize,
    snapshot: Option<i64>,
) -> R<String> {
    let now = len(conn, scope)?;
    let t = snapshot.unwrap_or(now);
    if t > now {
        return crate::die(format!(
            "T={}, but the memory holds {} memories. Run: rushd wake",
            t, now
        ));
    }
    if t == 0 {
        return Ok(format!(
            "No memories yet in `{}`. Record the first with: rushd note \"<one line>\"\nYou are awake.",
            scope
        ));
    }
    let lines = match cover_lines(conn, scope, budget, t)? {
        Ok(lines) => lines,
        Err(msg) => return crate::die(msg),
    };
    let s = Settings::load(conn);
    let parts = paginate(&lines, s.part_lines, s.part_chars);
    if part == 0 || part > parts.len() {
        return crate::die(format!(
            "No part {}. The memory has {}.",
            part,
            plural(parts.len(), "part")
        ));
    }
    let mut out = String::new();
    if parts.len() > 1 {
        out.push_str(&format!(
            "Your memory `{}`, part {} of {}, oldest first ({}).\n",
            scope,
            part,
            parts.len(),
            plural(t as usize, "memory")
        ));
    }
    out.push_str(&parts[part - 1].join("\n"));
    if part < parts.len() {
        out.push_str(&format!(
            "\nNot awake yet. Run: rushd wake {} {}",
            part + 1,
            t
        ));
    } else {
        out.push_str("\nYou are awake.");
        if let Some(nap) = next_nap(conn, scope)? {
            out.push('\n');
            out.push_str(&nap);
        }
    }
    Ok(out)
}

/// Wake several scopes, splitting the budget between them.  Every line is
/// included: a worker brief must not stop at part 1 of a paged memory.
pub fn wake_many(conn: &Connection, scopes: &[String], budget: usize) -> R<String> {
    let mut out = String::new();
    let share = std::cmp::max(8, budget / std::cmp::max(1, scopes.len()));
    for scope in scopes {
        out.push_str(&format!("\n### memory `{}`\n", scope));
        let t = len(conn, scope)?;
        if t == 0 {
            out.push_str(&wake(conn, scope, share, 1, None)?);
        } else {
            match cover_lines(conn, scope, share, t)? {
                Err(msg) => out.push_str(&msg),
                Ok(lines) => {
                    out.push_str(&lines.join("\n"));
                    out.push_str("\nYou are awake.");
                    if let Some(nap) = next_nap(conn, scope)? {
                        out.push('\n');
                        out.push_str(&nap);
                    }
                }
            }
        }
        out.push('\n');
    }
    Ok(out.trim().to_string())
}

pub fn recall(conn: &Connection, scope: &str, pattern: &str, cap: usize) -> R<String> {
    // An empty pattern matches everything: that is a dump, not a search.
    if pattern.trim().is_empty() {
        return crate::die("recall needs a pattern");
    }
    let mut st =
        conn.prepare("SELECT seq, day, text FROM memory WHERE scope=?1 ORDER BY seq DESC")?;
    let mut rows = st.query(params![scope])?;
    let mut hits = 0usize;
    let mut out: Vec<String> = Vec::new();
    let mut size = 0usize;
    while let Some(r) = rows.next()? {
        let seq: i64 = r.get(0)?;
        let day: String = r.get(1)?;
        let text: String = r.get(2)?;
        let line = format!("#{} {} {}", seq, day, text);
        if !util::loose_match(pattern, &line) {
            continue;
        }
        hits += 1;
        size += line.len() + 1;
        out.push(line);
        while size > cap && out.len() > 1 {
            let gone = out.remove(0);
            size -= gone.len() + 1;
        }
    }
    if hits == 0 {
        return Ok("No match.".to_string());
    }
    // We collected newest first; present oldest first, like the log.
    out.reverse();
    let mut text = out.join("\n");
    if out.len() < hits {
        text.push_str(&format!(
            "\nNewest {} of {}. Narrow the pattern.",
            out.len(),
            plural(hits, "match")
        ));
    } else {
        text.push_str(&format!("\n{}.", plural(hits, "match")));
    }
    Ok(text)
}

pub fn zoom(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<String> {
    let t = len(conn, scope)?;
    if lo >= t {
        return crate::die(format!(
            "#{} is beyond the memory `{}`: it holds {}.",
            fmt_block(lo, hi - 1),
            scope,
            plural(t as usize, "memory")
        ));
    }
    let mid = (lo + hi) / 2;
    let mut out = Vec::new();
    for (a, b) in [(lo, mid), (mid, hi)] {
        if a >= t {
            continue;
        }
        match render_block(conn, scope, a, b)? {
            Some(line) => out.push(line),
            None => out.push(format!("#{}-{} not compressed yet", a, b - 1)),
        }
    }
    Ok(out.join("\n"))
}

pub fn forget(conn: &Connection, scope: &str, lo: i64, hi: i64) -> R<String> {
    let gone = block_drop(conn, scope, lo, hi)?;
    if gone.is_empty() {
        return crate::die(format!("No summary at {}.", fmt_block(lo, hi - 1)));
    }
    Ok(format!(
        "Forgot {}, from {} up. Run: rushd nap",
        plural(gone.len(), "summary"),
        fmt_block(gone[0].0, gone[0].1 - 1)
    ))
}

fn paginate(lines: &[String], max_lines: usize, max_chars: usize) -> Vec<Vec<String>> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut size = 0usize;
    for line in lines {
        let n = line.len() + 1;
        if !cur.is_empty() && (cur.len() >= max_lines || size + n > max_chars) {
            parts.push(std::mem::take(&mut cur));
            size = 0;
        }
        cur.push(line.clone());
        size += n;
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        return format!("1 {}", word);
    }
    if let Some(stem) = word.strip_suffix('y') {
        format!("{} {}ies", n, stem)
    } else if word.ends_with('s') || word.ends_with("ch") || word.ends_with('x') {
        format!("{} {}es", n, word)
    } else {
        format!("{} {}s", n, word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn
    }

    #[test]
    fn cover_tiles_exactly() {
        for t in 1..=300i64 {
            for budget in [1usize, 2, 5, 16, 96, 500] {
                let blocks = cover(t, budget);
                assert!(!blocks.is_empty(), "t={} budget={}", t, budget);
                // A budget below the minimum tiling is infeasible: the aligned
                // pow-2 tiling of [0,T) needs exactly popcount(T) blocks.
                let floor = (t as usize).count_ones() as usize;
                assert!(
                    blocks.len() <= budget.max(floor),
                    "t={} budget={} got {}",
                    t,
                    budget,
                    blocks.len()
                );
                let mut at = 0i64;
                for (lo, hi) in &blocks {
                    assert_eq!(*lo, at, "gap at t={} budget={} {:?}", t, budget, blocks);
                    assert!(hi > lo);
                    assert!(is_aligned(*lo, *hi), "unaligned {:?}", (lo, hi));
                    at = *hi;
                }
                assert_eq!(
                    at, t,
                    "did not reach T t={} budget={} {:?}",
                    t, budget, blocks
                );
            }
        }
    }

    #[test]
    fn forgetting_block_drops_dependent_parents() {
        let conn = mem();
        for i in 0..8 {
            append(&conn, "global", "2026-01-01", &format!("line {}", i)).unwrap();
        }
        // Build the tree by hand: halves, then parents.
        for (lo, hi) in [(0, 2), (2, 4), (4, 6), (6, 8), (0, 4), (4, 8), (0, 8)] {
            block_put(&conn, "global", lo, hi, "summary").unwrap();
        }
        block_drop(&conn, "global", 2, 4).unwrap();
        // The parent (0,4) needed the half (2,4): it cannot survive.
        let parents: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM block WHERE scope='global' AND lo<=0 AND hi>=4",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(parents, 0, "a block with a missing half must not survive");
        // The tree can still be rebuilt.
        assert!(nap_prompt(&conn, "global", 0, 8, 100).is_ok());
    }

    #[test]
    fn recall_refuses_an_empty_pattern() {
        let conn = mem();
        append(&conn, "global", "2026-01-01", "a secret").unwrap();
        assert!(recall(&conn, "global", "", 4000).is_err());
    }

    #[test]
    fn cover_is_finer_near_the_present() {
        let blocks = cover(1000, 8);
        let last = *blocks.last().unwrap();
        assert_eq!(last.1, 1000);
        assert!(blocks[0].1 - blocks[0].0 > last.1 - last.0);
    }

    #[test]
    fn cover_small_log_is_verbatim() {
        let blocks = cover(7, 96);
        assert_eq!(blocks.len(), 7);
        assert!(blocks.iter().all(|(a, b)| b - a == 1));
    }

    #[test]
    fn append_and_cover_render() {
        let conn = mem();
        for i in 0..20 {
            append(&conn, "global", "2026-01-01", &format!("fact {}", i)).unwrap();
        }
        assert_eq!(len(&conn, "global").unwrap(), 20);
        let out = wake(&conn, "global", 96, 1, None).unwrap();
        assert!(out.contains("fact 19"));
        assert!(out.contains("You are awake."));
    }

    #[test]
    fn nap_builds_and_forget_rebuilds() {
        let conn = mem();
        for i in 0..8 {
            append(&conn, "s", "2026-01-01", &format!("m{}", i)).unwrap();
        }
        let todo = pending(&conn, "s", 8).unwrap();
        assert_eq!(todo.first(), Some(&(0, 2)));
        assert!(block_put(&conn, "s", 0, 2, "zero and one").unwrap());
        assert!(block_get(&conn, "s", 0, 2).unwrap().is_some());
        // out of order is refused
        assert!(!block_put(&conn, "s", 6, 8, "six seven").unwrap());
        let gone = block_drop(&conn, "s", 0, 2).unwrap();
        assert_eq!(gone.len(), 1);
        assert!(block_get(&conn, "s", 0, 2).unwrap().is_none());
    }

    #[test]
    fn recall_is_newest_first_then_oldest() {
        let conn = mem();
        append(&conn, "g", "2026-01-01", "alpha one").unwrap();
        append(&conn, "g", "2026-01-02", "beta").unwrap();
        append(&conn, "g", "2026-01-03", "alpha two").unwrap();
        let out = recall(&conn, "g", "ALPHA", 10_000).unwrap();
        assert!(out.contains("#0"));
        assert!(out.contains("#2"));
        assert!(!out.contains("beta"));
    }

    #[test]
    fn scopes_are_independent() {
        let conn = mem();
        append(&conn, "a", "2026-01-01", "one").unwrap();
        append(&conn, "b", "2026-01-01", "two").unwrap();
        assert_eq!(len(&conn, "a").unwrap(), 1);
        assert_eq!(get(&conn, "b", 0).unwrap().unwrap().1, "two");
    }

    #[test]
    fn entry_chars_setting_limits_appends() {
        let conn = mem();
        Settings::save(&conn, "ENTRY_CHARS", serde_json::json!(10)).unwrap();
        assert!(append(&conn, "g", "2026-01-01", "12345678901").is_err());
        assert!(append(&conn, "g", "2026-01-01", "1234567890").is_ok());
    }

    #[test]
    fn part_settings_control_wake_pagination() {
        let conn = mem();
        append(&conn, "g", "2026-01-01", "one").unwrap();
        append(&conn, "g", "2026-01-01", "two").unwrap();
        Settings::save(&conn, "PART_LINES", serde_json::json!(1)).unwrap();
        let out = wake(&conn, "g", 96, 1, None).unwrap();
        assert!(out.contains("part 1 of 2"), "{}", out);
    }

    #[test]
    fn wake_many_includes_every_page() {
        let conn = mem();
        append(&conn, "g", "2026-01-01", "one").unwrap();
        append(&conn, "g", "2026-01-01", "two").unwrap();
        Settings::save(&conn, "PART_LINES", serde_json::json!(1)).unwrap();
        let out = wake_many(&conn, &["g".to_string()], 96).unwrap();
        assert!(out.contains("one") && out.contains("two"), "{}", out);
        assert!(!out.contains("Not awake yet"), "{}", out);
    }

    #[test]
    fn dropped_middle_block_is_requested_again() {
        let conn = mem();
        for i in 0..64 {
            append(&conn, "s", "2026-01-01", &format!("m{}", i)).unwrap();
        }
        // A complete tree: every aligned block of every size.
        for size in [2i64, 4, 8, 16, 32, 64] {
            let mut lo = 0;
            while lo < 64 {
                conn.execute(
                    "INSERT INTO block(scope,lo,hi,text) VALUES('s',?1,?2,'sum')",
                    rusqlite::params![lo, lo + size],
                )
                .unwrap();
                lo += size;
            }
        }
        // Forget the middle quarter.
        assert!(!block_drop(&conn, "s", 16, 32).unwrap().is_empty());
        let todo = pending(&conn, "s", 64).unwrap();
        assert!(
            todo.contains(&(16, 32)),
            "the dropped slot is never requested again: {:?}",
            todo
        );
        assert!(
            !todo.contains(&(32, 64)),
            "a block that already exists is offered again: {:?}",
            todo
        );
    }
}
