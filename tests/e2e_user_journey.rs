//! End-to-end tests from a user's point of view.
//!
//! Every test here drives the **real binary** (`env!("CARGO_BIN_EXE_rushd")`)
//! the way an operator does: type a command, read what it prints, look at the
//! store.  There are no library shortcuts and no mock of the product — only
//! the mock brain, so a test needs no network, no key and no provider.
//!
//! The rules that keep this suite honest:
//!
//! - one scratch `RUSHD_HOME` per test, so the tests can run in parallel and
//!   none of them can see another one's state;
//! - waits are polls with a deadline, never a fixed sleep that hopes;
//! - assertions are on what the user sees (the printed text, the exit code)
//!   and on the rows the user can inspect in the store;
//! - a daemon is always killed, and a crash is a `SIGKILL`, not a polite ask;
//! - no test may depend on another test.
//!
//! The guide — how to run this, how to add a scenario, what it does not
//! cover — is `docs/004-e2e-testing.md`.

use rusqlite::Connection;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_rushd");
const SCOPE: &str = "project:e2e";

/// One scripted brain step that serves both roles it has to serve: the
/// assessor reads `outcome`, the worker reads `kind` and `text`.  The mock
/// brain is rebuilt from this list for every call, so both roles see the same
/// first step.
const MOCK_STEPS: &str = r#"[{"thought":"the request is clear","tool":"finish","args":{"outcome":"accept","scope":"project:e2e","reason":"a clear request","kind":"ready","text":"did the thing"}}]"#;

static COUNTER: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------- the harness

/// A scratch home: one store, one working directory, one process
/// environment.  Everything a test touches lives under it and dies with it.
struct Home {
    dir: PathBuf,
    cwd: PathBuf,
}

impl Home {
    fn new(tag: &str) -> Home {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("rushd-e2e-{}-{}-{}", std::process::id(), tag, n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch home");
        let cwd = dir.join("cwd");
        std::fs::create_dir_all(&cwd).expect("the scratch working directory");
        Home { dir, cwd }
    }

    /// The command a user would type, with the environment that makes it
    /// deterministic: the scratch home, a fixed scope, and the mock brain.
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(&self.cwd)
            .env("RUSHD_HOME", &self.dir)
            .env("RUSHD_SCOPE", SCOPE)
            .env("RUSHD_BRAIN", "mock")
            .env("RUSHD_MOCK_STEPS", MOCK_STEPS)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A key in the environment would let a test reach the network by
        // accident, and a token in the environment would change the door.
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GEMINI_API_KEY",
            "NVIDIA_API_KEY",
            "RUSHD_TOKEN",
        ] {
            c.env_remove(key);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        let out = self.command(args).output().expect("rushd runs");
        self.show(args, &out);
        out
    }

