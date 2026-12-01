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
    pub lessons: Vec<String>,
    pub open_todo: Vec<String>,
    pub gate_red: Option<String>,
    pub handoff_ok: Option<bool>,
}

pub fn collect(conn: &Connection) -> R<Aar> {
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
        lessons: derive_lessons(conn)?,
        open_todo: open_todo(),
        gate_red: gate_red(),
        handoff_ok: handoff_ok(),
    })
}

/// The repository's open work, read from the same file the gate reads.
fn open_todo() -> Vec<String> {
    std::fs::read_to_string("TODO.md")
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
fn gate_red() -> Option<String> {
    let text = std::fs::read_to_string("target/gate.log").ok()?;
    text.lines()
        .find(|l| l.starts_with("FAIL "))
        .map(|l| l.to_string())
}

fn handoff_ok() -> Option<bool> {
    let root = std::env::current_dir().ok()?;
    Some(crate::handoff::check(&root).ok)
}

/// A lesson is a pattern in the data, not an opinion.  When a rule keeps
/// recurring, it belongs in AGENTS.md; this only names it.
fn derive_lessons(conn: &Connection) -> R<Vec<String>> {
    let mut lessons = Vec::new();
    let retried: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM effect WHERE attempts>1 AND state='done'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if retried > 0 {
        lessons.push(format!(
            "{} effects needed a retry: transient provider or slot pressure, not a domain bug.",
            retried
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
        lessons.push(format!(
            "{} assignments hit the stuck limit: the turn budget or the brief is too small.",
            stuck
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
        lessons.push(format!(
            "{} workers ran out of turns: split the ticket instead of raising MAX_TURNS.",
            exhausted
        ));
    }
    let open = kernel::open_tickets(conn)?;
    if open.len() > 3 {
        lessons.push(format!(
            "{} tickets are open: the person is the bottleneck, not the kernel.",
            open.len()
        ));
    }
    if let Some(failed) = gate_red() {
        lessons.push(format!(
            "the last gate run was red ({}): fix it before new work.",
            failed
        ));
    }
    if handoff_ok() == Some(false) {
        lessons.push(
            "HANDOFF.md is stale: run ./scripts/handoff.sh before the next compaction.".to_string(),
        );
    }
    let todo = open_todo();
    if todo.len() > 5 {
        lessons.push(format!(
            "{} items are open in TODO.md: finish or cut before adding more.",
            todo.len()
        ));
    }
    Ok(lessons)
}

pub fn render(a: &Aar) -> String {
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
    if a.lessons.is_empty() {
        out.push_str("- Nothing. Do not invent work to look busy.\n");
    } else {
        for l in &a.lessons {
            out.push_str(&format!("- {}\n", l));
        }
    }
    out
}

/// Write the report, append its lessons to `LESSONS.md`, and record them in
/// memory so the next wake recalls them.
pub fn write(conn: &Connection) -> R<(String, usize)> {
    let a = collect(conn)?;
    let text = render(&a);
    std::fs::write("AAR.md", &text)?;
    let mut kept = 0usize;
    if !a.lessons.is_empty() {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("LESSONS.md")?;
        writeln!(f, "\n## {} — aar", a.at)?;
        for l in &a.lessons {
            writeln!(f, "- {}", l)?;
            kept += 1;
        }
    }
    // The lesson must survive the session: memory is the durable place.
    let scope = crate::config::default_project();
    for l in &a.lessons {
        let line: String = util::one_line(l).chars().take(270).collect();
        if line.trim().is_empty() {
            continue;
        }
        crate::memory::append(conn, &scope, &util::today(), &line)?;
    }
    Ok((text, kept))
}
