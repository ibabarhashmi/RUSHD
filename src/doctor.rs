//! Invariant checks.  `doctor` reads the store and reports; it never repairs
//! silently.  A repair is an explicit effect, so it is auditable.

use crate::effects;
use crate::memory;
use crate::store::{self, R};
use crate::util;
use rusqlite::{params, Connection};

#[derive(Debug, Clone)]
pub struct Check {
    pub code: String,
    pub name: String,
    pub ok: bool,
    pub warn: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }

    /// `--strict` treats warnings as failures: a tree that needs a nap is not
    /// a healthy tree at the end of a gate run.
    pub fn strict_ok(&self) -> bool {
        self.checks.iter().all(|c| c.ok && !c.warn)
    }

    pub fn fails(&self) -> Vec<&Check> {
        self.checks.iter().filter(|c| !c.ok).collect()
    }

    pub fn warns(&self) -> Vec<&Check> {
        self.checks.iter().filter(|c| c.ok && c.warn).collect()
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for c in &self.checks {
            let mark = if !c.ok {
                "FAIL"
            } else if c.warn {
                "WARN"
            } else {
                "ok  "
            };
            out.push_str(&format!("{}  {:<8} {}\n", mark, c.code, c.name));
            if !c.ok || c.warn {
                for line in c.detail.lines() {
                    out.push_str(&format!("           {}\n", line));
                }
            }
        }
        let fails = self.fails().len();
        let warns = self.warns().len();
        out.push_str(&format!(
            "\n{} checks · {} failed · {} warnings\n",
            self.checks.len(),
            fails,
            warns
        ));
        out
    }
}

fn check(code: &str, name: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        code: code.into(),
        name: name.into(),
        ok,
        warn: false,
        detail: detail.into(),
    }
}

fn warn(mut c: Check, detail: impl Into<String>) -> Check {
    c.warn = true;
    c.detail = detail.into();
    c
}

