//! The harness both end-to-end suites share.
//!
//! One set of rules, so the mock suite and the real-brain suite cannot drift
//! apart: a scratch home per test, the product's own surface only, waits that
//! poll with a deadline, daemons that are always killed.
//!
//! The one thing that differs is the brain, and the difference is structural:
//! a `Brain::Mock` home sets the scripted steps, a `Brain::Real` home removes
//! them.  A real-brain test cannot fall back to the mock by accident.

#![allow(dead_code)]

use rusqlite::Connection;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_rushd");
pub const SCOPE: &str = "project:e2e";

/// One scripted brain step that serves both roles it has to serve: the
/// assessor reads `outcome`, the worker reads `kind` and `text`.  The mock
/// brain is rebuilt from this list for every call, so both roles see the same
/// first step.
pub const MOCK_STEPS: &str = r#"[{"thought":"the request is clear","tool":"finish","args":{"outcome":"accept","scope":"project:e2e","reason":"a clear request","kind":"ready","text":"did the thing"}}]"#;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Which brain the product under test talks to.
#[derive(Clone)]
pub enum Brain {
    /// The scripted mock: no network, no key, deterministic.
    Mock,
    /// A real provider, named the way a user names it (`nvidia`,
    /// `cli:opencode`, `ollama`, …).  The scripted steps are removed from the
    /// environment, so this cannot degrade into the mock.
    Real(String),
}

/// A scratch home: one store, one working directory, one process
/// environment.  Everything a test touches lives under it and dies with it.
pub struct Home {
    pub dir: PathBuf,
    pub cwd: PathBuf,
    brain: Brain,
}

impl Home {
    /// A home that talks to the scripted mock.
    pub fn new(tag: &str) -> Home {
        Home::make(tag, Brain::Mock)
    }

    /// A home that talks to a real provider.
    pub fn new_real(tag: &str, spec: &str) -> Home {
        Home::make(tag, Brain::Real(spec.to_string()))
    }