    /// Run a command that must succeed, and return what it printed.
    fn ok(&self, args: &[&str]) -> String {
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
    fn bounded(&self, args: &[&str], secs: u64) -> Bounded {
        let out_path = self.dir.join("bounded.out");
        let err_path = self.dir.join("bounded.err");
        let out = File::create(&out_path).expect("the output file");
        let err = File::create(&err_path).expect("the error file");
        let mut cmd = self.command(args);
        cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        let mut child = cmd.spawn().expect("rushd runs");
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut code = None;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    code = Some(status.code().unwrap_or(-1));
                    break;
                }
                Ok(None) => {}
                Err(_) => break,
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let timed_out = code.is_none();
        if timed_out {
            let _ = child.kill();
            let _ = child.wait();
        }
        let bounded = Bounded {
            code,
            stdout: std::fs::read_to_string(&out_path).unwrap_or_default(),
            stderr: std::fs::read_to_string(&err_path).unwrap_or_default(),
            timed_out,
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

    /// Start the daemon.  Its output goes to a file in the scratch home.
    fn serve(&self, extra: &[&str]) -> Daemon {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let log = self.dir.join(format!("daemon-{n}.log"));
        let out = File::create(&log).expect("the daemon log");
        let err = out.try_clone().expect("the daemon log");
        let mut args: Vec<&str> = vec!["serve"];
        args.extend_from_slice(extra);
        let mut cmd = self.command(&args);
        let child = cmd
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .expect("the daemon starts");
        Daemon { child, log }
    }

    fn conn(&self) -> Connection {
        Connection::open(self.dir.join("rushd.db")).expect("the store opens")
    }

    /// Count the rows a user can inspect in the store.
    fn count(&self, sql: &str) -> i64 {
        self.conn().query_row(sql, [], |r| r.get(0)).unwrap_or(0)
    }

    /// Put a raw value in a kv row — the way a corrupt row looks on disk.
    fn kv_set_raw(&self, key: &str, raw: &str) {
        self.conn()
            .execute(
                "INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=?2",
                rusqlite::params![key, raw],
            )
            .expect("the row is written");
    }

    fn kv_del(&self, key: &str) {
        self.conn()
            .execute("DELETE FROM kv WHERE k=?1", [key])
            .expect("the row is deleted");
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
struct Bounded {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

/// A running daemon.  Dropping it kills the daemon.
struct Daemon {
    child: Child,
    log: PathBuf,
}

impl Daemon {
    /// `SIGKILL`: the crash a user really gets.
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The door, open.
struct Door {
    daemon: Daemon,
    addr: String,
    token: String,
}

impl Door {
    /// Start the daemon with the door open and wait until it answers.  A
    /// port can be taken between choosing it and binding it, so a failure is
    /// retried with another port before the test gives up.
    fn open(home: &Home) -> Door {
        for attempt in 0..3 {
            let addr = format!("127.0.0.1:{}", free_port());
            let mut daemon = home.serve(&["--http", &addr]);
            let opened = wait_until(Duration::from_secs(20), || {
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

    fn get(&self, path: &str) -> Reply {
        http(&self.addr, "GET", path, &[], None)
    }

    fn get_auth(&self, path: &str) -> Reply {
        http(
            &self.addr,
            "GET",
            path,
            &[("x-rushd-token", &self.token)],
            None,
        )
    }

    fn post(&self, path: &str, body: &str) -> Reply {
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
struct Reply {
    code: u16,
    body: String,
}

fn free_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("a free port");
    l.local_addr().expect("the port").port()
}

fn http(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Reply {
    let mut stream = TcpStream::connect(addr).expect("the door answers");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("a read timeout");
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
    stream
        .write_all(request.as_bytes())
        .expect("the request goes out");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("the reply comes back");
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    Reply {
        code,
        body: body.to_string(),
    }
}

fn try_http(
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

/// Poll with a deadline.  Never a fixed sleep that hopes: every wait in this
/// suite ends when the thing it waits for happens, or when the deadline says
/// the test is broken.
fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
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

// ---------------------------------------------------------------- the journey

#[test]
fn a_first_run_explains_itself() {
    let home = Home::new("first-run");

    let help = home.ok(&["--help"]);
    assert!(
        help.contains("Usage: rushd <command>"),
        "the help must show the usage:\n{}",
        help
    );
    assert!(
        help.contains("ask"),
        "the help must list the commands:\n{}",
        help
    );

    let version = home.ok(&["version"]);
    assert!(
        version.contains("rushd 0.1.0"),
        "the version must be printed:\n{}",
        version
    );

    let init = home.ok(&["init"]);
    assert!(init.contains("rushd home:"), "init:\n{}", init);
    assert!(init.contains("store:"), "init:\n{}", init);
    assert!(init.contains("work:"), "init:\n{}", init);
    assert!(
        init.contains("Next: rushd ask"),
        "init must say what to do next:\n{}",
        init
    );
    assert!(
        home.dir.join("rushd.db").exists(),
        "init must create the store"
    );
    assert!(
        home.dir.join("work").is_dir(),
        "init must create the work root"
    );

    let status = home.ok(&["status"]);
    assert!(status.contains("triggers:  0"), "status:\n{}", status);
    assert!(
        status.contains("tickets:   0 open / 0 ended"),
        "status:\n{}",
        status
    );
    assert!(status.contains("problems:  none"), "status:\n{}", status);
}

#[test]
fn the_brain_and_the_settings_can_be_configured() {
    let home = Home::new("configure");
    home.ok(&["init"]);

    assert!(
        home.ok(&["brain", "set", "mock"]).contains("brain = mock"),
        "the brain must be settable"
    );
    assert!(
        home.ok(&["brain"]).contains("mock"),
        "the brain must be readable back"
    );
    assert!(
        home.ok(&["config", "RETENTION_DAYS", "7"])
            .contains("RETENTION_DAYS = 7"),
        "a setting must be settable"
    );

    let config = home.ok(&["config"]);
    assert!(
        config.contains("retention_days: 7"),
        "the setting must be readable back:\n{}",
        config
    );
    for key in ["max_turns:", "pass_secs:", "policy_allow:", "home:"] {
        assert!(
            config.contains(key),
            "config must show {}:\n{}",
            key,
            config
        );
    }

    let test = home.ok(&["brain", "test"]);
    assert!(
        test.contains("brain: mock"),
        "the brain must answer when tested:\n{}",
        test
    );
}

#[test]
fn a_note_is_remembered_and_can_be_found_again() {
    let home = Home::new("memory");
    home.ok(&["init"]);

    let noted = home.ok(&["note", "the launch is on friday"]);
    assert!(
        noted.contains("noted #"),
        "the note must be numbered:\n{}",
        noted
    );
    assert!(
        noted.contains("in project:e2e"),
        "the note must be scoped:\n{}",
        noted
    );

    let wake = home.ok(&["wake"]);
    assert!(
        wake.contains("the launch is on friday"),
        "the note must be in the wake-up:\n{}",
        wake
    );
    assert!(
        wake.contains("You are awake."),
        "the wake-up must say so:\n{}",
        wake
    );

    let recall = home.ok(&["recall", "launch"]);
    assert!(
        recall.contains("the launch is on friday"),
        "the note must be findable:\n{}",
        recall
    );

    let none = home.ok(&["recall", "nothing-matches-this"]);
    assert!(none.contains("No match."), "recall:\n{}", none);
}

#[test]
fn a_request_becomes_a_ticket_with_a_reply() {
    let home = Home::new("ask");
    home.ok(&["init"]);

    let ask = home.ok(&["ask", "make a health endpoint"]);
    assert!(ask.contains("ticket "), "ask:\n{}", ask);
    assert!(
        ask.contains("[result] did the thing"),
        "the request must be answered:\n{}",
        ask
    );
    assert!(
        ask.contains("stage: person/review"),
        "a finished ticket waits for the person:\n{}",
        ask
    );

    let tickets = home.ok(&["tickets"]);
    assert!(
        tickets.contains("person/review"),
        "the open ticket must be listed:\n{}",
        tickets
    );

    let status = home.ok(&["status"]);
    assert!(
        status.contains("tickets:   1 open / 0 ended"),
        "status:\n{}",
        status
    );
    assert!(status.contains("reports:   1"), "status:\n{}", status);
    assert!(
        status.contains("problems:  none"),
        "a finished request leaves no problem:\n{}",
        status
    );
}

#[test]
fn the_doctor_is_green_on_a_healthy_store() {
    let home = Home::new("doctor");
    home.ok(&["init"]);
    home.ok(&["ask", "make a health endpoint"]);

    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(doctor.contains("I12"), "doctor:\n{}", doctor);
    assert!(
        doctor.contains("0 failed") && doctor.contains("0 warnings"),
        "a healthy store must pass the strict doctor:\n{}",
        doctor
    );
}

#[test]
fn a_corrupt_pid_row_fails_the_doctor_and_stops_the_daemon() {
    let home = Home::new("corrupt-pid");
    home.ok(&["init"]);

    // A daemon owns the store: it writes the pid row.
    let mut daemon = home.serve(&[]);
    assert!(
        wait_until(Duration::from_secs(20), || {
            home.count("SELECT COUNT(*) FROM kv WHERE k='instance.pid'") == 1
        }),
        "the daemon must claim the store:\n{}",
        daemon.log()
    );
    daemon.kill();

    // The row is corrupt: it reads as neither absent nor a process id.
    home.kv_set_raw("instance.pid", "{oops");

    let doctor = home.run(&["doctor", "--strict"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(
        !doctor.status.success(),
        "the doctor must fail on a corrupt pid row:\n{}",
        said
    );
    assert!(
        said.contains("instance.pid is unreadable"),
        "the doctor must name the row:\n{}",
        said
    );

    // And the daemon must refuse to start on it.
    let serve = home.bounded(&["serve"], 20);
    assert!(
        !serve.timed_out,
        "the daemon must exit, not run beside a corrupt claim:\n{}",
        serve.stderr
    );
    assert_ne!(
        serve.code,
        Some(0),
        "the daemon must fail:\n{}",
        serve.stderr
    );
    assert!(
        serve.stderr.contains("instance.pid"),
        "the daemon must name the row:\n{}",
        serve.stderr
    );

    // The operator repairs the row the doctor named.
    home.kv_del("instance.pid");
    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed"),
        "the doctor must be green after the repair:\n{}",
        doctor
    );
}

#[test]
fn a_corrupt_offset_row_fails_the_doctor_and_stops_the_poll() {
    let home = Home::new("corrupt-offset");
    home.ok(&["init"]);

    let feed = home.dir.join("feed.txt");
    std::fs::write(&feed, "rushd do the thing\n").expect("the feed file");

    let poll = home.ok(&["poll", "--file", feed.to_str().unwrap()]);
    assert!(
        poll.contains("1 trigger(s)"),
        "the file must be read once:\n{}",
        poll
    );

    let key = format!("source.{}.offset", feed.display());
    assert_eq!(
        home.count(&format!("SELECT COUNT(*) FROM kv WHERE k='{}'", key)),
        1,
        "the poll must leave an offset row"
    );

    // The offset is corrupt: the poll cannot tell where it stopped.
    home.kv_set_raw(&key, "{oops");

    let doctor = home.run(&["doctor", "--strict"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(
        !doctor.status.success(),
        "the doctor must fail on a corrupt offset row:\n{}",
        said
    );
    assert!(
        said.contains("offset rows are unreadable"),
        "the doctor must name the rows:\n{}",
        said
    );

    // The poll must stop, not restart the file and replay the work.
    let poll = home.run(&["poll", "--file", feed.to_str().unwrap()]);
    assert!(
        !poll.status.success(),
        "a corrupt offset must stop the poll"
    );
    assert!(
        String::from_utf8_lossy(&poll.stderr).contains("offset"),
        "the poll must name the row:\n{}",
        String::from_utf8_lossy(&poll.stderr)
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM trigger"),
        1,
        "the broken poll must not start new work"
    );

    home.kv_del(&key);
    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed"),
        "the doctor must be green after the repair:\n{}",
        doctor
    );
}

#[test]
fn the_same_file_is_not_read_twice() {
    let home = Home::new("dedupe");
    home.ok(&["init"]);

    let feed = home.dir.join("feed.txt");
    std::fs::write(&feed, "rushd do the thing\n").expect("the feed file");
    let path = feed.to_str().unwrap();

    let first = home.ok(&["poll", "--file", path]);
    assert!(first.contains("1 trigger(s)"), "poll:\n{}", first);

    let second = home.ok(&["poll", "--file", path]);
    assert!(
        second.contains("0 trigger(s)"),
        "the same bytes must not become work twice:\n{}",
        second
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM trigger"),
        1,
        "the second poll must add no trigger"
    );
}

#[test]
fn a_second_daemon_refuses_to_start() {
    let home = Home::new("one-writer");
    home.ok(&["init"]);

    let daemon = home.serve(&[]);
    assert!(
        wait_until(Duration::from_secs(20), || {
            home.count("SELECT COUNT(*) FROM kv WHERE k='instance.pid'") == 1
        }),
        "the first daemon must claim the store:\n{}",
        daemon.log()
    );

    let second = home.bounded(&["serve"], 20);
    assert!(
        !second.timed_out,
        "the second daemon must exit, not run beside the first:\n{}",
        second.stderr
    );
    assert_ne!(
        second.code,
        Some(0),
        "the second daemon must fail:\n{}",
        second.stderr
    );
    assert!(
        second.stderr.contains("one store, one writer"),
        "the second daemon must say why:\n{}",
        second.stderr
    );
}

#[test]
fn the_http_door_answers_a_user() {
    let home = Home::new("door");
    home.ok(&["init"]);
    let door = Door::open(&home);

    // The health check is the only public door.
    let health = door.get("/health");
    assert_eq!(health.code, 200, "health: {}", health.body);
    assert!(
        health.body.contains("\"ok\":true"),
        "health: {}",
        health.body
    );
    assert!(
        health.body.contains("\"version\":\"0.1.0\""),
        "health: {}",
        health.body
    );

    // Everything else needs the token.
    let status = door.get("/status");
    assert_eq!(status.code, 401, "status without a token: {}", status.body);

    let wrong = http(
        &door.addr,
        "GET",
        "/status",
        &[("x-rushd-token", "not-the-token")],
        None,
    );
    assert_eq!(wrong.code, 401, "status with a wrong token: {}", wrong.body);

    let status = door.get_auth("/status");
    assert_eq!(status.code, 200, "status: {}", status.body);
    assert!(
        status.body.contains("\"tickets\""),
        "status: {}",
        status.body
    );

    let bearer = http(
        &door.addr,
        "GET",
        "/status",
        &[("Authorization", &format!("Bearer {}", door.token))],
        None,
    );
    assert_eq!(bearer.code, 200, "bearer token: {}", bearer.body);

    let tickets = door.get_auth("/tickets");
    assert_eq!(tickets.code, 200, "tickets: {}", tickets.body);
    assert!(
        tickets.body.contains("\"tickets\""),
        "tickets: {}",
        tickets.body
    );

    let memory = door.get_auth("/memory");
    assert_eq!(memory.code, 200, "memory: {}", memory.body);
    assert!(memory.body.contains("\"text\""), "memory: {}", memory.body);

    let root = door.get_auth("/");
    assert_eq!(root.code, 200, "root: {}", root.body);
    assert!(root.body.contains("GET /health"), "root: {}", root.body);

    // The wrong way round is refused, with the code that says so.
    let missing = door.get_auth("/nope");
    assert_eq!(missing.code, 404, "an unknown route: {}", missing.body);

    let wrong_method = http(
        &door.addr,
        "POST",
        "/health",
        &[("x-rushd-token", &door.token)],
        Some(""),
    );
    assert_eq!(
        wrong_method.code, 405,
        "the wrong method: {}",
        wrong_method.body
    );

    let wrong_type = http(
        &door.addr,
        "POST",
        "/trigger",
        &[
            ("x-rushd-token", &door.token),
            ("content-type", "text/plain"),
        ],
        Some("{\"text\":\"rushd do it\"}"),
    );
    assert_eq!(wrong_type.code, 415, "a non-json body: {}", wrong_type.body);

    let smuggle = door.post("/trigger", "{\"text\":\"rushd do it\",\"source\":\"cli\"}");
    assert_eq!(smuggle.code, 400, "a body with a source: {}", smuggle.body);

    let empty = door.post("/trigger", "{\"text\":\"\"}");
    assert_eq!(empty.code, 400, "an empty text: {}", empty.body);

    let cross_site = http(
        &door.addr,
        "POST",
        "/trigger",
        &[
            ("x-rushd-token", &door.token),
            ("content-type", "application/json"),
            ("Origin", "http://evil.example"),
        ],
        Some("{\"text\":\"rushd do it\"}"),
    );
    assert_eq!(
        cross_site.code, 403,
        "a cross-site request: {}",
        cross_site.body
    );
}

#[test]
fn an_http_request_becomes_a_ticket_a_report_and_a_reply() {
    let home = Home::new("http-work");
    home.ok(&["init"]);
    let door = Door::open(&home);

    let accepted = door.post("/trigger", "{\"text\":\"rushd add a health endpoint\"}");
    assert_eq!(accepted.code, 200, "trigger: {}", accepted.body);
    assert!(
        accepted.body.contains("\"ok\":true"),
        "trigger: {}",
        accepted.body
    );
    assert!(
        accepted.body.contains("\"ticket\":\"tkt_"),
        "the door must hand back the ticket: {}",
        accepted.body
    );

    // The daemon does the work in its pass, and delivers the reply in the
    // next one.
    assert!(
        wait_until(Duration::from_secs(60), || {
            home.count("SELECT COUNT(*) FROM report") >= 1
                && std::fs::read_to_string(home.dir.join("outbox.log"))
                    .unwrap_or_default()
                    .contains("did the thing")
        }),
        "the daemon must run the work and deliver the reply:\n{}",
        door.daemon.log()
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM reply WHERE purpose='result'"),
        1,
        "the work must be answered once"
    );

    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    assert!(
        outbox.contains("did the thing"),
        "the reply must be delivered:\n{}",
        outbox
    );

    let tickets = door.get_auth("/tickets");
    assert_eq!(tickets.code, 200, "tickets: {}", tickets.body);
    assert!(
        tickets.body.contains("add a health endpoint"),
        "the ticket must be visible through the door: {}",
        tickets.body
    );
}

#[test]
fn work_survives_a_crash() {
    let home = Home::new("crash");
    home.ok(&["init"]);
    let mut door = Door::open(&home);

    let accepted = door.post("/trigger", "{\"text\":\"rushd add a health endpoint\"}");
    assert_eq!(accepted.code, 200, "trigger: {}", accepted.body);
    assert!(
        wait_until(Duration::from_secs(60), || {
            home.count("SELECT COUNT(*) FROM report") >= 1
                && home.count("SELECT COUNT(*) FROM reply") >= 1
        }),
        "the work must finish before the crash:\n{}",
        door.daemon.log()
    );

    let tickets = home.count("SELECT COUNT(*) FROM ticket");
    let reports = home.count("SELECT COUNT(*) FROM report");
    let replies = home.count("SELECT COUNT(*) FROM reply");
    let reply_id: String = home
        .conn()
        .query_row("SELECT id FROM reply LIMIT 1", [], |r| r.get(0))
        .expect("a reply");

    // The host dies.  No polite goodbye, no chance to clean up.
    door.daemon.kill();

    // The operator starts the daemon again.
    let door = Door::open(&home);
    assert!(
        !door.daemon.log().contains("refuses to start"),
        "the daemon must take over a dead instance:\n{}",
        door.daemon.log()
    );

    assert_eq!(
        home.count("SELECT COUNT(*) FROM ticket"),
        tickets,
        "the ticket must survive the crash"
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM report"),
        reports,
        "the report must survive the crash"
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM reply"),
        replies,
        "the reply must survive the crash"
    );

    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    let copies = outbox
        .lines()
        .filter(|line| line.split('\t').nth(1) == Some(reply_id.as_str()))
        .count();
    assert_eq!(copies, 1, "the reply must be delivered once:\n{}", outbox);

    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed"),
        "the store must be healthy after the crash:\n{}",
        doctor
    );
}

#[test]
fn the_aar_and_the_handoff_write_what_the_operator_needs() {
    let home = Home::new("operator");
    home.ok(&["init"]);
    home.ok(&["ask", "make a health endpoint"]);

    let aar = home.ok(&["aar"]);
    assert!(
        aar.contains("After Action Review"),
        "the aar must answer the four questions:\n{}",
        aar
    );
    assert!(
        home.cwd.join("AAR.md").exists(),
        "the aar must write its report"
    );
    assert!(
        home.cwd.join("LESSONS.md").exists(),
        "the aar must write its lessons"
    );

    let handoff = home.ok(&["handoff"]);
    assert!(
        handoff.contains("handoff: wrote"),
        "the handoff must say where it wrote:\n{}",
        handoff
    );
    assert!(
        home.cwd.join("HANDOFF.md").exists(),
        "the handoff must write the file"
    );

    let check = home.ok(&["handoff", "--check"]);
    assert!(
        check.contains("handoff: fresh"),
        "a handoff just written must be fresh:\n{}",
        check
    );
}

#[test]
fn the_cli_refuses_bad_input() {
    let home = Home::new("bad-input");
    home.ok(&["init"]);

    let cases: [(&[&str], &str); 5] = [
        (&["note"], "note needs text"),
        (&["recall"], "recall needs a pattern"),
        (&["ask"], "ask needs text"),
        (&["poll"], "poll needs"),
        (&["not-a-command"], "unknown command"),
    ];
    for (args, expected) in cases {
        let out = home.run(args);
        assert!(
            !out.status.success(),
            "rushd {:?} must fail, not guess",
            args
        );
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            said.contains(expected),
            "rushd {:?} must say {:?}:\n{}",
            args,
            expected,
            said
        );
    }
}
