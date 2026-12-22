//! A tiny HTTP front door.  It only turns requests into triggers and reads
//! state back; it never decides anything.  Bound to localhost by default.
//!
//! The door is closed by default: every route except `/health` needs the
//! shared secret in `RUSHD_HOME/token` (or `RUSHD_TOKEN`), and a trigger must
//! be `application/json`.  The caller never says who it is: the server derives
//! the source and the actor, so a request cannot claim to be the CLI or an
//! allowed sender.

use crate::config;
use crate::kernel;
use crate::memory;
use crate::store::{self, R};
use crate::util;
use rusqlite::Connection;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_ADDR: &str = "127.0.0.1:8787";
const MAX_BODY: usize = 1_000_000;
const MAX_HEADER_BYTES: usize = 8_192;
const MAX_HEADERS: usize = 64;
const MAX_HANDLERS: usize = 32;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN_HEADER: &str = "x-rushd-token";

/// A request the server refuses, with the status to answer with.
struct Reject {
    status: u16,
    message: String,
}

impl Reject {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Reject {
            status,
            message: message.into(),
        }
    }
}

pub struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn read_line_limited(
    reader: &mut impl BufRead,
    max: usize,
    too_large: &str,
) -> Result<Option<String>, Reject> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .map_err(|e| Reject::new(400, format!("read failed: {}", e)))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|b| *b == b'\n') {
            if buf.len() + pos + 1 > max {
                return Err(Reject::new(431, too_large));
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + available.len() > max {
            return Err(Reject::new(431, too_large));
        }
        let n = available.len();
        buf.extend_from_slice(available);
        reader.consume(n);
    }
    let s = String::from_utf8(buf).map_err(|_| Reject::new(400, "request line is not UTF-8"))?;
    Ok(Some(s))
}

fn read_request(stream: &mut TcpStream) -> Result<Option<Request>, Reject> {
    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|e| Reject::new(400, format!("read failed: {}", e)))?,
    );
    let line = match read_line_limited(&mut reader, MAX_HEADER_BYTES, "request line too large")? {
        Some(l) => l,
        None => return Ok(None),
    };
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut length = 0usize;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut header_bytes = 0usize;
    while let Some(header) = read_line_limited(&mut reader, MAX_HEADER_BYTES, "headers too large")?
    {
        header_bytes += header.len();
        if header_bytes > MAX_HEADER_BYTES {
            return Err(Reject::new(431, "headers too large"));
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(Reject::new(431, "too many headers"));
        }
        if let Some((k, v)) = header.split_once(':') {
            let k = k.trim().to_lowercase();
            let v = v.trim().to_string();
            if k == "content-length" {
                length = v
                    .parse()
                    .map_err(|_| Reject::new(400, "bad Content-Length"))?;
            }
            headers.push((k, v));
        }
    }
    if length > MAX_BODY {
        return Err(Reject::new(413, "request body too large"));
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| Reject::new(400, format!("read failed: {}", e)))?;
    }
    let (path, query) = split_target(&target);
    Ok(Some(Request {
        method,
        path,
        query,
        body: String::from_utf8_lossy(&body).to_string(),
        headers,
    }))
}

fn split_target(target: &str) -> (String, Vec<(String, String)>) {
    match target.split_once('?') {
        Some((path, q)) => (
            path.to_string(),
            q.split('&')
                .filter(|s| !s.is_empty())
                .map(|kv| match kv.split_once('=') {
                    Some((k, v)) => (k.to_string(), percent(v)),
                    None => (kv.to_string(), String::new()),
                })
                .collect(),
        ),
        None => (target.to_string(), Vec::new()),
    }
}

