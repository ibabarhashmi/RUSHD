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

pub fn collect_at(conn: &Connection, root: &Path) -> R<Aar> {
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
        tickets_open: store::count(conn, "SELECT COUNT(*) FROM ticket WHERE state='open'")?,
        tickets_ended: store::count(conn, "SELECT COUNT(*) FROM ticket WHERE state='ended'")?,
        reports: store::count(conn, "SELECT COUNT(*) FROM report")?,
        evals: store::count(conn, "SELECT COUNT(*) FROM eval")?,
        triggers: store::count(conn, "SELECT COUNT(*) FROM trigger")?,
        memories,
        failed_effects: effects::failed(conn)?,
        problems: store::problems(conn)?,
        lessons: derive_lessons(conn, root)?,
        open_todo: open_todo(root),
        gate_red: gate_red(root).map(|(_, line)| line),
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

/// The last failed gate, if the log has one. The step name is the stable
/// part; the detail changes every time the step fails.
fn gate_red(root: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(root.join("target/gate.log")).ok()?;
    let line = text.lines().find(|l| l.starts_with("FAIL "))?;
    let name = line.split_whitespace().nth(1).unwrap_or("gate").to_string();
    Some((name, line.to_string()))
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
    let retried = store::count(
        conn,
        "SELECT COUNT(*) FROM effect WHERE attempts>1 AND state='done'",
    )?;
    if retried > 0 {
        lessons.push(Lesson::gauge(
            "effect-retry",
            format!(
                "{} effects needed a retry: transient provider or slot pressure, not a domain bug.",
                retried
            ),
        ));
    }
    let stuck = store::count(
        conn,
        "SELECT COUNT(*) FROM problem WHERE code='stuck' AND cleared=0",
    )?;
    if stuck > 0 {
        lessons.push(Lesson::gauge(
            "stuck-limit",
            format!(
                "{} tickets are stuck right now: no heartbeat for the stuck window, so the \
                 turn budget or the brief is too small for them.",
                stuck
            ),
        ));
    }
    let exhausted = store::count(
        conn,
        "SELECT COUNT(*) FROM report WHERE kind='failed' AND text LIKE '%turn budget%'",
    )?;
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
    if let Some((name, line)) = gate_red(root) {
        // Keyed by the failing step, not the whole line: the detail changes
        // every time, the step does not.
        lessons.push(Lesson::episode_of(
            "gate-red",
            &name,
            format!(
                "the last gate run was red ({}): fix it before new work.",
                line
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

    /// A stable marker for the lesson. It keys the `LESSONS.md` write, so it
    /// has to separate two lessons that share a code.
    pub fn marker(&self) -> String {
        if self.id == self.code {
            self.code.to_string()
        } else {
            format!("{}#{:08x}", self.code, fnv1a(&self.id))
        }
    }
}

/// What a lesson looked like this run, after the counter was updated.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub code: &'static str,
    pub kind: Kind,
    pub text: String,
    pub marker: String,
    pub count: Option<u64>,
    /// The first time this lesson was ever seen, not the first time it came
    /// back. A recurrence is a repeat, not a new lesson.
    pub first: bool,
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The kv prefix a scope owns. The scope length is part of the key, so
/// `project:a` can never reach the rows of `project:a.b`.
fn key_prefix(scope: &str) -> String {
    format!("lesson.{}:{}", scope.chars().count(), scope)
}

fn key_for(scope: &str, lesson: &Lesson) -> String {
    format!(
        "{}.{}.{:016x}",
        key_prefix(scope),
        lesson.code,
        fnv1a(&lesson.id)
    )
}

/// The counter a lesson owns. `active` is what makes the count a recurrence
/// rather than an invocation count.
#[derive(Clone, Debug)]
struct LessonState {
    code: String,
    text: String,
    marker: String,
    count: u64,
    active: bool,
    seen: bool,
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
        let text = |field: &str| {
            v.get(field)
                .and_then(|x| x.as_str())
                .ok_or_else(|| bad(field))
                .map(|s| s.to_string())
        };
        Ok(LessonState {
            code: text("code")?,
            text: text("text")?,
            marker: text("marker")?,
            count: v
                .get("count")
                .and_then(|x| x.as_u64())
                .ok_or_else(|| bad("count"))?,
            active: v
                .get("active")
                .and_then(|x| x.as_bool())
                .ok_or_else(|| bad("active"))?,
            seen: v
                .get("seen")
                .and_then(|x| x.as_bool())
                .ok_or_else(|| bad("seen"))?,
            first: text("first")?,
            last: text("last")?,
        })
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "code": self.code,
            "text": self.text,
            "marker": self.marker,
            "count": self.count,
            "active": self.active,
            "seen": self.seen,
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

fn stored_lessons(conn: &Connection, scope: &str) -> R<Vec<(String, LessonState)>> {
    let prefix = format!("{}.", key_prefix(scope));
    let keys: Vec<String> = {
        let mut st = conn.prepare("SELECT k FROM kv WHERE substr(k,1,length(?1))=?1 ORDER BY k")?;
        let rows = st.query_map(rusqlite::params![prefix], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let value = store::kv_get_strict(conn, &key)?
            .ok_or_else(|| crate::Error::Msg(format!("lesson counter {} vanished", key)))?;
        out.push((key.clone(), LessonState::parse(&key, &value)?));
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

/// The rising-edge rule, inside a transaction the caller owns.
///
/// Present and not active: the condition came back, so the count goes up.
/// Present and active: nothing changed. Absent and active: the condition
/// cleared, so the flag drops and the count survives.
fn record_in(conn: &Connection, scope: &str, lessons: &[Lesson]) -> R<Vec<Recorded>> {
    let mut stored = stored_lessons(conn, scope)?;
    let day = util::today();
    let present: Vec<(&Lesson, String)> = lessons
        .iter()
        .filter(|l| l.kind == Kind::Episode)
        .map(|l| (l, key_for(scope, l)))
        .collect();

    for (key, state) in stored.iter_mut() {
        if state.active && !present.iter().any(|(_, k)| k == key) {
            state.active = false;
            store::kv_set(conn, key, &state.to_json())?;
        }
    }

    let mut counted: Vec<(&str, u64, bool)> = Vec::with_capacity(present.len());
    for (lesson, key) in &present {
        let index = stored.iter().position(|(k, _)| k == key);
        let (count, first) = match index {
            Some(i) => {
                let state = &mut stored[i].1;
                let first = !state.seen;
                if first {
                    state.seen = true;
                    state.count = 1;
                    state.first = day.clone();
                } else if !state.active {
                    state.count += 1;
                }
                state.active = true;
                state.last = day.clone();
                state.text = lesson.text.clone();
                let state = state.clone();
                store::kv_set(conn, key, &state.to_json())?;
                (state.count, first)
            }
            None => {
                let state = LessonState {
                    code: lesson.code.to_string(),
                    text: lesson.text.clone(),
                    marker: lesson.marker(),
                    count: 1,
                    active: true,
                    seen: true,
                    first: day.clone(),
                    last: day.clone(),
                };
                store::kv_set(conn, key, &state.to_json())?;
                stored.push((key.clone(), state.clone()));
                (state.count, true)
            }
        };
        if first {
            let line = memory_line(&format!("[{}] {}", lesson.code, lesson.text));
            memory::append(conn, scope, &day, &line)?;
        }
        counted.push((key.as_str(), count, first));
    }

    let mut out = Vec::with_capacity(lessons.len());
    let mut next = 0usize;
    for lesson in lessons {
        match lesson.kind {
            Kind::Gauge => out.push(Recorded {
                code: lesson.code,
                kind: Kind::Gauge,
                text: lesson.text.clone(),
                marker: lesson.marker(),
                count: None,
                first: false,
            }),
            Kind::Episode => {
                let (_, count, first) = counted[next];
                next += 1;
                out.push(Recorded {
                    code: lesson.code,
                    kind: Kind::Episode,
                    text: lesson.text.clone(),
                    marker: lesson.marker(),
                    count: Some(count),
                    first,
                });
            }
        }
    }
    Ok(out)
}

fn render(a: &Aar, recorded: &[Recorded], stored: &[(String, LessonState)]) -> String {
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
    let carried: Vec<&LessonState> = stored
        .iter()
        .map(|(_, s)| s)
        .filter(|s| !s.active)
        .collect();
    out.push_str(
        "## 4. What changes?

",
    );
    if recorded.is_empty() && carried.is_empty() {
        out.push_str(
            "- Nothing. Do not invent work to look busy.
",
        );
    } else {
        for r in recorded {
            match (r.kind, r.count) {
                (Kind::Episode, Some(n)) => out.push_str(&format!(
                    "- `{}` ×{}: {}
",
                    r.code, n, r.text
                )),
                _ => out.push_str(&format!(
                    "- `{}` — gauge: {}
",
                    r.code, r.text
                )),
            }
        }
    }
    if !carried.is_empty() {
        out.push_str(
            "
### Known but not present now

",
        );
        for s in &carried {
            out.push_str(&format!(
                "- `{}` ×{} (last seen {}): {}
",
                s.code, s.count, s.last, s.text
            ));
        }
    }
    out
}

/// Write the report for the current directory.
pub fn write(conn: &Connection) -> R<(String, Summary)> {
    let root = std::env::current_dir()?;
    write_at(conn, &root)
}

/// Write the report for a root. The scope follows the root, so a command run
/// against another tree does not write into the scope it was launched from.
pub fn write_at(conn: &Connection, root: &Path) -> R<(String, Summary)> {
    let scope = crate::config::project_scope(root);
    write_at_scope(conn, root, &scope)
}

fn write_at_scope(conn: &Connection, root: &Path, scope: &str) -> R<(String, Summary)> {
    // The sample and the count share one transaction: two concurrent runs must
    // not read the world at different moments and disagree about what recurred.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let a = collect_at(&tx, root)?;
    let recorded = record_in(&tx, scope, &a.lessons)?;
    let stored = stored_lessons(&tx, scope)?;
    let text = render(&a, &recorded, &stored);

    let summary = Summary {
        new: recorded.iter().filter(|r| r.first).count(),
        repeated: recorded
            .iter()
            .filter(|r| r.count.is_some() && !r.first)
            .count(),
        gauges: recorded.iter().filter(|r| r.kind == Kind::Gauge).count(),
    };

    // The files are written before the commit and keyed by a stable marker, so
    // a crash between the write and the commit cannot lose a bullet and a
    // retry cannot duplicate one.
    let lessons_path = root.join("LESSONS.md");
    let existing = std::fs::read_to_string(&lessons_path).unwrap_or_default();
    let mut bullets: Vec<&LessonState> = Vec::new();
    for (_, state) in &stored {
        if !existing.contains(&format!("[{}]", state.marker)) {
            bullets.push(state);
        }
    }
    if !bullets.is_empty() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&lessons_path)?;
        writeln!(
            f,
            "
## {} — aar",
            a.at
        )?;
        for state in &bullets {
            writeln!(f, "- [{}] {}", state.marker, util::one_line(&state.text))?;
        }
        crate::store::restrict(&lessons_path);
    }
    let aar_path = root.join("AAR.md");
    std::fs::write(&aar_path, &text)?;
    crate::store::restrict(&aar_path);
    tx.commit()?;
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
        assert!(
            first[0].first,
            "the first sighting is the first time it was seen"
        );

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
    fn the_aar_refuses_to_count_a_broken_store() {
        // A count that cannot be read is an error: the aar must not report
        // zeros for a store it could not count.
        let s = Store::new();
        s.conn.execute("DROP TABLE trigger", []).unwrap();
        let err = match collect_at(&s.conn, &s.dir) {
            Ok(_) => panic!("the aar must not report a store it cannot count"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("trigger"),
            "the error must name what it could not count: {}",
            err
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
        assert!(!last[0].first, "a re-observation is not a first sighting");
    }

    #[test]
    fn a_gauge_is_rendered_but_never_counted() {
        let s = Store::new();
        let scope = "project:test";
        let lesson = Lesson::gauge("effect-retry", "2 effects needed a retry");

        for _ in 0..3 {
            let r = record(&s.conn, scope, std::slice::from_ref(&lesson)).expect("record");
            assert_eq!(r[0].count, None, "a gauge has no recurrence count");
            assert!(!r[0].first, "a gauge is never a first sighting");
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
        let key = key_for(scope, &lesson);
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
    fn a_cleared_lesson_is_still_reported() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(&root).expect("root");
        std::fs::write(
            root.join("TODO.md"),
            "- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four\n- [ ] five\n- [ ] six\n",
        )
        .expect("todo");

        write_at_scope(&s.conn, &root, scope).expect("first run");
        std::fs::write(root.join("TODO.md"), "# TODO\n").expect("clear");
        let (aar, _) = write_at_scope(&s.conn, &root, scope).expect("cleared run");

        assert!(
            aar.contains("Known but not present now"),
            "a lesson that is gone is still a lesson:\n{}",
            aar
        );
        assert!(
            aar.contains("`todo-backlog` ×1 (last seen "),
            "the count and the day survive:\n{}",
            aar
        );
    }

    #[test]
    fn a_missing_bullet_is_written_on_the_next_run() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(&root).expect("root");

        write_at_scope(&s.conn, &root, scope).expect("first run");
        let lessons = std::fs::read_to_string(root.join("LESSONS.md")).expect("lessons");
        assert!(lessons.contains("[stale-handoff]"), "{}", lessons);

        // The file is lost. The counter still knows the lesson, so the next run
        // must put the bullet back, and must not put it back twice.
        std::fs::write(root.join("LESSONS.md"), "").expect("lose the file");
        write_at_scope(&s.conn, &root, scope).expect("healing run");
        let healed = std::fs::read_to_string(root.join("LESSONS.md")).expect("lessons");
        assert!(healed.contains("[stale-handoff]"), "restored: {}", healed);
        assert_eq!(
            healed.matches("[stale-handoff]").count(),
            1,
            "and not duplicated: {}",
            healed
        );
    }

    #[test]
    fn scopes_do_not_share_counters() {
        let s = Store::new();
        let lesson = Lesson::episode("todo-backlog", "6 items are open in TODO.md");

        record(&s.conn, "project:a", std::slice::from_ref(&lesson)).expect("a");
        record(&s.conn, "project:a.b", std::slice::from_ref(&lesson)).expect("a.b");

        // Clearing one scope must not touch the rows of the other.
        record(&s.conn, "project:a", &[]).expect("clear a");
        let again = record(&s.conn, "project:a.b", std::slice::from_ref(&lesson)).expect("a.b");
        assert_eq!(
            again[0].count,
            Some(1),
            "the neighbouring scope's count was cleared by accident"
        );
    }

    #[test]
    fn the_scope_follows_the_root_not_the_cwd() {
        let s = Store::new();
        let root = s.dir.join("repo");
        std::fs::create_dir_all(&root).expect("root");

        write_at(&s.conn, &root).expect("write");

        let scope = crate::config::project_scope(&root);
        assert_ne!(
            scope,
            crate::config::default_project(),
            "the root is not the working directory"
        );
        assert!(
            memory::len(&s.conn, &scope).expect("len") >= 1,
            "the lesson is in the root's scope"
        );
        assert_eq!(
            memory::len(&s.conn, &crate::config::default_project()).expect("len"),
            0,
            "and not in the scope of the directory it was launched from"
        );
    }

    #[test]
    fn the_same_failing_step_is_one_lesson_and_another_step_is_another() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(root.join("target")).expect("root");
        let log = root.join("target/gate.log");

        std::fs::write(
            &log,
            "FAIL  aar   expected two new lessons, got Summary { new: 2 }",
        )
        .expect("gate log");
        let (_, first) = write_at_scope(&s.conn, &root, scope).expect("first run");
        assert!(first.new >= 1, "the red gate is a lesson: {:?}", first);

        // The gate goes green, so the lesson clears.
        std::fs::remove_file(&log).expect("clear");
        let (_, quiet) = write_at_scope(&s.conn, &root, scope).expect("quiet run");
        assert_eq!(quiet.new, 0, "a cleared step is not a new lesson");

        // The same step fails again with a different detail: same lesson.
        std::fs::write(
            &log,
            "FAIL  aar   expected two new lessons, got Summary { new: 3 }",
        )
        .expect("gate log");
        let (aar, back) = write_at_scope(&s.conn, &root, scope).expect("return run");
        assert_eq!(back.new, 0, "the same step is not a new lesson");
        assert!(
            aar.contains("×2: the last gate run was red"),
            "the step recurred:\n{}",
            aar
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            first.new as i64,
            "one memory line per lesson"
        );

        // A different step is a different lesson.
        std::fs::remove_file(&log).expect("clear");
        write_at_scope(&s.conn, &root, scope).expect("quiet run");
        std::fs::write(&log, "FAIL test").expect("gate log");
        let (_, other) = write_at_scope(&s.conn, &root, scope).expect("other step");
        assert_eq!(
            other.new, 1,
            "another failing step is another lesson: {:?}",
            other
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            first.new as i64 + 1,
            "and it gets its own line"
        );
    }

    #[test]
    fn two_concurrent_runs_count_one_sighting() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(&root).expect("root");
        let path = s.dir.join("rushd.db");

        let first = store::open(&path).expect("one connection");
        let second = store::open(&path).expect("another connection");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (root_a, root_b) = (root.clone(), root.clone());
        let (bar_a, bar_b) = (barrier.clone(), barrier.clone());

        let a = std::thread::spawn(move || {
            bar_a.wait();
            write_at_scope(&first, &root_a, scope)
        });
        let b = std::thread::spawn(move || {
            bar_b.wait();
            write_at_scope(&second, &root_b, scope)
        });
        a.join().expect("thread").expect("run one");
        b.join().expect("thread").expect("run two");

        let states = stored_lessons(&s.conn, scope).expect("stored");
        assert_eq!(states.len(), 1, "one condition, one counter");
        assert_eq!(
            states[0].1.count, 1,
            "two runs of one condition is one sighting, not two"
        );
        assert_eq!(
            memory::len(&s.conn, scope).expect("len"),
            1,
            "one memory line"
        );
        let lessons = std::fs::read_to_string(root.join("LESSONS.md")).expect("lessons");
        assert_eq!(
            lessons.matches("[stale-handoff]").count(),
            1,
            "one bullet: {}",
            lessons
        );
    }

    #[test]
    fn a_new_and_a_recurring_lesson_in_one_run_write_one_bullet_each() {
        let s = Store::new();
        let scope = "project:test";
        let root = s.dir.join("repo");
        std::fs::create_dir_all(root.join("target")).expect("root");
        let backlog = "- [ ] one\n- [ ] two\n- [ ] three\n- [ ] four\n- [ ] five\n- [ ] six\n";

        // todo-backlog appears.
        std::fs::write(root.join("TODO.md"), backlog).expect("todo");
        write_at_scope(&s.conn, &root, scope).expect("run one");

        // It clears, and gate-red appears instead.
        std::fs::write(root.join("TODO.md"), "# TODO\n").expect("clear");
        std::fs::write(root.join("target/gate.log"), "FAIL build").expect("gate log");
        write_at_scope(&s.conn, &root, scope).expect("run two");

        // Now both are present: one is coming back, one is already known.
        std::fs::write(root.join("TODO.md"), backlog).expect("todo");
        let (_, summary) = write_at_scope(&s.conn, &root, scope).expect("run three");
        assert_eq!(summary.new, 0, "neither is a first sighting: {:?}", summary);

        let lessons = std::fs::read_to_string(root.join("LESSONS.md")).expect("lessons");
        assert_eq!(
            lessons.matches("[todo-backlog]").count(),
            1,
            "the returning lesson is not written twice: {}",
            lessons
        );
        assert_eq!(
            lessons.matches("[gate-red").count(),
            1,
            "the known lesson is not written again: {}",
            lessons
        );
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
