//! One SQLite store. WAL, explicit transactions, one writer per state.

use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

pub type R<T> = Result<T, crate::Error>;

pub const SCHEMA_VERSION: i64 = 1;

const PRAGMAS: &str = r#"
PRAGMA synchronous=FULL;
PRAGMA foreign_keys=ON;
-- A deleted row must not stay readable in the file's free pages: the store
-- holds prompts, tool output and blobs, and retention deletes them.
PRAGMA secure_delete=ON;
-- Sorts and big queries must not write the store's contents to /tmp.
PRAGMA temp_store=MEMORY;
"#;

const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS event(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at TEXT NOT NULL, kind TEXT NOT NULL, ref TEXT, data TEXT);
CREATE INDEX IF NOT EXISTS event_kind ON event(kind, id);

CREATE TABLE IF NOT EXISTS thread(
  key TEXT PRIMARY KEY, source TEXT NOT NULL, title TEXT, meta TEXT,
  created_at TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS trigger(
  id TEXT PRIMARY KEY, thread TEXT NOT NULL, source TEXT NOT NULL,
  actor TEXT NOT NULL, text TEXT NOT NULL, at TEXT NOT NULL, meta TEXT,
  disposition TEXT NOT NULL DEFAULT 'pending');
CREATE INDEX IF NOT EXISTS trigger_thread ON trigger(thread, at);
CREATE INDEX IF NOT EXISTS trigger_disp ON trigger(disposition, at);

CREATE TABLE IF NOT EXISTS eval(
  id TEXT PRIMARY KEY, thread TEXT NOT NULL, trigger_ids TEXT NOT NULL,
  state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, decided_at TEXT);
CREATE INDEX IF NOT EXISTS eval_state ON eval(state, created_at);

CREATE TABLE IF NOT EXISTS decision(
  id TEXT PRIMARY KEY, eval TEXT, trigger TEXT, outcome TEXT NOT NULL,
  strength TEXT, scope TEXT, reason TEXT, at TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS ticket(
  id TEXT PRIMARY KEY, title TEXT NOT NULL, state TEXT NOT NULL,
  stage TEXT NOT NULL, mandate TEXT NOT NULL, origin TEXT NOT NULL,
  thread TEXT NOT NULL, scope TEXT NOT NULL, dir TEXT,
  created_at TEXT NOT NULL, ended_at TEXT, outcome TEXT);
CREATE INDEX IF NOT EXISTS ticket_state ON ticket(state, created_at);

CREATE TABLE IF NOT EXISTS subscription(
  ticket TEXT NOT NULL, thread TEXT NOT NULL, own INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY(ticket, thread));

CREATE TABLE IF NOT EXISTS assignment(
  id TEXT PRIMARY KEY, ticket TEXT NOT NULL, state TEXT NOT NULL,
  pid INTEGER, started_at TEXT, ended_at TEXT, error TEXT);
CREATE INDEX IF NOT EXISTS assignment_state ON assignment(state);
CREATE INDEX IF NOT EXISTS assignment_ticket ON assignment(ticket);

CREATE TABLE IF NOT EXISTS input(
  id TEXT PRIMARY KEY, ticket TEXT NOT NULL, trigger TEXT, kind TEXT NOT NULL,
  text TEXT, at TEXT NOT NULL, read_at TEXT);
CREATE INDEX IF NOT EXISTS input_ticket ON input(ticket, at);

CREATE TABLE IF NOT EXISTS report(
  id INTEGER PRIMARY KEY AUTOINCREMENT, ticket TEXT NOT NULL,
  assignment TEXT, kind TEXT NOT NULL, text TEXT, question TEXT,
  at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS report_ticket ON report(ticket, id);

CREATE TABLE IF NOT EXISTS reply(
  id TEXT PRIMARY KEY, ticket TEXT, trigger TEXT, purpose TEXT NOT NULL,
  channel TEXT NOT NULL, text TEXT NOT NULL, state TEXT NOT NULL,
  at TEXT NOT NULL, sent_at TEXT);
CREATE INDEX IF NOT EXISTS reply_state ON reply(state, at);

CREATE TABLE IF NOT EXISTS effect(
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, key TEXT NOT NULL,
  payload TEXT NOT NULL, state TEXT NOT NULL, due_at TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT,
  created_at TEXT NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS effect_live ON effect(kind, key)
  WHERE state IN ('due','running');
CREATE INDEX IF NOT EXISTS effect_due ON effect(state, due_at);

CREATE TABLE IF NOT EXISTS session(
  id TEXT PRIMARY KEY, role TEXT NOT NULL, ticket TEXT, model TEXT,
  created_at TEXT NOT NULL, turns INTEGER NOT NULL DEFAULT 0);

CREATE TABLE IF NOT EXISTS message(
  id INTEGER PRIMARY KEY AUTOINCREMENT, session TEXT NOT NULL,
  role TEXT NOT NULL, content TEXT NOT NULL, at TEXT NOT NULL, meta TEXT);
CREATE INDEX IF NOT EXISTS message_session ON message(session, id);

CREATE TABLE IF NOT EXISTS memory(
  id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL,
  seq INTEGER NOT NULL, day TEXT NOT NULL, text TEXT NOT NULL,
  UNIQUE(scope, seq));

CREATE TABLE IF NOT EXISTS block(
  scope TEXT NOT NULL, lo INTEGER NOT NULL, hi INTEGER NOT NULL,
  text TEXT NOT NULL, PRIMARY KEY(scope, lo, hi));

CREATE TABLE IF NOT EXISTS blob(
  id INTEGER PRIMARY KEY AUTOINCREMENT, ref TEXT NOT NULL,
  text TEXT NOT NULL, at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS blob_ref ON blob(ref);

CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS problem(
  id INTEGER PRIMARY KEY AUTOINCREMENT, code TEXT NOT NULL, ref TEXT,
  text TEXT NOT NULL, at TEXT NOT NULL, cleared INTEGER NOT NULL DEFAULT 0);
"#;

/// Exposed so unit tests can build an in-memory store with the real schema.
pub const DDL_FOR_TESTS: &str = DDL;

pub fn open(path: &Path) -> R<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        restrict(dir)?;
    }
    let existed_nonempty = std::fs::metadata(path).is_ok_and(|m| m.len() > 0);
    let conn = Connection::open(path)?;
    // Always re-assert permissions: the store must be owner-only even if it
    // was previously opened with a permissive umask.
    restrict(path)?;
    restrict_sidecars(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    let has_meta: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='meta'",
        [],
        |r| r.get(0),
    )?;
    if has_meta == 0 {
        if existed_nonempty {
            return crate::die("store has no meta table; refusing to open");
        }
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch(PRAGMAS)?;
        conn.execute_batch(DDL)?;
        conn.execute(
            "INSERT INTO meta(k,v) VALUES('schema',?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
        restrict_sidecars(path)?;
    } else {
        use rusqlite::OptionalExtension;
        let schema: Option<String> = conn
            .query_row("SELECT v FROM meta WHERE k='schema'", [], |r| r.get(0))
            .optional()?;
        let Some(schema) = schema else {
            return crate::die("store has no schema version; refusing to open");
        };
        let version: i64 = schema.parse().map_err(|_| {
            crate::Error::Msg(format!(
                "store schema version '{}' is not a number; refusing to open",
                schema
            ))
        })?;
        if version != SCHEMA_VERSION {
            return crate::die(format!(
                "store schema {} does not match this binary's schema {}; refusing to open",
                version, SCHEMA_VERSION
            ));
        }
        // Connection-local settings still apply on the fast path: an existing
        // store must not repeat the schema DDL or the meta write on every open.
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch(PRAGMAS)?;
    }
    Ok(conn)
}

fn restrict_sidecars(path: &Path) -> R<()> {
    if let Some(dir) = path.parent() {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        for suffix in ["-wal", "-shm"] {
            let sidecar = dir.join(format!("{}{}", stem, suffix));
            if sidecar.exists() {
                restrict(&sidecar)?;
            }
        }
    }
    Ok(())
}

/// Owner-only permissions.  The store holds prompts, tool output and replies;
/// other local users have no business reading them.
#[cfg(unix)]
pub fn restrict(path: &Path) -> R<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path)?;
    let mut perms = meta.permissions();
    let want = if meta.is_dir() { 0o700 } else { 0o600 };
    if perms.mode() & 0o777 != want {
        perms.set_mode(want);
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

/// Write a file owner-only from the first byte: no window where another
/// local user can read it.
pub fn write_private(path: &Path, bytes: &[u8]) -> R<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.flush()?;
    restrict(path)?;
    Ok(())
}

pub fn open_default() -> R<Connection> {
    open(&crate::config::db_path())
}

/// One write transaction. rusqlite's `Connection` is `!Sync`, so every writer
/// owns its connection; SQLite serialises across processes with WAL.
pub fn with_tx<T, F>(conn: &mut Connection, f: F) -> R<T>
where
    F: FnOnce(&rusqlite::Transaction) -> R<T>,
{
    let tx = conn.transaction()?;
    let out = f(&tx)?;
    tx.commit()?;
    Ok(out)
}

pub fn emit(
    conn: &Connection,
    kind: &str,
    reference: Option<&str>,
    data: serde_json::Value,
) -> R<()> {
    conn.execute(
        "INSERT INTO event(at,kind,ref,data) VALUES(?1,?2,?3,?4)",
        params![
            crate::util::now(),
            kind,
            reference,
            if data.is_null() {
                None
            } else {
                Some(data.to_string())
            }
        ],
    )?;
    Ok(())
}

/// Count the rows a query counts.
///
/// One place reads a count, so a count that cannot be read is an error and
/// not a silent zero.
///
/// The sql is a literal, never built from input: the helper takes no
/// parameters, so a count cannot become an injection.
pub fn count(conn: &Connection, sql: &str) -> R<i64> {
    Ok(conn.query_row(sql, [], |r| r.get(0))?)
}

pub fn kv_get(conn: &Connection, k: &str) -> Option<serde_json::Value> {
    conn.query_row("SELECT v FROM kv WHERE k=?1", params![k], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|v| serde_json::from_str(&v).ok())
}

/// A kv read that tells "absent" apart from "malformed". `kv_get` folds both
/// into `None`, which silently resets any counter that a corrupt row owns.
pub fn kv_get_strict(conn: &Connection, k: &str) -> R<Option<serde_json::Value>> {
    let raw = conn.query_row("SELECT v FROM kv WHERE k=?1", params![k], |r| {
        r.get::<_, String>(0)
    });
    let raw = match raw {
        Ok(v) => v,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        // The key must be in the error: the column name is not enough when
        // several state rows are in the same table.
        Err(e) => return Err(crate::Error::Msg(format!("kv {}: {}", k, e))),
    };
    let value =
        serde_json::from_str(&raw).map_err(|e| crate::Error::Msg(format!("kv {}: {}", k, e)))?;
    Ok(Some(value))
}

/// A kv read for a counter that must be an integer.  "Absent" is a normal
/// answer; a malformed or wrong-typed row is an error.  Reading it as
/// "absent" would silently reset the counter.
pub fn kv_get_i64_strict(conn: &Connection, k: &str) -> R<Option<i64>> {
    match kv_get_strict(conn, k)? {
        None => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| crate::Error::Msg(format!("kv {}: expected an integer", k))),
    }
}

/// A kv read for a counter that must be a non-negative integer.
pub fn kv_get_u64_strict(conn: &Connection, k: &str) -> R<Option<u64>> {
    match kv_get_strict(conn, k)? {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| crate::Error::Msg(format!("kv {}: expected an unsigned integer", k))),
    }
}

pub fn kv_set(conn: &Connection, k: &str, v: &serde_json::Value) -> R<()> {
    conn.execute(
        "INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        params![k, v.to_string()],
    )?;
    Ok(())
}

pub fn kv_del(conn: &Connection, k: &str) -> R<()> {
    conn.execute("DELETE FROM kv WHERE k=?1", params![k])?;
    Ok(())
}

/// A problem row that is written once per distinct fault.
///
/// The fault is the code and the reference: the thing that failed.  The
/// text is its latest wording, so a fault whose message changes (a provider
/// answer, a path) refreshes one row instead of writing a new one every
/// attempt — otherwise the table grows at the failure rate and the
/// open-problem count measures the clock, not the fault.
///
/// The check and the write are one transaction, so two writers cannot both
/// see an empty table and both write the row.
pub fn problem_once(conn: &mut Connection, code: &str, reference: &str, text: &str) -> R<()> {
    let now = crate::util::now();
    with_tx(conn, |tx| {
        let existing: Option<i64> = match tx.query_row(
            "SELECT id FROM problem WHERE cleared=0 AND code=?1 AND ref=?2 LIMIT 1",
            params![code, reference],
            |r| r.get(0),
        ) {
            Ok(id) => Some(id),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.into()),
        };
        match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE problem SET text=?1, at=?2 WHERE id=?3",
                    params![text, now, id],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO problem(code,ref,text,at) VALUES(?1,?2,?3,?4)",
                    params![code, reference, text, now],
                )?;
            }
        }
        Ok(())
    })
}

