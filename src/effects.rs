//! Durable side effects. A command enqueues inside its transaction; the work
//! happens after commit and is retried with backoff. Nothing important lives
//! only in memory.

use crate::store::R;
use crate::util;
use rusqlite::{params, Connection};
use serde_json::Value;

pub const MAX_ATTEMPTS: i64 = 8;

#[derive(Clone, Debug)]
pub struct Effect {
    pub id: i64,
    pub kind: String,
    pub key: String,
    pub payload: Value,
    pub attempts: i64,
}

/// Enqueue work. One live row per (kind, key): re-enqueuing replaces the
/// payload and makes it due now, without duplicating the work.
///
/// A row that is already `running` is left alone: its owner has already read
/// the payload, so overwriting it would either lose the new work (the owner
/// completes the old payload) or run it twice.
pub fn enqueue(
    conn: &Connection,
    kind: &str,
    key: &str,
    payload: Value,
    delay_secs: i64,
) -> R<i64> {
    let due = util::iso(util::unix_now() + delay_secs);
    let now = util::now();
    conn.execute(
        "INSERT INTO effect(kind,key,payload,state,due_at,attempts,created_at)
         VALUES(?1,?2,?3,'due',?4,0,?5)
         ON CONFLICT(kind,key) WHERE state IN ('due','running')
         DO UPDATE SET payload=excluded.payload, due_at=excluded.due_at, state='due', attempts=0
         WHERE effect.state='due'",
        params![kind, key, payload.to_string(), due, now],
    )?;
    let id: i64 = conn.query_row(
        "SELECT id FROM effect WHERE kind=?1 AND key=?2 AND state IN ('due','running')",
        params![kind, key],
        |r| r.get(0),
    )?;
    Ok(id)
}