    fn make(tag: &str, brain: Brain) -> Home {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("rushd-e2e-{}-{}-{}", std::process::id(), tag, n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch home");
        let cwd = dir.join("cwd");
        std::fs::create_dir_all(&cwd).expect("the scratch working directory");
        Home { dir, cwd, brain }
    }

    /// The command a user would type.  `extra` adds environment; `without_key`
    /// removes the provider keys — the scenario that proves the product fails
    /// loudly when the key is missing.
    pub fn command_with(
        &self,
        args: &[&str],
        extra: &[(&str, &str)],
        without_key: bool,
    ) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(&self.cwd)
            .env("RUSHD_HOME", &self.dir)
            .env("RUSHD_SCOPE", SCOPE)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            c.env(key, value);
        }
        // The hidden overrides: a brain command from the environment could
        // answer instead of the provider, and a base URL could point the
        // provider at something local that pretends to be it.  A test must
        // not inherit either.
        for key in [
            "RUSHD_BRAIN_CMD",
            "OPENAI_BASE_URL",
            "OLLAMA_BASE_URL",
            "LOCAL_BASE_URL",
            "NVIDIA_BASE_URL",
            "GEMINI_BASE_URL",
            "ANTHROPIC_BASE_URL",
        ] {
            c.env_remove(key);
        }
        match &self.brain {
            Brain::Mock => {
                c.env("RUSHD_BRAIN", "mock");
                c.env("RUSHD_MOCK_STEPS", MOCK_STEPS);
                // A key in the environment would let a test reach the network
                // by accident, and a token in the environment would change the
                // door.
                for key in [
                    "OPENAI_API_KEY",
                    "ANTHROPIC_API_KEY",
                    "GEMINI_API_KEY",
                    "NVIDIA_API_KEY",
                ] {
                    c.env_remove(key);
                }
            }
            Brain::Real(spec) => {
                c.env("RUSHD_BRAIN", spec);
                // The scripted steps must not be there: this layer talks to a
                // model, not to a script.
                c.env_remove("RUSHD_MOCK_STEPS");
                if without_key {
                    for key in [
                        "OPENAI_API_KEY",
                        "ANTHROPIC_API_KEY",
                        "GEMINI_API_KEY",
                        "NVIDIA_API_KEY",
                    ] {
                        c.env_remove(key);
                    }
                }
            }
        }
        // The token in the environment would change the door: the tests read
        // the token the daemon wrote.
        c.env_remove("RUSHD_TOKEN");
        c
    }

    /// The command a user would type, with the environment that makes it
    /// deterministic: the scratch home, a fixed scope, and the chosen brain.
    pub fn command(&self, args: &[&str]) -> Command {
        self.command_with(args, &[], false)
    }

    /// Run a command with the provider's key removed.
    pub fn run_without_key(&self, args: &[&str]) -> Output {
        let out = self
            .command_with(args, &[], true)
            .output()
            .expect("rushd runs");
        self.show(args, &out);
        out
    }

    pub fn run(&self, args: &[&str]) -> Output {
        let out = self.command(args).output().expect("rushd runs");
        self.show(args, &out);
        out
    }

    /// Run a command that must succeed, and return what it printed.
    pub fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "rushd {:?} failed ({}):\n{}{}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Run a command that may not return on its own (a daemon), and give up
    /// after `secs`.  The output is kept in files, so a daemon that floods a
    /// pipe cannot block and a failed test can show what it printed.
    pub fn bounded(&self, args: &[&str], secs: u64) -> Bounded {
        let out_path = self.dir.join("bounded.out");
        let err_path = self.dir.join("bounded.err");
        let out = File::create(&out_path).expect("the output file");
        let err = File::create(&err_path).expect("the error file");
        let mut cmd = self.command(args);
        cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        let mut child = spawn_group(&mut cmd);
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut code = None;
        let mut wait_error = false;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    code = Some(status.code().unwrap_or(-1));
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    wait_error = true;
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let timed_out = code.is_none() && !wait_error;
        if code.is_none() {
            // The child and everything it started: a `cli:` brain is a
            // grandchild, and killing only the direct child would leave it
            // running and spending money.
            kill_group(&mut child);
        }
        let bounded = Bounded {
            code,
            stdout: std::fs::read_to_string(&out_path).unwrap_or_default(),
            stderr: std::fs::read_to_string(&err_path).unwrap_or_default(),
            timed_out,
            wait_error,
        };
        println!("$ rushd {} (bounded)", args.join(" "));
        for line in bounded.stdout.lines() {
            println!("  {}", line);
        }
        for line in bounded.stderr.lines() {
            println!("  ! {}", line);
        }
        bounded
    }

    /// Run a command that must finish, and give it a deadline.  A real
    /// provider can be slow; a hung one must not hang the suite.
    pub fn bounded_ok(&self, args: &[&str], secs: u64) -> String {
        let out = self.bounded(args, secs);
        assert!(
            !out.timed_out,
            "rushd {:?} did not finish in {}s:\n{}{}",
            args, secs, out.stdout, out.stderr
        );
        assert!(
            !out.wait_error,
            "rushd {:?} could not be waited for:\n{}{}",
            args, out.stdout, out.stderr
        );
        assert_eq!(
            out.code,
            Some(0),
            "rushd {:?} failed ({}):\n{}{}",
            args,
            out.code.unwrap_or(-1),
            out.stdout,
            out.stderr
        );
        out.stdout
    }

    /// The same as `bounded`, with extra environment.  Only the child sees
    /// it: the live gate needs `RUSHD_EVAL_LIVE=1`, and the parent process
    /// must not carry it.
    pub fn bounded_with(&self, args: &[&str], extra: &[(&str, &str)], secs: u64) -> Bounded {
        let out_path = self.dir.join("bounded.out");
        let err_path = self.dir.join("bounded.err");
        let out = File::create(&out_path).expect("the output file");
        let err = File::create(&err_path).expect("the error file");
        let mut cmd = self.command_with(args, extra, false);
        cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        let mut child = spawn_group(&mut cmd);
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut code = None;
        let mut wait_error = false;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    code = Some(status.code().unwrap_or(-1));
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    wait_error = true;
                    break;
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let timed_out = code.is_none() && !wait_error;
        if code.is_none() {
            kill_group(&mut child);
        }
        let bounded = Bounded {
            code,
            stdout: std::fs::read_to_string(&out_path).unwrap_or_default(),
            stderr: std::fs::read_to_string(&err_path).unwrap_or_default(),
            timed_out,
            wait_error,
        };
        println!("$ rushd {} (bounded)", args.join(" "));
        for line in bounded.stdout.lines() {
            println!("  {}", line);
        }
        for line in bounded.stderr.lines() {
            println!("  ! {}", line);
        }
        bounded
    }

    /// The same, with extra environment, for a command that must succeed.
    pub fn bounded_ok_with(
        &self,
        args: &[&str],
        extra: &[(&str, &str)],
        secs: u64,
    ) -> String {
        let out = self.bounded_with(args, extra, secs);
        assert!(
            !out.timed_out,
            "rushd {:?} did not finish in {}s:\n{}{}",
            args, secs, out.stdout, out.stderr
        );
        assert!(
            !out.wait_error,
            "rushd {:?} could not be waited for:\n{}{}",
            args, out.stdout, out.stderr
        );
        assert_eq!(
            out.code,
            Some(0),
            "rushd {:?} failed ({}):\n{}{}",
            args,
            out.code.unwrap_or(-1),
            out.stdout,
            out.stderr
        );
        out.stdout
    }

    /// Start the daemon.  Its output goes to a file in the scratch home.
    pub fn serve(&self, extra: &[&str]) -> Daemon {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let log = self.dir.join(format!("daemon-{n}.log"));
        let out = File::create(&log).expect("the daemon log");
        let err = out.try_clone().expect("the daemon log");
        let mut args: Vec<&str> = vec!["serve"];
        args.extend_from_slice(extra);
        let mut cmd = self.command(&args);
        cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        let child = spawn_group(&mut cmd);
        Daemon { child, log }
    }

    pub fn conn(&self) -> Connection {
        Connection::open(self.dir.join("rushd.db")).expect("the store opens")
    }

    /// Count the rows a user can inspect in the store.  A broken query is a
    /// broken test, never a zero: an expected-zero assertion must not be able
    /// to pass because the SQL was wrong.
    pub fn count(&self, sql: &str) -> i64 {
        match self.conn().query_row(sql, [], |r| r.get(0)) {
            Ok(v) => v,
            Err(e) => panic!("the count query failed ({}): {}", e, sql),
        }
    }

    /// Read one value out of the store.  No row means an empty value; any
    /// other failure is a broken query and must say so.
    pub fn text(&self, sql: &str) -> String {
        match self.conn().query_row(sql, [], |r| r.get(0)) {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => String::new(),
            Err(e) => panic!("the query failed ({}): {}", e, sql),
        }
    }

    /// Put a raw value in a kv row — the way a corrupt row looks on disk.
    pub fn kv_set_raw(&self, key: &str, raw: &str) {
        self.conn()
            .execute(
                "INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=?2",
                rusqlite::params![key, raw],
            )
            .expect("the row is written");
    }

    pub fn kv_del(&self, key: &str) {
        self.conn()
            .execute("DELETE FROM kv WHERE k=?1", [key])
            .expect("the row is deleted");
    }

    /// Count the rows with one key.  The key is a path, so it is bound, not
    /// pasted into the SQL.
    pub fn kv_count(&self, key: &str) -> i64 {
        self.conn()
            .query_row("SELECT COUNT(*) FROM kv WHERE k=?1", [key], |r| r.get(0))
            .expect("the count query")
    }

    fn show(&self, args: &[&str], out: &Output) {
        println!("$ rushd {}", args.join(" "));
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            println!("  {}", line);
        }
        for line in String::from_utf8_lossy(&out.stderr).lines() {
            println!("  ! {}", line);
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The result of a command that was given a deadline.
pub struct Bounded {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// The command could not be waited for: neither an answer nor a timeout.
    pub wait_error: bool,
}

/// Spawn the child.  It stays in the test's process group, so a harness
/// that kills the group takes the daemon with it.
fn spawn_group(cmd: &mut Command) -> Child {
    cmd.spawn().expect("rushd runs")
}

/// Kill the child and everything it started.  A brain adapter may start a
/// grandchild — a `cli:` harness, a `curl` — and killing only the direct
/// child would leave it running and spending money.
fn kill_group(child: &mut Child) {
    let pid = child.id().to_string();
    // The grandchildren first, then the child, then whatever it left.
    let _ = Command::new("pkill")
        .arg("-KILL")
        .arg("-P")
        .arg(&pid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
    let _ = Command::new("pkill")
        .arg("-KILL")
        .arg("-P")
        .arg(&pid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// A running daemon.  Dropping it kills the daemon.
pub struct Daemon {
    child: Child,
    log: PathBuf,
}

impl Daemon {
    /// `SIGKILL`: the crash a user really gets.
    pub fn kill(&mut self) {
        kill_group(&mut self.child);
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The door, open.
pub struct Door {
    pub daemon: Daemon,
    pub addr: String,
    pub token: String,
}

impl Door {
    /// Start the daemon with the door open and wait until it answers.  A
    /// port can be taken between choosing it and binding it, so a failure is
    /// retried with another port before the test gives up.
    pub fn open(home: &Home) -> Door {
        for attempt in 0..3 {
            let addr = format!("127.0.0.1:{}", free_port());
            let mut daemon = home.serve(&["--http", &addr]);
            let opened = wait_until(Duration::from_secs(30), || {
                if let Ok(Some(_)) = daemon.child.try_wait() {
                    return false; // it died: the port was probably taken
                }
                try_http(&addr, "GET", "/health", &[], None)
                    .map(|r| r.code == 200)
                    .unwrap_or(false)
            });
            if opened {
                let token = std::fs::read_to_string(home.dir.join("token"))
                    .expect("the daemon writes the token file")
                    .trim()
                    .to_string();
                return Door {
                    daemon,
                    addr,
                    token,
                };
            }
            println!("door: attempt {} did not open:\n{}", attempt, daemon.log());
            daemon.kill();
        }
        panic!("the door never opened");
    }

    pub fn get(&self, path: &str) -> Reply {
        http(&self.addr, "GET", path, &[], None)
    }

    pub fn get_auth(&self, path: &str) -> Reply {
        http(
            &self.addr,
            "GET",
            path,
            &[("x-rushd-token", &self.token)],
            None,
        )
    }

    pub fn post(&self, path: &str, body: &str) -> Reply {
        http(
            &self.addr,
            "POST",
            path,
            &[
                ("x-rushd-token", &self.token),
                ("content-type", "application/json"),
            ],
            Some(body),
        )
    }
}

/// An HTTP reply, read with a hand-written client: the product has no HTTP
/// dependency, and neither may its tests.
pub struct Reply {
    pub code: u16,
    pub body: String,
}

pub fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("a free port");
    l.local_addr().expect("the port").port()
}

pub fn http(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Reply {
    try_http(addr, method, path, headers, body).expect("the door answers")
}

pub fn try_http(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Option<Reply> {
    let mut stream = TcpStream::connect(addr).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .ok()?;
    let mut request = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        method, path, addr
    );
    for (name, value) in headers {
        request.push_str(&format!("{}: {}\r\n", name, value));
    }
    if let Some(b) = body {
        request.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    request.push_str("\r\n");
    if let Some(b) = body {
        request.push_str(b);
    }
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    Some(Reply {
        code,
        body: body.to_string(),
    })
}

/// Poll with a deadline.  Never a fixed sleep that hopes: every wait in these
/// suites ends when the thing it waits for happens, or when the deadline says
/// the test is broken.
pub fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ---------------------------------------------------------------- deadlines

/// A local command: init, config, doctor, status.  These do not talk to a
/// provider, so they are quick; the deadline only catches a wedged process.
pub const LOCAL_DEADLINE: u64 = 60;
/// One provider call.
pub const PROBE_DEADLINE: u64 = 240;
/// A work chain: one assessment plus up to eight worker turns.
pub const WORK_DEADLINE: u64 = 600;
/// A scenario: the whole story.
pub const SCENARIO_DEADLINE: u64 = 900;

/// The marker.  A fixed constant the model is asked to carry: the assertions
/// read the marker, never the prose around it.
pub const MARKER: &str = "rushd-marker-7f3a";

/// The provider this run talks to.  `RUSHD_E2E_BRAIN` wins; then `RUSHD_BRAIN`;
/// otherwise the documented default.
///
/// The mock is refused wherever it is named, and so is a `cli:` harness: a
/// harness is an arbitrary command, which is the mock by another name.  A
/// custom endpoint is refused too: a local server that answers like a
/// provider proves nothing about the provider.
pub fn brain_spec() -> String {
    let named = std::env::var("RUSHD_E2E_BRAIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("RUSHD_BRAIN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "nvidia".to_string());
    let spec = named.trim().to_string();
    assert_ne!(
        spec, "mock",
        "the whole-product journey refuses the mock brain: point RUSHD_E2E_BRAIN at a real provider"
    );
    assert!(
        !spec.starts_with("cli:"),
        "the whole-product journey refuses a cli: harness ({}): it can be any scripted \
         command, which is the mock by another name",
        spec
    );
    assert!(
        !spec.contains('@'),
        "the whole-product journey refuses a custom endpoint ({}): a local server that \
         answers like a provider proves nothing about the provider",
        spec
    );
    spec
}

/// A scratch home on the real provider, wired the way an operator wires it:
/// the store holds the brain, and the turn budget is bounded so one run
/// cannot cost more than it should.
pub fn real_home(tag: &str) -> Home {
    let spec = brain_spec();
    let home = Home::new_real(tag, &spec);
    home.bounded_ok(&["init"], LOCAL_DEADLINE);
    home.bounded_ok(&["brain", "set", &spec], LOCAL_DEADLINE);
    home.bounded_ok(&["config", "MAX_TURNS", "8"], LOCAL_DEADLINE);
    home
}

/// The ticket the command named.  The CLI prints the short id.
pub fn ticket_of(out: &str) -> String {
    out.lines()
        .find_map(|line| {
            let line = line.trim();
            line.strip_prefix("ticket ")
                .or_else(|| line.strip_prefix("continuing ticket "))
        })
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// The full ticket id for a short one the command printed.  The store's ids
/// are `tkt_<hash>`, so the short id is the tail.  A full id is returned
/// unchanged.
pub fn full_ticket(id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    if id.starts_with("tkt_") {
        return id.to_string();
    }
    format!("tkt_{}", id)
}

/// The ticket id the trigger command printed: `ticket=Some("tkt_…")`.
pub fn triggered_ticket(out: &str) -> String {
    let marker = "ticket=Some(\"";
    match out.find(marker) {
        Some(start) => {
            let rest = &out[start + marker.len()..];
            let end = rest.find('"').unwrap_or(rest.len());
            rest[..end].to_string()
        }
        None => String::new(),
    }
}

/// The door's JSON body.
pub fn json_body(reply: &Reply) -> serde_json::Value {
    serde_json::from_str(&reply.body).unwrap_or_else(|e| {
        panic!("the door must answer JSON ({}): {}", e, reply.body)
    })
}

/// A number in the door's JSON body: `door_number(&reply, &["tickets", "open"])`.
pub fn door_number(reply: &Reply, path: &[&str]) -> i64 {
    let mut value = json_body(reply);
    for key in path {
        value = value
            .get(*key)
            .unwrap_or_else(|| panic!("the door's answer has no {}: {}", key, reply.body))
            .clone();
    }
    value
        .as_i64()
        .unwrap_or_else(|| panic!("the door's answer is not a number: {}", reply.body))
}

/// The number in a `status` line: "tickets:   1 open / 0 ended" → 1.
pub fn status_number(status: &str, label: &str) -> i64 {
    status
        .lines()
        .find_map(|line| line.trim().strip_prefix(label))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(-1)
}

/// The tickets `rushd tickets` listed.  The command prints the **short** id,
/// the stage, the state and the title, one line per open ticket.
pub fn listed_tickets(out: &str) -> Vec<String> {
    out.lines()
        .filter(|line| !line.trim().is_empty())
        .filter(|line| line.trim() != "no open tickets")
        .filter_map(|line| line.split_whitespace().next().map(|id| id.to_string()))
        .collect()
}

/// The gate's verdict.  `rushd eval` prints the mark, the name and the
/// detail: "ok   live        brain nvidia reported ready".  The mark and the
/// name are separate words, so the verdict is read by the word, not by a
/// literal that a space in the wrong place would break.
pub fn gate_verdict<'a>(out: &'a str, name: &str) -> Option<&'a str> {
    out.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let mark = words.next()?;
        let gate = words.next()?;
        if gate == name && (mark == "ok" || mark == "FAIL" || mark == "skip") {
            Some(mark)
        } else {
            None
        }
    })
}

/// Did the gate pass?
pub fn gate_ok(out: &str, name: &str) -> bool {
    gate_verdict(out, name) == Some("ok")
}

/// Was the gate skipped?  A skip is not a pass.
pub fn gate_skipped(out: &str, name: &str) -> bool {
    gate_verdict(out, name) == Some("skip")
}

/// The lines the product delivered to its channel: the timestamp, the reply
/// id, the purpose, the channel, the ticket and the text — one line, tab
/// separated.
pub fn deliveries(home: &Home) -> Vec<Vec<String>> {
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    outbox
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.split('\t').map(|f| f.to_string()).collect())
        .collect()
}

/// The result deliveries for one ticket.
pub fn results_for(home: &Home, ticket: &str) -> Vec<Vec<String>> {
    deliveries(home)
        .into_iter()
        .filter(|fields| fields.len() >= 5 && fields[2] == "result" && fields[4] == ticket)
        .collect()
}

/// The replies for one ticket, by purpose.
pub fn replies_for(home: &Home, ticket: &str) -> Vec<(String, String)> {
    deliveries(home)
        .into_iter()
        .filter(|fields| fields.len() >= 6 && fields[4] == ticket)
        .map(|fields| (fields[2].clone(), fields[5].clone()))
        .collect()
}

/// The tools the model actually called, in order.  The transcript is the
/// evidence for the classification: a failure says whether the model made the
/// call and the product did the wrong thing with it.
pub fn tool_calls(home: &Home) -> Vec<String> {
    let conn = home.conn();
    let Ok(mut stmt) = conn.prepare("SELECT content FROM message WHERE role='assistant' ORDER BY id")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    let mut calls = Vec::new();
    for row in rows.flatten() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&row) {
            if let Some(tool) = value.get("tool").and_then(|t| t.as_str()) {
                calls.push(tool.to_string());
            }
        }
    }
    calls
}

/// The transcript, for a failure message.
pub fn transcript(home: &Home) -> String {
    let conn = home.conn();
    let Ok(mut stmt) = conn.prepare("SELECT role || ': ' || content FROM message ORDER BY id") else {
        return "  (the messages cannot be read)\n".to_string();
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return "  (the messages cannot be read)\n".to_string();
    };
    let mut out = String::new();
    for row in rows.flatten() {
        out.push_str("  ");
        out.push_str(&row);
        out.push('\n');
    }
    out
}

/// The verdict for a failed scenario.  Two are automatic; the third is the
/// one a person assigns: if the model made the call the scenario asked for
/// and the product's surface is still wrong, the assertion may be asking for
/// something the product never promised.
pub fn classify(home: &Home, expected_tool: &str) -> &'static str {
    let calls = tool_calls(home);
    if calls.iter().any(|tool| tool == expected_tool) {
        "product bug"
    } else if calls.is_empty() {
        "test bug: no worker turn was recorded"
    } else {
        "model did not comply"
    }
}

