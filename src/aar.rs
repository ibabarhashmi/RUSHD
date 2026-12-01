//! After Action Review.  Four questions, answered from the store, not from
//! memory: what was supposed to happen, what did, why the difference, what
//! changes.  Lessons accumulate in `LESSONS.md`; the report is `AAR.md`.

use crate::effects;
use crate::kernel;
use crate::memory;
use crate::store::{self, R};
use crate::util;
use rusqlite::Connection;
use std::io::Write;
use std::path::Path;

pub struct Aar {
    pub at: String,
    pub tickets_open: i64,
    pub tickets_ended: i64,
    pub reports: i64,
    pub evals: i64,
    pub triggers: i64,
    pub memories: i64,
    pub failed_effects: Vec<(String, String, String)>,
    pub problems: Vec<(String, String, String, String)>,
    pub lessons: Vec<Lesson>,
    pub open_todo: Vec<String>,
    pub gate_red: Option<String>,
    pub handoff_ok: Option<bool>,
}

/// How much of the last run was new work and how much was a repeat.
#[derive(Debug, Default)]
pub struct Summary {
    pub new: usize,
    pub repeated: usize,
    pub gauges: usize,
}

pub fn collect(conn: &Connection) -> R<Aar> {
    let root = std::env::current_dir()?;
    collect_at(conn, &root)
}