pub fn due(conn: &Connection, limit: usize) -> R<Vec<Effect>> {
    let mut st = conn.prepare(
        "SELECT id, kind, key, payload, attempts FROM effect
         WHERE state='due' AND due_at<=?1 ORDER BY id LIMIT ?2",
    )?;
    let now = util::now();
    let rows = st.query_map(params![now, limit as i64], |r| {
        Ok(Effect {
            id: r.get(0)?,
            kind: r.get(1)?,
            key: r.get(2)?,
            payload: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null),
            attempts: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Claim an effect for execution.  Returns false when another drainer got it
/// first: the `due` read and this claim are not one transaction, so two
/// processes can see the same row.
pub fn claim(conn: &Connection, id: i64) -> R<bool> {
    let n = conn.execute(
        "UPDATE effect SET state='running', attempts=attempts+1 WHERE id=?1 AND state='due'",
        params![id],
    )?;
    Ok(n == 1)
}

pub fn complete(conn: &Connection, id: i64) -> R<bool> {
    // A handler may re-queue its row (defer) while still returning Ok: only a
    // row this drainer still owns is complete.
    let n = conn.execute(
        "UPDATE effect SET state='done' WHERE id=?1 AND state='running'",
        params![id],
    )?;
    Ok(n == 1)
}

/// Retry with exponential backoff. `transient=false` gives up at once.
pub fn fail(conn: &Connection, id: i64, error: &str, transient: bool) -> R<()> {
    let attempts: i64 = conn.query_row(
        "SELECT attempts FROM effect WHERE id=?1",
        params![id],
        |r| r.get(0),
    )?;
    let give_up = !transient || attempts >= MAX_ATTEMPTS;
    if give_up {
        conn.execute(
            "UPDATE effect SET state='failed', last_error=?2 WHERE id=?1",
            params![id, error],
        )?;
        return Ok(());
    }
    let delay = std::cmp::min(2i64.pow(attempts.min(8) as u32), 300);
    let due = util::iso(util::unix_now() + delay);
    conn.execute(
        "UPDATE effect SET state='due', due_at=?2, last_error=?3 WHERE id=?1",
        params![id, due, error],
    )?;
    Ok(())
}

/// Defer without counting a failure (for example: no worker slot free).
pub fn defer(conn: &Connection, id: i64, secs: i64) -> R<()> {
    let due = util::iso(util::unix_now() + secs);
    conn.execute(
        "UPDATE effect SET state='due', due_at=?2, attempts=MAX(attempts-1,0) WHERE id=?1",
        params![id, due],
    )?;
    Ok(())
}

pub fn counts(conn: &Connection) -> R<(i64, i64, i64)> {
    let q = |state: &str| -> R<i64> {
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM effect WHERE state=?1",
            params![state],
            |r| r.get(0),
        )?)
    };
    Ok((q("due")?, q("running")?, q("failed")?))
}

pub fn failed(conn: &Connection) -> R<Vec<(String, String, String)>> {
    let mut st = conn.prepare(
        "SELECT kind, key, COALESCE(last_error,'') FROM effect WHERE state='failed' ORDER BY id DESC LIMIT 20",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// A crashed process leaves rows in `running`. Put them back.
pub fn requeue_running(conn: &Connection) -> R<usize> {
    let n = conn.execute(
        "UPDATE effect SET state='due', due_at=?1 WHERE state='running'",
        params![util::now()],
    )?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn
    }

    #[test]
    fn coalesces_live_work() {
        let conn = mem();
        let a = enqueue(&conn, "reply", "k", json!({"n":1}), 0).unwrap();
        let b = enqueue(&conn, "reply", "k", json!({"n":2}), 0).unwrap();
        assert_eq!(a, b);
        let due = due(&conn, 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].payload["n"], 2);
    }

    #[test]
    fn deferred_work_is_not_completed_by_its_old_owner() {
        let conn = mem();
        let id = enqueue(&conn, "launch", "k", json!({}), 0).unwrap();
        assert!(claim(&conn, id).unwrap());
        defer(&conn, id, 2).unwrap();
        assert!(!complete(&conn, id).unwrap(), "a deferred row is not done");
        let state: String = conn
            .query_row("SELECT state FROM effect WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "due");
    }

    #[test]
    fn new_work_resets_the_retry_budget() {
        let conn = mem();
        let id = enqueue(&conn, "reply", "k", json!({"n":1}), 0).unwrap();
        assert!(claim(&conn, id).unwrap());
        fail(&conn, id, "transient", true).unwrap();
        let attempts: i64 = conn
            .query_row("SELECT attempts FROM effect WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(attempts, 1);
        enqueue(&conn, "reply", "k", json!({"n":2}), 0).unwrap();
        let attempts: i64 = conn
            .query_row("SELECT attempts FROM effect WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(attempts, 0, "new payload starts a fresh retry budget");
    }

    #[test]
    fn backoff_grows_then_gives_up() {
        let conn = mem();
        let id = enqueue(&conn, "x", "k", json!({}), 0).unwrap();
        claim(&conn, id).unwrap();
        fail(&conn, id, "boom", true).unwrap();
        let st: String = conn
            .query_row("SELECT state FROM effect WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(st, "due");
        for _ in 0..MAX_ATTEMPTS {
            claim(&conn, id).unwrap();
            fail(&conn, id, "boom", true).unwrap();
        }
        let st: String = conn
            .query_row("SELECT state FROM effect WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(st, "failed");
    }

    #[test]
    fn crash_requeues_running() {
        let conn = mem();
        let id = enqueue(&conn, "x", "k", json!({}), 0).unwrap();
        claim(&conn, id).unwrap();
        assert_eq!(requeue_running(&conn).unwrap(), 1);
        assert_eq!(due(&conn, 10).unwrap().len(), 1);
    }

    #[test]
    fn enqueue_does_not_overwrite_a_running_effect() {
        let conn = mem();
        let id = enqueue(&conn, "launch", "tkt_1", json!({"n": 1}), 0).unwrap();
        assert!(claim(&conn, id).unwrap());
        // A second enqueue of the same key must not steal the running work.
        enqueue(&conn, "launch", "tkt_1", json!({"n": 2}), 0).unwrap();
        let (state, payload): (String, String) = conn
            .query_row("SELECT state, payload FROM effect WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(state, "running");
        assert!(payload.contains("\"n\":1"), "payload: {}", payload);
    }

    #[test]
    fn a_claimed_effect_is_only_claimed_once() {
        let conn = mem();
        let id = enqueue(&conn, "launch", "tkt_1", json!({}), 0).unwrap();
        assert!(claim(&conn, id).unwrap());
        assert!(
            !claim(&conn, id).unwrap(),
            "the second drainer must not win"
        );
    }
}