/// The work root's ticket directories.
pub fn work_dirs(home: &Home) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(home.dir.join("work")) else {
        return found;
    };
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            found.push(entry.path());
        }
    }
    found.sort();
    found
}

/// The files the model wrote in the work root, by name.
pub fn written(home: &Home, name: &str) -> Vec<PathBuf> {
    work_dirs(home)
        .iter()
        .map(|dir| dir.join(name))
        .filter(|path| path.is_file())
        .collect()
}

/// Print what the scenario cost: the worker steps and the elapsed time, and
/// enforce the scenario bound.  The bound is checked after the fact (a test
/// cannot kill itself); the runner's watchdog is the hard cap.
/// The worker steps are the assistant rows in the transcript — the steps the
/// product recorded.  Failed and killed calls leave no row, and the assessor
/// writes no row at all, so the total is an estimate, not a measurement.
pub fn report_scenario(home: &Home, name: &str, started: Instant) {
    let elapsed = started.elapsed();
    let steps = home.count("SELECT COUNT(*) FROM message WHERE role='assistant'");
    println!(
        "scenario {}: {} worker step(s), {}ms",
        name,
        steps,
        elapsed.as_millis()
    );
    assert!(
        elapsed < Duration::from_secs(SCENARIO_DEADLINE),
        "the scenario {} ran for {:?}, past its {}s bound",
        name,
        elapsed,
        SCENARIO_DEADLINE
    );
}

/// A tiny HTTP server on loopback.  The product's `http` tool and
/// `poll --url` need something to answer; the test owns the answer, so the
/// fetched content is fixed data and not the model's wording.
pub struct Stub {
    addr: String,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Stub {
    pub fn start(body: &str) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the stub binds");
        let addr = listener.local_addr().expect("the stub address").to_string();
        let body = body.to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("the stub is nonblocking");
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf);
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Stub {
            addr,
            stop,
            handle: Some(handle),
        }
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn url(&self) -> String {
        format!("http://{}/feed", self.addr)
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