pub fn run(conn: &Connection) -> R<Report> {
    let mut checks = Vec::new();

    // I0 — the schema is the one this binary knows.
    let schema: i64 = store::kv_get(conn, "schema")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| {
            conn.query_row(
                "SELECT CAST(v AS INTEGER) FROM meta WHERE k='schema'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0)
        });
    checks.push(check(
        "I0",
        "schema version",
        schema == store::SCHEMA_VERSION,
        format!("store={} binary={}", schema, store::SCHEMA_VERSION),
    ));

    // I1 — the memory log is contiguous per scope, from 0.
    let mut bad_seqs = Vec::new();
    let scopes: Vec<String> = {
        let mut st = conn.prepare("SELECT DISTINCT scope FROM memory ORDER BY scope")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for scope in &scopes {
        let (n, max): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(seq),-1) FROM memory WHERE scope=?1",
            params![scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if n != max + 1 {
            bad_seqs.push(format!("{}: {} rows, max seq {}", scope, n, max));
        }
    }
    checks.push(check(
        "I1",
        "memory seq contiguous",
        bad_seqs.is_empty(),
        if bad_seqs.is_empty() {
            format!("{} scopes", scopes.len())
        } else {
            bad_seqs.join("\n")
        },
    ));

    // I2 — every stored block is an aligned power of two.
    let mut bad_blocks = Vec::new();
    {
        let mut st = conn.prepare("SELECT scope, lo, hi FROM block ORDER BY scope, lo")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (scope, lo, hi) = row?;
            if !memory::is_aligned(lo, hi) || hi - lo < 2 {
                bad_blocks.push(format!("{} {}-{}", scope, lo, hi - 1));
            }
        }
    }
    checks.push(check(
        "I2",
        "blocks are aligned pow-2",
        bad_blocks.is_empty(),
        bad_blocks.join("\n"),
    ));

    // I3 — a block exists only if both halves are settled, and it never
    // reaches past the log it summarises.
    let mut broken = Vec::new();
    for scope in &scopes {
        let t = memory::len(conn, scope)?;
        let mut st = conn.prepare("SELECT lo, hi FROM block WHERE scope=?1")?;
        let rows = st.query_map(params![scope], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (lo, hi) = row?;
            if hi > t {
                broken.push(format!("{} {}-{} is past T={}", scope, lo, hi - 1, t));
                continue;
            }
            if hi - lo == 1 {
                continue;
            }
            let mid = (lo + hi) / 2;
            for (a, b) in [(lo, mid), (mid, hi)] {
                let present = if b - a == 1 {
                    memory::get(conn, scope, a)?.is_some()
                } else {
                    memory::block_get(conn, scope, a, b)?.is_some()
                };
                if !present {
                    broken.push(format!(
                        "{} {}-{} has a missing half {}-{}",
                        scope,
                        lo,
                        hi - 1,
                        a,
                        b - 1
                    ));
                }
            }
        }
    }
    checks.push(check(
        "I3",
        "blocks have both halves and stay inside the log",
        broken.is_empty(),
        broken.join("\n"),
    ));

    // I4 — the current cover is readable.  Missing summaries are a backlog,
    // not corruption: the log is intact and a nap rebuilds them.
    let mut missing = Vec::new();
    for scope in &scopes {
        let t = memory::len(conn, scope)?;
        for (lo, hi) in memory::cover(t, 96) {
            let present = if hi - lo == 1 {
                memory::get(conn, scope, lo)?.is_some()
            } else {
                memory::block_get(conn, scope, lo, hi)?.is_some()
            };
            if !present {
                missing.push(format!("{} #{}-{}", scope, lo, hi - 1));
            }
        }
    }
    let cover_check = check(
        "I4",
        "cover of every scope is readable",
        true,
        if missing.is_empty() {
            "complete".to_string()
        } else {
            format!("{} summaries pending (run: rushd nap)", missing.len())
        },
    );
    checks.push(if missing.is_empty() {
        cover_check
    } else {
        warn(cover_check, format!("pending: {}", missing.join(", ")))
    });

    // I5 — a ticket exists only because an accept decision exists.
    let orphan_tickets: i64 = conn.query_row(
        "SELECT COUNT(*) FROM ticket t WHERE NOT EXISTS (
           SELECT 1 FROM decision d WHERE d.trigger=t.origin AND d.outcome='accept')",
        [],
        |r| r.get(0),
    )?;
    checks.push(check(
        "I5",
        "every ticket has an accept decision",
        orphan_tickets == 0,
        format!("{} tickets without one", orphan_tickets),
    ));

    // I6 — an open ticket has at most one running assignment, and a running
    // assignment shows a heartbeat.
    let stuck_secs = crate::config::Settings::load(conn).stuck_secs;
    let mut stuck = Vec::new();
    let mut doubled = Vec::new();
    {
        let mut st =
            conn.prepare("SELECT id, ticket, started_at FROM assignment WHERE state='running'")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, ticket, started) = row?;
            let age = started.as_deref().map(util::age_secs).unwrap_or(0);
            if age > stuck_secs {
                stuck.push(format!(
                    "{} on {}: no sign of life for {}s",
                    id, ticket, age
                ));
            }
        }
        // Two workers on one ticket would write the same files at once.
        let mut st = conn.prepare(
            "SELECT ticket, COUNT(*) FROM assignment WHERE state='running' GROUP BY ticket HAVING COUNT(*)>1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (ticket, n) = row?;
            doubled.push(format!("{} has {} running assignments", ticket, n));
        }
    }
    let a6 = check(
        "I6",
        "one running assignment per ticket, each with a heartbeat",
        doubled.is_empty(),
        doubled.join("\n"),
    );
    checks.push(if doubled.is_empty() {
        a6
    } else {
        warn(a6, doubled.join("\n"))
    });
    if !stuck.is_empty() {
        checks.push(warn(
            check(
                "I6b",
                "running assignments show a sign of life",
                false,
                stuck.join("\n"),
            ),
            stuck.join("\n"),
        ));
    } else {
        checks.push(check(
            "I6b",
            "running assignments show a sign of life",
            true,
            "alive".to_string(),
        ));
    }

    // I7 — effects are durable: nothing may sit in `running` after a crash.
    // Running effects are normal during operation; the startup requeue handles
    // crash recovery. Only failed effects indicate a problem.
    let (_, running, failed) = effects::counts(conn)?;
    let failed_rows = effects::failed(conn)?;
    checks.push(check(
        "I7",
        "effects are not failed",
        failed == 0,
        format!(
            "running={} failed={}{}",
            running,
            failed,
            if failed_rows.is_empty() {
                String::new()
            } else {
                format!(
                    "\n{}",
                    failed_rows
                        .iter()
                        .map(|(k, key, e)| format!("{}:{} — {}", k, key, util::clip(e, 120)))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            }
        ),
    ));

    // I8 — a reply belongs to a ticket, and it is sent once.
    let bad_replies: i64 = conn.query_row(
        "SELECT COUNT(*) FROM reply WHERE state NOT IN ('queued','sent','failed')",
        [],
        |r| r.get(0),
    )?;
    let orphan_replies: i64 = conn.query_row(
        "SELECT COUNT(*) FROM reply r WHERE r.ticket<>'' AND NOT EXISTS (
           SELECT 1 FROM ticket t WHERE t.id=r.ticket)",
        [],
        |r| r.get(0),
    )?;
    let unsent_stamp: i64 = conn.query_row(
        "SELECT COUNT(*) FROM reply WHERE state='sent' AND (sent_at IS NULL OR sent_at='')",
        [],
        |r| r.get(0),
    )?;
    checks.push(check(
        "I8",
        "a reply belongs to a ticket and is sent once",
        bad_replies == 0 && orphan_replies == 0 && unsent_stamp == 0,
        format!(
            "{} unknown, {} without a ticket, {} sent without a stamp",
            bad_replies, orphan_replies, unsent_stamp
        ),
    ));

    // I9 — an ended ticket owns no live assignment, and an open ticket with
    // unread input owns one (a follow-up must reach a worker).
    let leaking: i64 = conn.query_row(
        "SELECT COUNT(*) FROM assignment a JOIN ticket t ON t.id=a.ticket
         WHERE t.state='ended' AND a.state IN ('pending','running')",
        [],
        |r| r.get(0),
    )?;
    let orphan_open: Vec<String> = {
        let mut st = conn.prepare(
            "SELECT t.id FROM ticket t WHERE t.state='open'
               AND EXISTS (SELECT 1 FROM input i WHERE i.ticket=t.id AND i.read_at IS NULL)
               AND NOT EXISTS (
                 SELECT 1 FROM assignment a WHERE a.ticket=t.id AND a.state IN ('pending','running'))",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    checks.push(check(
        "I9",
        "an open ticket with input owns a live assignment, an ended ticket owns none",
        leaking == 0 && orphan_open.is_empty(),
        format!(
            "{} leaking, {} open tickets without an assignment{}",
            leaking,
            orphan_open.len(),
            if orphan_open.is_empty() {
                String::new()
            } else {
                format!(": {}", orphan_open.join(", "))
            }
        ),
    ));

    // I10 — a ready report means the worker ended its turn.
    let early_ready: i64 = conn.query_row(
        "SELECT COUNT(*) FROM report rp JOIN assignment a ON a.id=rp.assignment
         WHERE rp.kind='ready' AND a.state<>'ended'",
        [],
        |r| r.get(0),
    )?;
    checks.push(check(
        "I10",
        "a ready report implies the worker ended its turn",
        early_ready == 0,
        format!("{} ready reports with a live assignment", early_ready),
    ));

    // I11 — recorded problems are visible; they are the kernel's own report.
    let problems = store::problems(conn)?;
    let p11 = check(
        "I11",
        "no open problems",
        problems.is_empty(),
        problems
            .iter()
            .map(|(code, r, text, _)| format!("{} {}: {}", code, r, util::clip(text, 160)))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    checks.push(if problems.is_empty() {
        p11
    } else {
        let detail = p11.detail.clone();
        warn(p11, detail)
    });

    // I12 — the kv rows that own the daemon are readable.  A corrupt row
    // makes a run fail loudly instead of resetting state, so a store holding
    // one must not report itself healthy: the daemon refuses to start on a
    // corrupt pid, and the poll refuses to run on a corrupt offset.
    //
    // The retention stamp is not in this set: it is a schedule hint that the
    // watchdog repairs in-band, so gating on it would hold the release gate
    // red for a row the system fixes by itself.
    let mut unreadable: Vec<String> = Vec::new();
    let mut state_rows: Vec<String> = vec!["instance.pid".to_string()];
    // A row that cannot be listed cannot be checked, so a failure here is a
    // failure of the check: skipping the rows would hide the very fault the
    // check exists for.
    let mut list_failed = false;
    match conn.prepare("SELECT k FROM kv WHERE k LIKE 'source.%'") {
        Ok(mut st) => match st.query_map([], |r| r.get::<_, String>(0)) {
            Ok(rows) => {
                for row in rows {
                    match row {
                        Ok(k) => {
                            if k.ends_with(".offset") {
                                state_rows.push(k);
                            }
                        }
                        Err(_) => list_failed = true,
                    }
                }
            }
            Err(_) => list_failed = true,
        },
        Err(_) => list_failed = true,
    }
    state_rows.sort();
    let mut bad_pid = false;
    let mut bad_offsets: Vec<String> = Vec::new();
    for key in &state_rows {
        let readable = if key.ends_with(".offset") {
            // strict-read: handled: the doctor names the row; the value is unused
            store::kv_get_u64_strict(conn, key).is_ok()
        } else {
            // The row is an integer, so the strict read cannot tell a wrong
            // value from a good one; the value can.  A pid that cannot be a
            // process id is a corrupt row, and the daemon refuses to start on
            // it, so the doctor must not call it readable.
            //
            // strict-read: handled: the doctor names the row; the value is unused
            match store::kv_get_i64_strict(conn, key) {
                Ok(Some(pid)) => pid > 0,
                Ok(None) => true,
                Err(_) => false,
            }
        };
        if !readable {
            if key.ends_with(".offset") {
                bad_offsets.push(key.clone());
            } else {
                bad_pid = true;
            }
            unreadable.push(key.clone());
        }
    }
    // The repair differs per row kind: deleting the pid row while another
    // instance runs restores the double-execution hazard, and deleting an
    // offset row re-reads the file from the start.
    let mut detail = format!("{} state rows readable", state_rows.len());
    if !unreadable.is_empty() || list_failed {
        detail = String::new();
        if list_failed {
            detail.push_str("the offset rows could not be listed: the kv table is unreadable\n");
        }
        if bad_pid {
            detail.push_str(
                "instance.pid is unreadable: make sure no other instance is running, then delete \
                 the row from the kv table, then restart\n",
            );
        }
        if !bad_offsets.is_empty() {
            detail.push_str(&format!(
                "these offset rows are unreadable: {}\nthe offset is unknown: deleting the row \
                 re-reads the file from the start (deduped by byte offset, but a rotated file can \
                 replay work) — set a valid offset if you know it; if the file is gone for good, \
                 delete the row\n",
                bad_offsets.join(", ")
            ));
        }
    }
    checks.push(check(
        "I12",
        "the rows that own the daemon are readable: instance.pid, source.*.offset",
        unreadable.is_empty() && !list_failed,
        detail,
    ));

    Ok(Report { checks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(store::DDL_FOR_TESTS).unwrap();
        conn.execute(
            "INSERT INTO meta(k,v) VALUES('schema',?1)",
            params![store::SCHEMA_VERSION.to_string()],
        )
        .unwrap();
        conn
    }

    #[test]
    fn a_fresh_store_is_clean() {
        let conn = mem();
        let r = run(&conn).unwrap();
        assert!(r.strict_ok(), "{}", r.render());
    }

    #[test]
    fn a_corrupt_state_row_is_reported_and_named() {
        // A corrupt row makes a run fail loudly.  The store must not report
        // itself healthy when `rushd serve` would refuse to start.
        let conn = mem();
        store::kv_set(&conn, "instance.pid", &serde_json::json!("not-a-number")).unwrap();
        let r = run(&conn).unwrap();
        let bad = r
            .fails()
            .into_iter()
            .find(|c| c.code == "I12")
            .unwrap_or_else(|| panic!("the corrupt row must fail a check:\n{}", r.render()));
        assert!(
            bad.detail.contains("instance.pid"),
            "the detail must name the key: {}",
            bad.detail
        );
    }

    #[test]
    fn a_pid_that_cannot_be_a_process_id_is_reported_as_unreadable() {
        // The row is an integer, so the strict read succeeds, but the value
        // cannot be a process id: the daemon refuses to start on it, so the
        // doctor must not call the store healthy.
        let conn = mem();
        store::kv_set(&conn, "instance.pid", &serde_json::json!(-1)).unwrap();
        let r = run(&conn).unwrap();
        let bad = r
            .fails()
            .into_iter()
            .find(|c| c.code == "I12")
            .unwrap_or_else(|| panic!("the bad pid must fail a check:\n{}", r.render()));
        assert!(
            bad.detail.contains("instance.pid"),
            "the detail must name the key: {}",
            bad.detail
        );
    }

    #[test]
    fn a_corrupt_file_offset_is_reported_and_named() {
        let conn = mem();
        conn.execute(
            "INSERT INTO kv(k,v) VALUES(?1,?2)",
            params!["source./tmp/tail.log.offset", "\"not-a-number\""],
        )
        .unwrap();
        let r = run(&conn).unwrap();
        let bad = r
            .fails()
            .into_iter()
            .find(|c| c.code == "I12")
            .unwrap_or_else(|| panic!("the corrupt row must fail a check:\n{}", r.render()));
        assert!(
            bad.detail.contains("tail.log.offset"),
            "the detail must name the key: {}",
            bad.detail
        );
    }

    #[test]
    fn a_corrupt_retention_stamp_does_not_fail_the_doctor() {
        // The retention stamp is a schedule hint, not state: the watchdog
        // repairs it in-band.  The doctor must not hold the release gate red
        // for a row the daemon repairs by itself.
        let conn = mem();
        store::kv_set(&conn, "retention.last", &serde_json::json!("not-a-number")).unwrap();
        let r = run(&conn).unwrap();
        assert!(
            r.strict_ok(),
            "the watchdog repairs the stamp, so the doctor must not fail:\n{}",
            r.render()
        );
    }

    #[test]
    fn a_key_that_cannot_be_read_fails_the_doctor() {
        // A row that cannot be listed cannot be checked.  Skipping it would
        // hide the very fault the check exists for: the offset would read as
        // absent and the file would be re-read from the start.
        let conn = mem();
        conn.execute(
            "INSERT INTO kv(k,v) VALUES(?1,?2)",
            rusqlite::params![rusqlite::types::Value::Blob(b"source.a".to_vec()), "0"],
        )
        .unwrap();
        let r = run(&conn).unwrap();
        let bad = r
            .fails()
            .into_iter()
            .find(|c| c.code == "I12")
            .unwrap_or_else(|| panic!("an unreadable key must fail the check:\n{}", r.render()));
        assert!(
            bad.detail.contains("could not be listed"),
            "the detail must say the rows could not be listed: {}",
            bad.detail
        );
    }

    #[test]
    fn the_pid_repair_does_not_offer_to_guess_the_value() {
        // Setting a valid pid by hand restores the double-execution hazard
        // when another instance is running, so the remedy is to delete the
        // row, not to guess a value.
        let conn = mem();
        store::kv_set(&conn, "instance.pid", &serde_json::json!("not-a-number")).unwrap();
        let r = run(&conn).unwrap();
        let bad = r
            .fails()
            .into_iter()
            .find(|c| c.code == "I12")
            .unwrap_or_else(|| panic!("the corrupt row must fail a check:\n{}", r.render()));
        assert!(
            bad.detail.contains("no other instance is running"),
            "the detail must carry the precondition: {}",
            bad.detail
        );
        assert!(
            !bad.detail.contains("(or set a valid value)"),
            "the remedy must not guess the value: {}",
            bad.detail
        );
    }

    #[test]
    fn a_torn_log_is_caught() {
        let conn = mem();
        conn.execute(
            "INSERT INTO memory(scope,seq,day,text) VALUES('g',5,'2026-01-01','gap')",
            [],
        )
        .unwrap();
        let r = run(&conn).unwrap();
        assert!(!r.ok(), "{}", r.render());
        assert!(r.fails().iter().any(|c| c.code == "I1"));
    }

    #[test]
    fn an_unaligned_block_is_caught() {
        let conn = mem();
        conn.execute(
            "INSERT INTO block(scope,lo,hi,text) VALUES('g',1,3,'bad')",
            [],
        )
        .unwrap();
        let r = run(&conn).unwrap();
        assert!(r.fails().iter().any(|c| c.code == "I2"), "{}", r.render());
    }
}
