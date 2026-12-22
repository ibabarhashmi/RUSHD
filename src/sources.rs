//! Sources feed triggers into the kernel.  A source is a shape of input, not a
//! special case in the domain: a file tail, an HTTP poll, a cron tick and the
//! CLI all become `trigger` rows with a thread and an actor.

use crate::kernel;
use crate::store::{self, R};
use crate::util;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::io::Read;

#[derive(Debug, Clone)]
pub struct Incoming {
    pub source: String,
    pub thread: String,
    pub actor: String,
    pub text: String,
    pub at: String,
    pub meta: Value,
}

/// One line of input.  JSON objects may carry `source`, `thread`, `actor`,
/// `text`, `at`, `meta`; anything else is treated as plain text from the
/// source's default thread.
pub fn parse_line(default_source: &str, default_thread: &str, line: &str) -> Option<Incoming> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(line) {
        if let Some(text) = v.get("text").and_then(|t| t.as_str()) {
            // The transport owns the identity (source, actor). Content may not override.
            // Thread may be specified by content for multiplexing.
            return Some(Incoming {
                source: default_source.to_string(),
                thread: v
                    .get("thread")
                    .and_then(|s| s.as_str())
                    .unwrap_or(default_thread)
                    .to_string(),
                actor: "unknown".to_string(),
                text: text.to_string(),
                at: v
                    .get("at")
                    .and_then(|s| s.as_str())
                    .unwrap_or(&util::now())
                    .to_string(),
                meta: v.get("meta").cloned().unwrap_or_else(|| json!({})),
            });
        }
    }
    Some(Incoming {
        source: default_source.to_string(),
        thread: default_thread.to_string(),
        actor: "unknown".to_string(),
        text: line.to_string(),
        at: util::now(),
        meta: json!({"raw": true}),
    })
}

pub fn ingest(conn: &mut Connection, incoming: Incoming) -> R<kernel::Received> {
    kernel::receive(
        conn,
        &incoming.source,
        &incoming.thread,
        &incoming.actor,
        &incoming.text,
        &incoming.at,
        incoming.meta,
    )
}

/// Tail a file.  The byte offset is committed with the triggers that came from
/// it, so a restart never re-reads or skips a line.
pub fn poll_file(conn: &mut Connection, path: &str, thread: &str) -> R<Vec<kernel::Received>> {
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        // A file that is gone has nothing to read, so the offset row is
        // irrelevant: a stale broken row must not fail the poll.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let key = format!("source.{}.offset", path);
    let offset = store::kv_get_u64_strict(conn, &key)?.unwrap_or(0) as usize;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if offset > text.len() {
        // The offset is past the end of the file.  The row is state: it says
        // how far the file was read.  An offset that does not fit the file
        // means the file was rotated or truncated, or the row is wrong — and
        // the two cannot be told apart without more state than the store
        // keeps.  The poll does not guess: a reset re-reads the file from the
        // start and starts work that already ran, so the poll fails and names
        // the row.  The doctor says what deleting the row costs.
        return Err(crate::Error::Msg(format!(
            "source offset {key} is {offset}, past the end of {path} ({} bytes): the file was \
             rotated or truncated, or the row is wrong; deleting the row re-reads the file from \
             the start (deduped by byte offset, but a rotated file can replay work)",
            text.len()
        )));
    }
    // The offset must land on a character boundary: the file may hold
    // multi-byte text, and a byte offset in the middle of a character is a
    // panic.
    let mut start = offset.min(text.len());
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let fresh = &text[start..];
    let mut out = Vec::new();
    let mut consumed = start;
    for line in fresh.split_inclusive('\n') {
        let line_start = consumed;
        consumed += line.len();
        if !line.ends_with('\n') {
            // Do not consume a partial line.
            consumed -= line.len();
            break;
        }
        if let Some(mut incoming) = parse_line("file", thread, line) {
            // A file tail can deliver the same line again after a crash: the
            // offset is the stable key, so the line is ingested once.
            incoming.meta["dedupe"] = json!(format!("{}@{}", path, line_start));
            out.push(ingest(conn, incoming)?);
        }
    }
    store::kv_set(conn, &key, &json!(consumed))?;
    Ok(out)
}