/// Clear the open problem rows with this code.
///
/// The write only happens when there is a row to clear: an idle daemon must
/// not pay for a durable write on every pass.  The rows are read and cleared
/// in one transaction, so a fault written after the read is not cleared by
/// mistake.
pub fn clear_problems(conn: &mut Connection, code: &str) -> R<()> {
    clear_problem_rows(conn, code, None)
}

/// Clear the open problem rows with this code and reference.
///
/// A fault that names one thing is cleared by naming it: a ticket that is no
/// longer stuck must not clear another ticket's fault.
pub fn clear_problem(conn: &mut Connection, code: &str, reference: &str) -> R<()> {
    clear_problem_rows(conn, code, Some(reference))
}

/// Clear the open rows of one code, optionally narrowed to one reference.
fn clear_problem_rows(conn: &mut Connection, code: &str, reference: Option<&str>) -> R<()> {
    with_tx(conn, |tx| {
        let ids: Vec<i64> = match reference {
            Some(reference) => {
                let mut st =
                    tx.prepare("SELECT id FROM problem WHERE code=?1 AND ref=?2 AND cleared=0")?;
                let rows = st.query_map(params![code, reference], |r| r.get::<_, i64>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            None => {
                let mut st = tx.prepare("SELECT id FROM problem WHERE code=?1 AND cleared=0")?;
                let rows = st.query_map(params![code], |r| r.get::<_, i64>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
        };
        if ids.is_empty() {
            // Nothing to clear: an idle daemon pays no durable write.
            return Ok(());
        }
        for id in ids {
            tx.execute("UPDATE problem SET cleared=1 WHERE id=?1", params![id])?;
        }
        Ok(())
    })
}

pub fn problems(conn: &Connection) -> R<Vec<(String, String, String, String)>> {
    let mut st = conn.prepare(
        "SELECT code, COALESCE(ref,''), text, at FROM problem WHERE cleared=0 ORDER BY id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn db_path() -> PathBuf {
    crate::config::db_path()
}

/// Keep the store bounded.  Tool output and transcripts are working memory,
/// not the permanent log: past the window they are noise.  The memory log is
/// append-only and is never touched (I1).
///
/// Returns `(blobs dropped, messages dropped)`.
pub fn retention(conn: &Connection, keep_days: i64) -> R<(usize, usize)> {
    let cutoff = crate::util::iso(crate::util::unix_now() - keep_days * 86_400);
    let blobs = conn.execute("DELETE FROM blob WHERE at < ?1", params![cutoff])?;
    let messages = conn.execute("DELETE FROM message WHERE at < ?1", params![cutoff])?;
    Ok((blobs, messages))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(DDL_FOR_TESTS).unwrap();
        conn
    }

    /// The rows a query counts, in one line: an assertion reads as one line.
    fn rows(conn: &Connection, sql: &str) -> i64 {
        count(conn, sql).unwrap()
    }

    #[test]
    fn a_fault_is_cleared_by_its_own_reference_only() {
        // A fault that names one thing is cleared by naming it: a ticket that
        // is over must not clear another ticket's fault.
        let mut conn = mem();
        problem_once(&mut conn, "stuck", "ticket-a", "no sign of life").unwrap();
        problem_once(&mut conn, "stuck", "ticket-b", "no sign of life").unwrap();
        clear_problem(&mut conn, "stuck", "ticket-a").unwrap();
        let open: Vec<String> = {
            let mut st = conn
                .prepare("SELECT ref FROM problem WHERE code='stuck' AND cleared=0")
                .unwrap();
            let rows = st
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows
        };
        assert_eq!(open, vec!["ticket-b".to_string()], "one fault is over");
    }

    #[test]
    fn clearing_a_fault_that_is_not_there_writes_nothing() {
        // An idle daemon must not pay for a durable write on every pass.
        let mut conn = mem();
        clear_problem(&mut conn, "stuck", "ticket-a").unwrap();
        let n = rows(&conn, "SELECT COUNT(*) FROM problem");
        assert_eq!(n, 0, "nothing to clear, nothing written");
    }

    #[test]
    fn a_repeated_fault_is_written_once() {
        // A pass that keeps failing must not fill the table with the same
        // fault once per pass.
        let mut conn = mem();
        problem_once(&mut conn, "pass", "runtime", "the disk is full").unwrap();
        problem_once(&mut conn, "pass", "runtime", "the disk is full").unwrap();
        let n = rows(&conn, "SELECT COUNT(*) FROM problem");
        assert_eq!(n, 1, "one row per fault");
    }

    #[test]
    fn a_fault_whose_message_changes_refreshes_one_row() {
        // The text is the latest wording, not the identity: a provider answer
        // that differs every attempt must not write a new row every attempt.
        let mut conn = mem();
        problem_once(&mut conn, "effect", "a:1", "the provider answered 500").unwrap();
        problem_once(
            &mut conn,
            "effect",
            "a:1",
            "the provider answered 500 again",
        )
        .unwrap();
        let n = rows(&conn, "SELECT COUNT(*) FROM problem");
        let text: String = conn
            .query_row("SELECT text FROM problem WHERE cleared=0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "one row per fault");
        assert_eq!(
            text, "the provider answered 500 again",
            "the row carries the latest wording"
        );
    }

    #[test]
    fn two_faults_with_the_same_text_are_two_faults() {
        // The reference is part of the fault: two effects that fail the same
        // way are two faults, not one.
        let mut conn = mem();
        problem_once(&mut conn, "effect", "a:1", "the disk is full").unwrap();
        problem_once(&mut conn, "effect", "b:2", "the disk is full").unwrap();
        let n = rows(&conn, "SELECT COUNT(*) FROM problem");
        assert_eq!(n, 2, "the reference is part of the fault");
    }

    #[test]
    fn a_cleared_fault_that_comes_back_writes_a_fresh_row() {
        // A fault that is over must not hold the release gate red, and a
        // fault that returns must be visible again.
        let mut conn = mem();
        problem_once(&mut conn, "pass", "runtime", "the disk is full").unwrap();
        clear_problems(&mut conn, "pass").unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 0, "a cleared fault is not open");
        problem_once(&mut conn, "pass", "runtime", "the disk is full").unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        let total = rows(&conn, "SELECT COUNT(*) FROM problem");
        assert_eq!(open, 1, "the recurring fault is open again");
        assert_eq!(total, 2, "the recurrence is a fresh row");
    }

    #[test]
    fn clearing_one_code_leaves_the_others_alone() {
        let mut conn = mem();
        problem_once(&mut conn, "pass", "runtime", "the disk is full").unwrap();
        problem_once(&mut conn, "effect", "a:1", "the disk is full").unwrap();
        clear_problems(&mut conn, "pass").unwrap();
        let open = rows(&conn, "SELECT COUNT(*) FROM problem WHERE cleared=0");
        assert_eq!(open, 1, "only the named code is cleared");
    }

    #[test]
    fn a_strict_read_names_the_key_when_the_row_is_not_text() {
        // A BLOB in a TEXT column: the query fails, and the error must say
        // which key is broken, not just which column.
        let conn = mem();
        conn.execute(
            "INSERT INTO kv(k,v) VALUES(?1,?2)",
            params!["blob.key", rusqlite::types::Value::Blob(vec![0, 1, 2])],
        )
        .unwrap();
        let err = kv_get_strict(&conn, "blob.key").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("blob.key"),
            "the error must name the key: {msg}"
        );
    }

    #[test]
    fn retention_drops_old_output_and_transcripts() {
        let conn = mem();
        let old = crate::util::iso(crate::util::unix_now() - 40 * 86_400);
        let fresh = crate::util::now();
        conn.execute(
            "INSERT INTO blob(ref,text,at) VALUES('old','x',?1)",
            params![old],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO blob(ref,text,at) VALUES('new','x',?1)",
            params![fresh],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message(session,role,content,at) VALUES('s','tool','x',?1)",
            params![old],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message(session,role,content,at) VALUES('s','tool','x',?1)",
            params![fresh],
        )
        .unwrap();
        assert_eq!(retention(&conn, 30).unwrap(), (1, 1));
        // The memory log is permanent: retention never touches it.
        conn.execute(
            "INSERT INTO memory(scope,seq,day,text) VALUES('global',0,'2026-01-01','a fact')",
            [],
        )
        .unwrap();
        retention(&conn, 30).unwrap();
        assert_eq!(rows(&conn, "SELECT COUNT(*) FROM memory"), 1);
    }

    #[test]
    fn retention_keeps_everything_inside_the_window() {
        let conn = mem();
        conn.execute(
            "INSERT INTO blob(ref,text,at) VALUES('b','x',?1)",
            params![crate::util::now()],
        )
        .unwrap();
        assert_eq!(retention(&conn, 30).unwrap(), (0, 0));
        assert_eq!(rows(&conn, "SELECT COUNT(*) FROM blob"), 1);
    }

    #[test]
    fn opening_an_existing_store_restricts_it_again() {
        let dir = std::env::temp_dir().join(format!("rushd-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rushd.db");
        {
            let _conn = open(&path).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            {
                let _conn = open(&path).unwrap();
                for name in ["rushd.db", "rushd.db-wal", "rushd.db-shm"] {
                    let p = dir.join(name);
                    if !p.exists() {
                        continue;
                    }
                    let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                    assert_eq!(
                        mode & 0o077,
                        0,
                        "{} is readable by other users: {:o}",
                        name,
                        mode
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_with_the_wrong_schema_is_refused() {
        let dir = std::env::temp_dir().join(format!("rushd-schema-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rushd.db");
        {
            let conn = open(&path).unwrap();
            conn.execute("UPDATE meta SET v='999' WHERE k='schema'", [])
                .unwrap();
        }
        let err = open(&path).unwrap_err().to_string();
        assert!(err.contains("schema"), "{}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_without_a_schema_row_is_refused() {
        let dir = std::env::temp_dir().join(format!("rushd-noschema-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rushd.db");
        {
            let conn = open(&path).unwrap();
            conn.execute("DELETE FROM meta WHERE k='schema'", [])
                .unwrap();
        }
        let err = open(&path).unwrap_err().to_string();
        assert!(err.contains("schema"), "{}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_nonempty_store_without_meta_is_refused() {
        let dir = std::env::temp_dir().join(format!("rushd-nometa-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rushd.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE other(x); INSERT INTO other VALUES(1);")
                .unwrap();
        }
        let err = open(&path).unwrap_err().to_string();
        assert!(err.contains("refusing to open"), "{}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