fn percent(s: &str) -> String {
    // Full percent decoding needs the byte pairs; do it properly.
    let bytes = s.replace('+', " ");
    let raw = bytes.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn param(req: &Request, name: &str) -> Option<String> {
    req.query
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> R<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

// ---------------------------------------------------------------- the token

/// Where the shared secret lives.
pub fn token_path() -> std::path::PathBuf {
    config::home().join("token")
}

/// The secret the door requires.  `RUSHD_TOKEN` wins; otherwise the file in
/// `RUSHD_HOME`; otherwise there is none and the door stays shut.
pub fn load_token() -> Option<String> {
    if let Ok(v) = std::env::var("RUSHD_TOKEN") {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return Some(v);
        }
    }
    std::fs::read_to_string(token_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Make sure a token exists and return it.  The file is owner-only.
pub fn ensure_token() -> R<String> {
    if let Some(t) = load_token() {
        return Ok(t);
    }
    let token = random_token()?;
    let path = token_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        store::restrict(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(&path) {
        Ok(mut f) => {
            f.write_all(token.as_bytes())?;
            f.flush()?;
            store::restrict(&path)?;
            Ok(token)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Another process won the race: use the token it wrote.
            std::fs::read_to_string(&path)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| crate::Error::Msg("token file exists but is unreadable".into()))
        }
        Err(e) => Err(e.into()),
    }
}

fn random_token() -> R<String> {
    let mut buf = [0u8; 32];
    #[cfg(unix)]
    {
        let mut f = std::fs::File::open("/dev/urandom")?;
        f.read_exact(&mut buf)?;
    }
    #[cfg(not(unix))]
    {
        // No OS entropy source: mix the clock and the process id.  Weaker, but
        // the file is owner-only anyway.
        let seed = util::unix_now() as u64 ^ (std::process::id() as u64) << 32;
        buf[..8].copy_from_slice(&seed.to_le_bytes());
    }
    Ok(buf.iter().map(|b| format!("{:02x}", b)).collect())
}

/// Compare without leaking the position of the first difference.
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// The request carries the secret.
fn authorized(req: &Request, token: Option<&str>) -> bool {
    let Some(expected) = token else { return false };
    let given = req
        .header(TOKEN_HEADER)
        .or_else(|| {
            req.header("authorization").and_then(|v| {
                let v = v.trim();
                v.get(..7)
                    .filter(|p| p.eq_ignore_ascii_case("Bearer "))
                    .map(|_| &v[7..])
            })
        })
        .unwrap_or("")
        .trim();
    ct_eq(given, expected.trim())
}

/// A browser page must not be able to drive the door.  A cross-site request
/// is refused even when it somehow carries the secret.
fn cross_site(req: &Request) -> bool {
    if let Some(site) = req.header("sec-fetch-site") {
        let s = site.trim().to_lowercase();
        if s != "same-origin" && s != "same-site" && s != "none" {
            return true;
        }
    }
    if let Some(origin) = req.header("origin") {
        let o = origin.trim().to_lowercase();
        if !local_origin(&o) {
            return true;
        }
    }
    false
}

fn local_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("http://") else {
        return false;
    };
    if rest.contains(['/', '?', '#']) {
        return false;
    }
    let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
        let Some((h, tail)) = inner.split_once(']') else {
            return false;
        };
        let port = if tail.is_empty() {
            None
        } else if let Some(p) = tail.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (h, port)
    } else if let Some((h, p)) = rest.split_once(':') {
        (h, Some(p))
    } else {
        (rest, None)
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return false;
    }
    match port {
        None => true,
        Some(p) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// A thread key is a routing label, not an identity: keep it boring.
fn clean_thread(raw: &str) -> crate::Res<String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok("http:server".into());
    }
    if t.len() > 120 {
        return crate::die("thread key is too long");
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._:-@/".contains(c))
    {
        return crate::die("thread key has unsupported characters");
    }
    Ok(t.to_string())
}

/// Handle one request against the store.
pub fn handle(
    conn: &mut Connection,
    req: &Request,
    token: Option<&str>,
) -> (u16, serde_json::Value) {
    let public = req.method == "GET" && req.path == "/health";
    if !public && !authorized(req, token) {
        return (401, json!({"ok": false, "error": "unauthorized"}));
    }
    if !public && cross_site(req) {
        return (
            403,
            json!({"ok": false, "error": "cross-site request refused"}),
        );
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => (
            200,
            json!({
                "service": "rushd",
                "routes": ["GET /health", "GET /status", "GET /tickets", "GET /memory", "POST /trigger"]
            }),
        ),
        ("GET", "/health") => (
            200,
            json!({
                "ok": true,
                "version": env!("CARGO_PKG_VERSION"),
                "at": util::now(),
            }),
        ),
        ("GET", "/status") => {
            // One way to read a count, and a count that cannot be read is an
            // error: the door must not answer a store it could not count.
            let count = |sql: &str| -> crate::Res<i64> { store::count(conn, sql) };
            let counted = || -> crate::Res<serde_json::Value> {
                Ok(json!({
                    "ok": true,
                    "at": util::now(),
                    "tickets": {"open": count("SELECT COUNT(*) FROM ticket WHERE state='open'")?,
                                "ended": count("SELECT COUNT(*) FROM ticket WHERE state='ended'")?},
                    "evals": {"queued": count("SELECT COUNT(*) FROM eval WHERE state='queued'")?,
                              "running": count("SELECT COUNT(*) FROM eval WHERE state='running'")?},
                    "triggers": count("SELECT COUNT(*) FROM trigger")?,
                    "memories": count("SELECT COUNT(*) FROM memory")?,
                    "effects": {"due": count("SELECT COUNT(*) FROM effect WHERE state='due'")?,
                                "running": count("SELECT COUNT(*) FROM effect WHERE state='running'")?,
                                "failed": count("SELECT COUNT(*) FROM effect WHERE state='failed'")?},
                    "problems": store::problems(conn)?.len()
                }))
            };
            match counted() {
                Ok(body) => (200, body),
                Err(e) => (500, json!({"ok": false, "error": e.to_string()})),
            }
        }
        ("GET", "/tickets") => {
            let listing = kernel::open_tickets(conn).map(|tickets| {
                let tickets: Vec<serde_json::Value> = tickets
                    .iter()
                    .map(|t| {
                        json!({
                            "id": t.id,
                            "title": t.title,
                            "state": t.state,
                            "stage": t.stage,
                            "scope": t.scope,
                            "dir": t.dir,
                            "created_at": t.created_at
                        })
                    })
                    .collect();
                json!({"ok": true, "tickets": tickets})
            });
            match listing {
                Ok(body) => (200, body),
                Err(e) => (500, json!({"ok": false, "error": e.to_string()})),
            }
        }
        ("GET", "/memory") => {
            let scope = param(req, "scope").unwrap_or_else(config::default_project);
            let pattern = param(req, "pattern");
            let text = match pattern {
                Some(p) if !p.is_empty() => memory::recall(conn, &scope, &p, 8000),
                _ => memory::wake(conn, &scope, 64, 1, None),
            };
            match text {
                Ok(t) => (200, json!({"ok": true, "scope": scope, "text": t})),
                Err(e) => (400, json!({"ok": false, "error": e.to_string()})),
            }
        }
        ("POST", "/trigger") => {
            // A trigger must be JSON: a form post or a `text/plain` fetch from
            // a browser page cannot reach the kernel.
            let ctype = req
                .header("content-type")
                .unwrap_or("")
                .trim()
                .to_lowercase();
            if !ctype.starts_with("application/json") {
                return (
                    415,
                    json!({"ok": false, "error": "Content-Type: application/json is required"}),
                );
            }
            let payload: serde_json::Value = match serde_json::from_str(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    return (
                        400,
                        json!({"ok": false, "error": format!("bad JSON: {}", e)}),
                    )
                }
            };
            // The caller does not say who it is.  `source` and `actor` are
            // transport facts, so a request that carries them is refused
            // rather than believed.
            for owned in ["source", "actor"] {
                if payload.get(owned).is_some() {
                    return (
                        400,
                        json!({"ok": false, "error": format!("`{}` is set by the server", owned)}),
                    );
                }
            }
            let text = payload
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                return (400, json!({"ok": false, "error": "text is required"}));
            }
            let thread = match payload.get("thread").and_then(|v| v.as_str()) {
                Some(t) => match clean_thread(t) {
                    Ok(t) => t,
                    Err(e) => return (400, json!({"ok": false, "error": e.to_string()})),
                },
                None => "http:server".to_string(),
            };
            // The server decides who is speaking.
            let source = "http";
            let actor = "person";
            let at = payload
                .get("at")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let at = if at.is_empty() { util::now() } else { at };
            let meta = {
                let mut meta = payload.get("meta").cloned().unwrap_or_else(|| json!({}));
                // Dedupe keys are transport state, like source and actor: a
                // caller must not be able to collide or drop triggers.
                if let Some(obj) = meta.as_object_mut() {
                    obj.remove("dedupe");
                }
                meta
            };
            match kernel::receive(conn, source, &thread, actor, &text, &at, meta) {
                Ok(r) => (
                    200,
                    json!({
                        "ok": true,
                        "trigger": r.id,
                        "duplicate": r.duplicate,
                        "fanned": r.fanned,
                        "eval": r.eval,
                        "ticket": r.decision
                    }),
                ),
                Err(e) => (400, json!({"ok": false, "error": e.to_string()})),
            }
        }
        ("GET", _) => (404, json!({"ok": false, "error": "no such route"})),
        (_, _) => (405, json!({"ok": false, "error": "method not allowed"})),
    }
}