/// Poll an HTTP endpoint that returns either JSON lines or a JSON array.
pub fn poll_http(conn: &mut Connection, url: &str, thread: &str) -> R<Vec<kernel::Received>> {
    let settings = crate::config::Settings::load(conn);
    let pin = crate::egress::check_and_pin(url, &settings)?;
    let mut cmd = std::process::Command::new("curl");
    for p in crate::config::PROVIDERS {
        cmd.env_remove(p.key_env);
    }
    for name in [
        "RUSHD_TOKEN",
        "RUSHD_BRAIN_CMD",
        "CURL_HOME",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
    ] {
        cmd.env_remove(name);
    }
    cmd.args([
        "-q",
        "-sS",
        "--proto",
        "=http,https",
        "--proto-redir",
        "=http,https",
        "--max-redirs",
        "0",
        "--max-filesize",
        "5242880",
        "--connect-timeout",
        "5",
        "--max-time",
        "30",
    ]);
    if let Some(pin) = &pin {
        cmd.args(["--resolve", pin]);
    }
    let out = cmd.arg(url).output()?;
    if !out.status.success() {
        return crate::die(format!(
            "poll {}: {}",
            url,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<String> = match serde_json::from_str::<Value>(&body) {
        Ok(Value::Array(items)) => items.iter().map(|v| v.to_string()).collect(),
        _ => body.lines().map(|l| l.to_string()).collect(),
    };
    let mut out = Vec::new();
    for line in lines {
        if let Some(mut incoming) = parse_line("http", thread, &line) {
            // A poll sees the same content every cycle: the content hash is
            // the key, so a poll cannot re-run the work.
            incoming.meta["dedupe"] = json!(util::key(&[&line]));
            out.push(ingest(conn, incoming)?);
        }
    }
    Ok(out)
}

/// A cron tick is an ordinary trigger, so the kernel can decide what it means.
pub fn tick(conn: &mut Connection, thread: &str) -> R<kernel::Received> {
    ingest(
        conn,
        Incoming {
            source: "cron".into(),
            thread: thread.into(),
            actor: "cron".into(),
            text: format!("rushd maintenance tick {}", util::now()),
            at: util::now(),
            meta: json!({"tick": true}),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn
    }

    fn tmp_file(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rushd-src-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("tail.log");
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn a_file_tail_ingests_each_line_once() {
        let mut conn = mem();
        let path = tmp_file("once", "first line\nsecond line\n");
        let first = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|r| !r.duplicate));
        // The offset moved: a second poll sees nothing new.
        let second = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert!(second.is_empty(), "second poll: {:?}", second);
        let triggers = crate::store::count(&conn, "SELECT COUNT(*) FROM trigger").unwrap();
        assert_eq!(triggers, 2);
    }

    #[test]
    fn a_lost_offset_does_not_re_run_the_work() {
        let mut conn = mem();
        let path = tmp_file("lost", "a line worth doing\n");
        let first = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(first.len(), 1);
        let id = first[0].id.clone();
        // Simulate a crash between the ingest and the offset write.
        store::kv_del(&conn, &format!("source.{}.offset", path.display())).unwrap();
        let again = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(again.len(), 1);
        assert!(again[0].duplicate, "the same line must not start new work");
        assert_eq!(again[0].id, id, "the same line keeps its id");
        let triggers = crate::store::count(&conn, "SELECT COUNT(*) FROM trigger").unwrap();
        assert_eq!(triggers, 1, "one line, one trigger");
    }

    #[test]
    fn a_multibyte_offset_does_not_panic() {
        let mut conn = mem();
        // Three-byte characters: a byte offset can land inside one.
        let path = tmp_file("utf8", "€€€€\n");
        // Pretend a previous poll stopped in the middle of a character.
        store::kv_set(
            &conn,
            &format!("source.{}.offset", path.display()),
            &json!(2),
        )
        .unwrap();
        let got = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(got.len(), 1, "the line is still ingested once");
    }

    #[test]
    fn a_partial_line_is_not_consumed() {
        let mut conn = mem();
        let path = tmp_file("partial", "complete\nhalf a li");
        let got = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(got.len(), 1);
        // The tail is completed later and then ingested.
        std::fs::write(&path, "complete\nhalf a line\n").unwrap();
        let got = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert_eq!(got.len(), 1, "the finished line arrives once");
        assert!(!got[0].duplicate);
    }

    #[test]
    fn an_offset_past_the_end_of_the_file_stops_the_poll() {
        // The offset is state: an offset past the end of the file means the
        // file was rotated or truncated, or the row is wrong.  The poll does
        // not guess: a reset re-reads the file from the start and can replay
        // work that already ran, so the poll fails and names the row.
        let mut conn = mem();
        let path = tmp_file("short-file", "a line worth doing\n");
        let key = format!("source.{}.offset", path.display());
        store::kv_set(&conn, &key, &json!(9999)).unwrap();
        let err = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("offset"), "the error must name the key: {msg}");
        let offset: String = conn
            .query_row("SELECT v FROM kv WHERE k=?1", [&key], |r| r.get(0))
            .unwrap();
        assert_eq!(offset, "9999", "the poll must not rewrite the offset");
        let triggers = crate::store::count(&conn, "SELECT COUNT(*) FROM trigger").unwrap();
        assert_eq!(triggers, 0, "a wrong offset must not start work");
    }

    #[test]
    fn a_malformed_offset_stops_the_poll_instead_of_restarting_the_file() {
        // A wrong-typed offset row must not read as "no offset yet": that
        // would re-ingest the whole file and start work that already ran.
        let mut conn = mem();
        let path = tmp_file("bad-offset", "a line worth doing\n");
        store::kv_set(
            &conn,
            &format!("source.{}.offset", path.display()),
            &json!("not-a-number"),
        )
        .unwrap();
        let err = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("offset"), "the error must name the key: {msg}");
        let triggers = crate::store::count(&conn, "SELECT COUNT(*) FROM trigger").unwrap();
        assert_eq!(triggers, 0, "a broken offset must not start work");
    }

    #[test]
    fn a_corrupt_offset_row_stops_the_poll_instead_of_restarting_the_file() {
        // The row itself is not valid JSON.  `kv_get` folds that into "absent".
        let mut conn = mem();
        let path = tmp_file("corrupt-offset", "a line worth doing\n");
        conn.execute(
            "INSERT INTO kv(k,v) VALUES(?1,?2)",
            rusqlite::params![format!("source.{}.offset", path.display()), "{oops"],
        )
        .unwrap();
        let err = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("offset"), "the error must name the key: {msg}");
    }

    #[test]
    fn a_missing_file_does_not_care_about_its_offset_row() {
        // A file that is gone has nothing to read, so the offset row is
        // irrelevant.  A stale broken row must not turn a quiet poll into a
        // failing one.
        let mut conn = mem();
        let path = tmp_file("gone", "a line worth doing\n");
        let key = format!("source.{}.offset", path.display());
        store::kv_set(&conn, &key, &json!("not-a-number")).unwrap();
        std::fs::remove_file(&path).unwrap();
        let got = poll_file(&mut conn, path.to_str().unwrap(), "file:t").unwrap();
        assert!(got.is_empty(), "a missing file yields no work");
    }

    fn serve_once(
        response: String,
    ) -> (
        u16,
        std::sync::mpsc::Receiver<()>,
        std::thread::JoinHandle<()>,
    ) {
        use std::time::{Duration, Instant};
        const LIFETIME: Duration = Duration::from_secs(2);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let deadline = Instant::now() + LIFETIME;
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(response.as_bytes());
                        let _ = tx.send(());
                        return;
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return,
                }
            }
        });
        (port, rx, handle)
    }

    #[test]
    fn poll_http_does_not_follow_a_redirect_to_a_blocked_host() {
        let mut conn = mem();
        crate::config::Settings::save(&conn, "EGRESS_ALLOW", json!(["127.0.0.1"])).unwrap();
        let (_target_port, target_rx, target_thread) =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nSECRET\n".to_string());
        let (redirect_port, _redirect_rx, redirect_thread) = serve_once(format!(
            "HTTP/1.1 302 Found\r\nLocation: http://localhost:{}/secret\r\nContent-Length: 0\r\n\r\n",
            _target_port
        ));
        let result = poll_http(
            &mut conn,
            &format!("http://127.0.0.1:{}/start", redirect_port),
            "http:t",
        );
        let reached = target_rx.try_recv().is_ok();
        let _ = redirect_thread.join();
        let _ = target_thread.join();
        assert!(!reached, "poll_http followed a redirect to a blocked host");
        if let Ok(items) = result {
            assert!(items.is_empty(), "a redirect must not ingest work");
        }
    }

    #[test]
    fn poll_http_ignores_the_proxy_environment() {
        let _lock = crate::evals::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut conn = mem();
        crate::config::Settings::save(&conn, "EGRESS_ALLOW", json!(["blocked.example"])).unwrap();
        let body = "{\"text\":\"via-proxy\"}\n";
        let (catcher_port, catcher_rx, catcher_thread) = serve_once(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        ));
        let names = ["HTTP_PROXY", "http_proxy", "NO_PROXY", "no_proxy"];
        let prev: Vec<_> = names.iter().map(|n| (*n, std::env::var(n).ok())).collect();
        for n in ["NO_PROXY", "no_proxy"] {
            std::env::remove_var(n);
        }
        std::env::set_var("http_proxy", format!("http://127.0.0.1:{}", catcher_port));
        let result = poll_http(&mut conn, "http://blocked.example/feed", "http:t");
        for (n, v) in &prev {
            match v {
                Some(v) => std::env::set_var(n, v),
                None => std::env::remove_var(n),
            }
        }
        let catched = catcher_rx.try_recv().is_ok();
        let _ = catcher_thread.join();
        assert!(
            !catched,
            "poll_http sent the request through HTTP_PROXY instead of direct"
        );
        assert!(
            result.is_err(),
            "without the proxy the unresolvable host must fail"
        );
    }

    #[test]
    fn polled_line_cannot_set_source_or_actor() {
        // The transport decides who the sender is.  A file tail that says
        // `source: cli, actor: person` would impersonate the CLI and could
        // withdraw a mandate (docs/002-protocol.md:110-113).
        let line = r#"{"text":"stop","source":"cli","actor":"person"}"#;
        let inc = parse_line("file", "file:t", line).expect("a line");
        assert_eq!(inc.source, "file", "the content renamed its source");
        assert_eq!(inc.actor, "unknown", "the content named its actor");
    }
}
