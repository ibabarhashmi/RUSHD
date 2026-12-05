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
use std::sync::atomic::{AtomicU32, Ordering};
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

    /// The command a user would type, with the environment that makes it
    /// deterministic: the scratch home, a fixed scope, and the chosen brain.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(&self.cwd)
            .env("RUSHD_HOME", &self.dir)
            .env("RUSHD_SCOPE", SCOPE)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
            }
        }
        // The token in the environment would change the door: the tests read
        // the token the daemon wrote.
        c.env_remove("RUSHD_TOKEN");
        c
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