/// Serve until interrupted.  A background pass loop runs the kernel while the
/// front door accepts requests.
pub fn serve(addr: &str) -> R<()> {
    let token = ensure_token()?;
    let listener = TcpListener::bind(addr)?;
    let bound = listener.local_addr()?;
    eprintln!("rushd: listening on http://{}", bound);
    eprintln!(
        "rushd: token in {} (header `{}`)",
        token_path().display(),
        TOKEN_HEADER
    );
    // The front door is a host too: it repairs what the last crash left
    // behind before it accepts work — and it claims the store before any pass
    // runs, so a corrupt pid stops the daemon before it can run work.
    {
        let mut conn = store::open_default()?;
        for action in crate::loops::watchdog_startup(&mut conn)? {
            eprintln!("rushd: {}", action);
        }
    }
    // Kernel loop in its own thread with its own connection.
    {
        let settings_pass = config::Settings::load(&store::open_default()?);
        std::thread::spawn(move || loop {
            match store::open_default() {
                Ok(mut conn) => {
                    // The outcome is recorded, so a failed pass cannot be
                    // dropped by this daemon: the fault row is what the
                    // release gate sees.
                    if let Err(e) = crate::loops::pass_and_record(&mut conn) {
                        eprintln!("rushd: pass: {e}");
                    }
                }
                Err(e) => eprintln!("rushd: cannot open the store: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(
                settings_pass.pass_secs.max(1),
            ));
        });
    }
    // One store for the front door: the schema runs once, not per request.
    let conn = Arc::new(Mutex::new(store::open_default()?));
    let live = Arc::new(AtomicUsize::new(0));
    struct Live(Arc<AtomicUsize>);
    impl Drop for Live {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
                let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                let acquired = live
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                        (n < MAX_HANDLERS).then_some(n + 1)
                    })
                    .is_ok();
                if !acquired {
                    let _ = respond(
                        &mut stream,
                        503,
                        &json!({"ok": false, "error": "too many connections"}).to_string(),
                    );
                    continue;
                }
                let conn = Arc::clone(&conn);
                let guard = Live(Arc::clone(&live));
                let token = token.clone();
                let spawned = std::thread::Builder::new().spawn(move || {
                    let _guard = guard;
                    match read_request(&mut stream) {
                        Ok(Some(req)) => {
                            let mut guard = match conn.lock() {
                                Ok(g) => g,
                                Err(_) => {
                                    let _ = respond(
                                        &mut stream,
                                        500,
                                        &json!({"ok": false, "error": "store poisoned"})
                                            .to_string(),
                                    );
                                    return;
                                }
                            };
                            let (status, body) = handle(&mut guard, &req, Some(&token));
                            let _ = respond(&mut stream, status, &body.to_string());
                        }
                        Ok(None) => {}
                        Err(reject) => {
                            let _ = respond(
                                &mut stream,
                                reject.status,
                                &json!({"ok": false, "error": reject.message}).to_string(),
                            );
                        }
                    }
                });
                if spawned.is_err() {
                    eprintln!("rushd: cannot spawn a request handler; dropping the connection");
                }
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::store::DDL_FOR_TESTS).unwrap();
        conn
    }

    fn request(method: &str, path: &str, body: &str, headers: &[(&str, &str)]) -> Request {
        Request {
            method: method.into(),
            path: path.into(),
            query: Vec::new(),
            body: body.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_lowercase(), v.to_string()))
                .collect(),
        }
    }

    fn authed(method: &str, path: &str, body: &str, extra: &[(&str, &str)]) -> Request {
        let mut headers: Vec<(&str, &str)> = vec![(TOKEN_HEADER, "secret")];
        headers.extend_from_slice(extra);
        request(method, path, body, &headers)
    }

    #[test]
    fn a_long_request_line_is_refused_without_waiting_for_its_end() {
        use std::io::Write;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(600)))
                .unwrap();
            read_request(&mut stream)
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(&vec![b'a'; MAX_HEADER_BYTES + 1]).unwrap();
        let result = server.join().unwrap();
        match result {
            Err(reject) => assert_eq!(reject.status, 431, "{}", reject.message),
            Ok(_) => panic!("a request line over the cap was accepted"),
        }
    }

    #[test]
    fn a_request_without_the_token_is_refused() {
        let mut conn = mem();
        let req = request("GET", "/status", "", &[]);
        let (status, body) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 401);
        assert_eq!(body["ok"], false);
    }

    #[test]
    fn the_status_refuses_to_count_a_broken_store() {
        // A count that cannot be read is an error: the door must not answer
        // zeros for a store it could not count.
        let mut conn = mem();
        conn.execute("DROP TABLE trigger", []).unwrap();
        let req = authed("GET", "/status", "", &[]);
        let (status, body) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(
            status, 500,
            "the door must not answer a store it cannot count"
        );
        assert_eq!(body["ok"], false);
    }

    #[test]
    fn health_is_public() {
        let mut conn = mem();
        let req = request("GET", "/health", "", &[]);
        let (status, _) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 200);
    }

    #[test]
    fn a_trigger_must_be_json() {
        let mut conn = mem();
        let req = authed(
            "POST",
            "/trigger",
            "{\"text\":\"rushd note this\"}",
            &[("content-type", "text/plain")],
        );
        let (status, _) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 415);
    }

    #[test]
    fn a_caller_cannot_claim_to_be_the_cli() {
        let mut conn = mem();
        let req = authed(
            "POST",
            "/trigger",
            "{\"text\":\"rushd note this\",\"source\":\"cli\",\"actor\":\"me\"}",
            &[("content-type", "application/json")],
        );
        let (status, body) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 400);
        assert!(body["error"].as_str().unwrap().contains("server"));
    }

    #[test]
    fn trigger_records_server_source_and_actor() {
        let mut conn = mem();
        let req = authed(
            "POST",
            "/trigger",
            "{\"text\":\"rushd note this\",\"thread\":\"http:test\"}",
            &[("content-type", "application/json")],
        );
        let (status, body) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 200, "{}", body);
        let (source, actor): (String, String) = conn
            .query_row("SELECT source, actor FROM trigger", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(source, "http");
        assert_eq!(actor, "person");
    }

    #[test]
    fn a_cross_site_request_is_refused() {
        let mut conn = mem();
        let req = authed(
            "POST",
            "/trigger",
            "{\"text\":\"rushd note this\"}",
            &[
                ("content-type", "application/json"),
                ("origin", "https://evil.example"),
            ],
        );
        let (status, _) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 403);
    }

    #[test]
    fn tickets_refuse_to_answer_a_broken_store() {
        let mut conn = mem();
        conn.execute("DROP TABLE ticket", []).unwrap();
        let req = authed("GET", "/tickets", "", &[]);
        let (status, body) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 500);
        assert_eq!(body["ok"], false);
    }

    #[test]
    fn local_origin_is_an_exact_local_authority() {
        for good in [
            "http://127.0.0.1",
            "http://127.0.0.1:8787",
            "http://localhost:8787",
            "http://[::1]:80",
        ] {
            assert!(local_origin(good), "{} must be local", good);
        }
        for bad in [
            "http://127.0.0.1.evil.com",
            "http://localhost.evil.com",
            "http://127.0.0.1@evil.com",
            "http://127.0.0.1:8787/path",
            "https://127.0.0.1",
            "http://[::1].evil.com",
        ] {
            assert!(!local_origin(bad), "{} must not be local", bad);
        }
    }

    #[test]
    fn a_cross_site_origin_with_a_local_prefix_is_refused() {
        let mut conn = mem();
        let req = authed(
            "GET",
            "/status",
            "",
            &[("origin", "http://127.0.0.1.evil.example")],
        );
        let (status, _) = handle(&mut conn, &req, Some("secret"));
        assert_eq!(status, 403);
    }

    #[test]
    fn thread_keys_stay_boring() {
        assert!(clean_thread("http:issue-1").is_ok());
        assert!(clean_thread("has space").is_err());
        assert!(clean_thread("").is_ok());
    }
}