pub fn collect_at(conn: &Connection, root: &Path) -> R<Aar> {
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let memories: i64 = {
        let scopes: Vec<String> = {
            let mut st = conn.prepare("SELECT DISTINCT scope FROM memory")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut n = 0;
        for s in scopes {
            n += memory::len(conn, &s)?;
        }
        n
    };
    Ok(Aar {
        at: util::now(),
        tickets_open: count("SELECT COUNT(*) FROM ticket WHERE state='open'"),
        tickets_ended: count("SELECT COUNT(*) FROM ticket WHERE state='ended'"),
        reports: count("SELECT COUNT(*) FROM report"),
        evals: count("SELECT COUNT(*) FROM eval"),
        triggers: count("SELECT COUNT(*) FROM trigger"),
        memories,
        failed_effects: effects::failed(conn)?,
        problems: store::problems(conn)?,
        lessons: derive_lessons(conn, root)?,
        open_todo: open_todo(root),
        gate_red: gate_red(root),
        handoff_ok: handoff_ok(root),
    })
}

/// The repository's open work, read from the same file the gate reads.
fn open_todo(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("TODO.md"))
        .map(|text| {
            text.lines()
                .filter_map(|l| {
                    let t = l.trim();
                    t.strip_prefix("- [ ]").map(|r| r.trim().to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The last failed gate, if the log has one.
fn gate_red(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("target/gate.log")).ok()?;
    text.lines()
        .find(|l| l.starts_with("FAIL "))
        .map(|l| l.to_string())
}

fn handoff_ok(root: &Path) -> Option<bool> {
    Some(crate::handoff::check(root).ok)
}

/// A lesson is a pattern in the data, not an opinion.  When a rule keeps
/// recurring, it belongs in AGENTS.md; this only names it.
///
/// Codes are closed on purpose. `Episode` codes can appear, clear and return,
/// so they are counted. `Gauge` codes are cumulative counters that never clear;
/// counting them would just count `rushd aar` invocations.
fn derive_lessons(conn: &Connection, root: &Path) -> R<Vec<Lesson>> {
    let mut lessons = Vec::new();
    let retried: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM effect WHERE attempts>1 AND state='done'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if retried > 0 {
        lessons.push(Lesson::gauge(
            "effect-retry",
            format!(
                "{} effects needed a retry: transient provider or slot pressure, not a domain bug.",
                retried
            ),
        ));
    }
    let stuck: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM problem WHERE code='stuck' AND cleared=0",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if stuck > 0 {
        lessons.push(Lesson::gauge(
            "stuck-limit",
            format!(
                "{} assignments hit the stuck limit: the turn budget or the brief is too small.",
                stuck
            ),
        ));
    }
    let exhausted: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM report WHERE kind='failed' AND text LIKE '%turn budget%'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if exhausted > 0 {
        lessons.push(Lesson::gauge(
            "turn-budget",
            format!(
                "{} workers ran out of turns: split the ticket instead of raising MAX_TURNS.",
                exhausted
            ),
        ));
    }
    let open = kernel::open_tickets(conn)?;
    if open.len() > 3 {
        lessons.push(Lesson::episode(
            "ticket-backlog",
            format!(
                "{} tickets are open: the person is the bottleneck, not the kernel.",
                open.len()
            ),
        ));
    }
    if let Some(failed) = gate_red(root) {
        // Keyed by the failing line: a different failure is a different lesson,
        // not the same slot reused.
        lessons.push(Lesson::episode_of(
            "gate-red",
            &failed,
            format!(
                "the last gate run was red ({}): fix it before new work.",
                failed
            ),
        ));
    }
    if handoff_ok(root) == Some(false) {
        lessons.push(Lesson::episode(
            "stale-handoff",
            "HANDOFF.md is stale: run ./scripts/handoff.sh before the next compaction.",
        ));
    }
    let todo = open_todo(root);
    if todo.len() > 5 {
        lessons.push(Lesson::episode(
            "todo-backlog",
            format!(
                "{} items are open in TODO.md: finish or cut before adding more.",
                todo.len()
            ),
        ));
    }
    Ok(lessons)
}

/// Whether a lesson can recur.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A condition that appears, clears and can return. Counted on a rising edge.
    Episode,
    /// A cumulative counter that never clears. Rendered, never counted.
    Gauge,
}

/// A lesson with a stable identity. `id` is what recurrence is keyed on, so it
/// must not carry a number that changes between runs; `text` may.
#[derive(Clone, Debug)]
pub struct Lesson {
    pub code: &'static str,
    pub kind: Kind,
    pub id: String,
    pub text: String,
}

impl Lesson {
    pub fn episode(code: &'static str, text: impl Into<String>) -> Lesson {
        Lesson {
            code,
            kind: Kind::Episode,
            id: code.to_string(),
            text: text.into(),
        }
    }

    /// An episode narrower than its code: two different gate failures are two
    /// lessons, not one slot that never recurs.
    pub fn episode_of(code: &'static str, id: impl AsRef<str>, text: impl Into<String>) -> Lesson {
        Lesson {
            code,
            kind: Kind::Episode,
            id: format!("{}:{}", code, id.as_ref()),
            text: text.into(),
        }
    }

    pub fn gauge(code: &'static str, text: impl Into<String>) -> Lesson {
        Lesson {
            code,
            kind: Kind::Gauge,
            id: code.to_string(),
            text: text.into(),
        }
    }
}

/// What a lesson looked like this run, after the counter was updated.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub code: &'static str,
    pub kind: Kind,
    pub text: String,
    pub count: Option<u64>,
    pub new: bool,
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn key_for(prefix: &str, lesson: &Lesson) -> String {
    format!("{}{}.{:016x}", prefix, lesson.code, fnv1a(&lesson.id))
}

/// The counter a lesson owns. `active` is what makes the count a recurrence
/// rather than an invocation count.
#[derive(Clone, Debug)]
struct LessonState {
    count: u64,
    active: bool,
    first: String,
    last: String,
}

impl LessonState {
    fn parse(key: &str, v: &serde_json::Value) -> R<LessonState> {
        let bad = |field: &str| {
            crate::Error::Msg(format!(
                "lesson counter {}: {} is missing or the wrong type",
                key, field
            ))
        };
        Ok(LessonState {
            count: v
                .get("count")
                .and_then(|x| x.as_u64())
                .ok_or_else(|| bad("count"))?,
            active: v
                .get("active")
                .and_then(|x| x.as_bool())
                .ok_or_else(|| bad("active"))?,
            first: v
                .get("first")
                .and_then(|x| x.as_str())
                .ok_or_else(|| bad("first"))?
                .to_string(),
            last: v
                .get("last")
                .and_then(|x| x.as_str())
                .ok_or_else(|| bad("last"))?
                .to_string(),
        })
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "count": self.count,
            "active": self.active,
            "first": self.first,
            "last": self.last,
        })
    }
}

/// One line, at most `memory::max_entry_chars()` bytes, cut on a char boundary.
/// `chars().take(n)` is not a byte limit: a lesson with any multibyte text would
/// abort inside `memory::check` after the counter had already advanced.
fn memory_line(text: &str) -> String {
    let line = util::one_line(text);
    let limit = memory::max_entry_chars();
    if line.len() <= limit {
        return line;
    }
    let mut end = limit.saturating_sub(3); // room for the ellipsis
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

fn stored_lessons(conn: &Connection, prefix: &str) -> R<Vec<(String, LessonState)>> {
    let keys: Vec<String> = {
        let mut st = conn.prepare("SELECT k FROM kv WHERE substr(k,1,length(?1))=?1 ORDER BY k")?;
        let rows = st.query_map(rusqlite::params![prefix], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(value) = store::kv_get_strict(conn, &key)? {
            out.push((key.clone(), LessonState::parse(&key, &value)?));
        }
    }
    Ok(out)
}

/// Count the lessons that are present this run and return them with their
/// counts. The durable copy of a lesson is written on its first sighting only.
pub fn record(conn: &Connection, scope: &str, lessons: &[Lesson]) -> R<Vec<Recorded>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let out = record_in(&tx, scope, lessons)?;
    tx.commit()?;
    Ok(out)
}

fn record_in(conn: &Connection, scope: &str, lessons: &[Lesson]) -> R<Vec<Recorded>> {
    let prefix = format!("lesson.{}.", scope);
    let mut stored = stored_lessons(conn, &prefix)?;
    let day = util::today();
    let present: Vec<(&Lesson, String)> = lessons
        .iter()
        .filter(|l| l.kind == Kind::Episode)
        .map(|l| (l, key_for(&prefix, l)))
        .collect();

    // A condition that is no longer present has cleared. Its count survives, so
    // the same condition returning later is a recurrence.
    for (key, state) in stored.iter_mut() {
        if state.active && !present.iter().any(|(_, k)| k == key) {
            state.active = false;
            store::kv_set(conn, key, &state.to_json())?;
        }
    }

    let mut counted: Vec<(&str, u64, bool)> = Vec::with_capacity(present.len());
    for (lesson, key) in &present {
        let (count, new) = match stored.iter().position(|(k, _)| k == key) {
            Some(i) => {
                if stored[i].1.active {
                    (stored[i].1.count, false)
                } else {
                    stored[i].1.count += 1;
                    stored[i].1.active = true;
                    stored[i].1.last = day.clone();
                    let state = stored[i].1.clone();
                    store::kv_set(conn, key, &state.to_json())?;
                    (state.count, true)
                }
            }
            None => {
                let state = LessonState {
                    count: 1,
                    active: true,
                    first: day.clone(),
                    last: day.clone(),
                };
                store::kv_set(conn, key, &state.to_json())?;
                stored.push((key.clone(), state));
                (1, true)
            }
        };
        if new && count == 1 {
            // The first sighting only. A later repeat keeps `count == 1` until
            // the condition clears, so `count` alone is not the test; `new`
            // separates the first sighting from a re-observation.
            let line = memory_line(&format!("[{}] {}", lesson.code, lesson.text));
            memory::append(conn, scope, &day, &line)?;
        }
        counted.push((key.as_str(), count, new));
    }

    let mut out = Vec::with_capacity(lessons.len());
    let mut next = 0usize;
    for lesson in lessons {
        match lesson.kind {
            Kind::Gauge => out.push(Recorded {
                code: lesson.code,
                kind: Kind::Gauge,
                text: lesson.text.clone(),
                count: None,
                new: false,
            }),
            Kind::Episode => {
                let (_, count, new) = counted[next];
                next += 1;
                out.push(Recorded {
                    code: lesson.code,
                    kind: Kind::Episode,
                    text: lesson.text.clone(),
                    count: Some(count),
                    new,
                });
            }
        }
    }
    Ok(out)
}

pub fn render(a: &Aar, recorded: &[Recorded]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# After Action Review — {}\n\n", a.at));
    out.push_str("## 1. What was supposed to happen?\n\n");
    out.push_str("Each trigger should be assessed once, become at most one ticket, be worked\n");
    out.push_str("inside its directory, and end with exactly one report and one reply.\n\n");
    out.push_str("## 2. What actually happened?\n\n");
    out.push_str(&format!(
        "- triggers {} · evals {} · reports {}\n- tickets {} open, {} ended\n- memories {}\n- failed effects {}\n- open problems {}\n- open TODO items {}\n- last gate {}\n- handoff {}\n\n",
        a.triggers,
        a.evals,
        a.reports,
        a.tickets_open,
        a.tickets_ended,
        a.memories,
        a.failed_effects.len(),
        a.problems.len(),
        a.open_todo.len(),
        a.gate_red.clone().unwrap_or_else(|| "green".to_string()),
        match a.handoff_ok {
            Some(true) => "fresh".to_string(),
            Some(false) => "STALE".to_string(),
            None => "unknown".to_string(),
        }
    ));
    if !a.failed_effects.is_empty() {
        out.push_str("Failed effects:\n");
        for (kind, key, err) in &a.failed_effects {
            out.push_str(&format!("- {}:{} — {}\n", kind, key, util::clip(err, 200)));
        }
        out.push('\n');
    }
    if !a.problems.is_empty() {
        out.push_str("Open problems:\n");
        for (code, r, text, at) in &a.problems {
            out.push_str(&format!(
                "- {} {} ({}): {}\n",
                code,
                r,
                at,
                util::clip(text, 200)
            ));
        }
        out.push('\n');
    }
    out.push_str("## 3. Why the difference?\n\n");
    if a.failed_effects.is_empty() && a.problems.is_empty() {
        out.push_str("No divergence recorded. The kernel and the reports agree.\n\n");
    } else {
        out.push_str("Divergence is in the effect layer or the problem log above; the domain\n");
        out.push_str("states (ticket, report, decision) stayed consistent.\n\n");
    }
    out.push_str("## 4. What changes?\n\n");
    if recorded.is_empty() {
        out.push_str("- Nothing. Do not invent work to look busy.\n");
    } else {
        for r in recorded {
            match (r.kind, r.count) {
                (Kind::Episode, Some(n)) => {
                    out.push_str(&format!("- `{}` ×{}: {}\n", r.code, n, r.text))
                }
                _ => out.push_str(&format!("- `{}` — gauge: {}\n", r.code, r.text)),
            }
        }
    }
    out
}

/// Write the report for the current directory.
pub fn write(conn: &Connection) -> R<(String, Summary)> {
    let root = std::env::current_dir()?;
    write_at(conn, &root)
}

/// Write the report, count its lessons, and record the new ones in memory so
/// the next wake recalls them.
///
/// Record first, then render, then write files. The reverse order leaves a
/// bullet behind when the record fails, and the next run counts one again.
pub fn write_at(conn: &Connection, root: &Path) -> R<(String, Summary)> {
    let scope = crate::config::default_project();
    write_at_scope(conn, root, &scope)
}

fn write_at_scope(conn: &Connection, root: &Path, scope: &str) -> R<(String, Summary)> {
    let a = collect_at(conn, root)?;
    let recorded = record(conn, scope, &a.lessons)?;
    let text = render(&a, &recorded);
    std::fs::write(root.join("AAR.md"), &text)?;

    // "New" is a first sighting, not a rising edge: a condition that clears
    // and returns is a repeat, and that is what the operator needs to see.
    let is_new = |r: &Recorded| r.new && r.count == Some(1);
    let summary = Summary {
        new: recorded.iter().filter(|r| is_new(r)).count(),
        repeated: recorded
            .iter()
            .filter(|r| r.count.is_some() && !is_new(r))
            .count(),
        gauges: recorded.iter().filter(|r| r.kind == Kind::Gauge).count(),
    };

    if summary.new > 0 {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("LESSONS.md"))?;
        writeln!(f, "\n## {} — aar", a.at)?;
        for r in recorded.iter().filter(|r| r.new) {
            writeln!(f, "- [{}] {}", r.code, util::one_line(&r.text))?;
        }
    }
    Ok((text, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// A throwaway store on disk: `store::open` owns the DDL, so the test sees
    /// exactly the schema the product sees.
    struct Store {
        dir: std::path::PathBuf,
        conn: Connection,
    }

    impl Store {
        fn new() -> Store {
            let dir = std::env::temp_dir().join(format!(
                "rushd-aar-unit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let conn = store::open(&dir.join("rushd.db")).expect("a store");
            Store { dir, conn }
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_recurring_episode_is_counted_and_written_once() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::episode("gate-red", "the last gate run was red");

        let first = record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");
        assert_eq!(first[0].count, Some(1), "first sighting");
        assert!(first[0].new, "the first sighting is a rising edge");

        // The condition clears, then returns.
        let quiet = record(&s.conn, scope, &[]).expect("record");
        assert!(quiet.is_empty(), "a quiet run records nothing");

        let again = record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");
        assert_eq!(again[0].count, Some(2), "the recurrence is counted");

        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            1,
            "one memory line, not one per run"
        );
    }

    #[test]
    fn a_repeat_without_a_clear_does_not_count() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::episode("todo-backlog", "6 items are open in TODO.md");

        let mut last = Vec::new();
        for _ in 0..4 {
            last = record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");
        }
        assert_eq!(
            last[0].count,
            Some(1),
            "the same condition seen again is not a recurrence"
        );
        assert!(!last[0].new, "only a rising edge is new");
    }

    #[test]
    fn a_gauge_is_rendered_but_never_counted() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::gauge("effect-retry", "2 effects needed a retry");

        for _ in 0..3 {
            let r = record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");
            assert_eq!(r[0].count, None, "a gauge has no recurrence count");
            assert!(!r[0].new, "a gauge never rises");
        }
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            0,
            "a gauge is not a durable lesson"
        );
        let rows: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM kv WHERE substr(k,1,7)='lesson.'",
                [],
                |r| r.get(0),
            )
            .expect("count");
        assert_eq!(rows, 0, "a gauge must not own a counter row");
    }

    #[test]
    fn a_multibyte_lesson_is_truncated_on_a_char_boundary() {
        let s = Store::new();
        let scope = "project:test";
        // 200 × "…" is 600 bytes, so the 280-byte limit is hit mid-rune.
        let text = format!("{}tail", "…".repeat(200));
        let lesson = Lesson::episode("gate-red", text);

        record(&s.conn, scope, std::slice::from_ref(&lesson))
            .expect("a multibyte lesson must not abort");

        let line: String = s
            .conn
            .query_row(
                "SELECT text FROM memory WHERE scope=?1",
                rusqlite::params![scope],
                |r| r.get(0),
            )
            .expect("a memory line");
        assert!(
            line.len() <= memory::max_entry_chars(),
            "{} bytes exceeds the {} byte limit",
            line.len(),
            memory::max_entry_chars()
        );
        assert!(line.is_char_boundary(line.len()), "valid UTF-8");
    }

    #[test]
    fn a_malformed_counter_errors_instead_of_resetting() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::episode("gate-red", "the last gate run was red");
        let key = key_for(&format!("lesson.{}.", scope), &lesson);
        s.conn
            .execute(
                "INSERT INTO kv(k,v) VALUES(?1,?2)",
                rusqlite::params![key, "{not json"],
            )
            .expect("seed a corrupt row");

        let err = record(&s.conn, scope, std::slice::from_ref(&lesson))
            .expect_err("a corrupt counter must not silently reset to one");
        assert!(
            err.to_string().contains(&key),
            "the error names the row: {}",
            err
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            0,
            "nothing was written on the failed run"
        );
    }

    #[test]
    fn a_second_run_counts_the_repeat_instead_of_appending() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(root.join("target")).expect("root");
        std::fs::write(
            root.join("TODO.md"),
            "- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four\n- [ ] five\n- [ ] six\n",
        )
        .expect("todo");
        std::fs::write(root.join("target/gate.log"), "FAIL  build\n").expect("gate log");

        let (aar1, first) = write_at_scope(&s.conn, &root, scope).expect("first run");
        assert!(
            first.new >= 2,
            "todo-backlog and gate-red are new: {:?}",
            first
        );
        assert!(aar1.contains("todo-backlog"), "{}", aar1);
        assert!(aar1.contains("gate-red"), "{}", aar1);
        let lines = memory::len(&s.conn, scope).expect("len");
        assert_eq!(
            lines, first.new as i64,
            "one memory line per lesson, not per run"
        );

        // Both conditions clear. The counter must survive; the lesson must not
        // be written again.
        std::fs::write(root.join("TODO.md"), "# TODO\n\nNothing open.\n").expect("todo");
        std::fs::remove_file(root.join("target/gate.log")).expect("clear gate log");
        let (_, quiet) = write_at_scope(&s.conn, &root, scope).expect("quiet run");
        assert_eq!(
            quiet.new, 0,
            "nothing is new while the conditions are clear"
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            lines,
            "a quiet run writes nothing"
        );

        // Both conditions return. That is a recurrence, not a first sighting.
        std::fs::write(
            root.join("TODO.md"),
            "- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four\n- [ ] five\n- [ ] six\n",
        )
        .expect("todo");
        std::fs::write(root.join("target/gate.log"), "FAIL  build\n").expect("gate log");
        let (aar3, back) = write_at_scope(&s.conn, &root, scope).expect("return run");
        assert_eq!(back.new, 0, "a returning condition is not a first sighting");
        assert!(back.repeated >= 2, "it is a repeat: {:?}", back);
        assert!(
            aar3.contains("`gate-red` ×2"),
            "the repeat is counted:\n{}",
            aar3
        );
        assert!(
            aar3.contains("`todo-backlog` ×2"),
            "the repeat is counted:\n{}",
            aar3
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            lines,
            "no duplicate memory line"
        );

        let lessons = std::fs::read_to_string(root.join("LESSONS.md")).expect("lessons");
        assert_eq!(
            lessons.matches("- [").count(),
            first.new,
            "one bullet per lesson, not per run"
        );
        assert!(root.join("AAR.md").exists(), "the report lands in the root");
    }

    #[test]
    fn a_durable_lesson_carries_its_code() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::episode("gate-red", "the last gate run was red");
        record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");

        let line: String = s
            .conn
            .query_row(
                "SELECT text FROM memory WHERE scope=?1",
                rusqlite::params![scope],
                |r| r.get(0),
            )
            .expect("a memory line");
        assert!(
            line.contains("gate-red"),
            "the code identifies the lesson in memory: {}",
            line
        );
    }
}
