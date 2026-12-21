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

mod support;
use std::time::Duration;
use support::*;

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
    assert_eq!(home.kv_count(&key), 1, "the poll must leave an offset row");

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
    for route in ["/status", "/tickets", "/memory"] {
        let open = door.get(route);
        assert_eq!(
            open.code, 401,
            "{} without a token must be refused: {}",
            route, open.body
        );
    }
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
    // One copy, not two: the reply is sent once.
    let copies = outbox
        .lines()
        .filter(|line| line.split('\t').nth(2) == Some("result"))
        .count();
    assert_eq!(
        copies, 1,
        "the reply must be delivered exactly once:\n{}",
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
fn completed_work_survives_a_daemon_kill() {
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

    let cases: [(&[&str], &str); 8] = [
        (&["note"], "note needs text"),
        (&["recall"], "recall needs a pattern"),
        (&["ask"], "ask needs text"),
        (&["poll"], "poll needs"),
        (&["not-a-command"], "unknown command"),
        (&["note", "hello", "--bogus"], "unknown option"),
        (&["note", "hello", "--scope"], "needs a value"),
        (&["doctor", "--strict=false"], "unknown option"),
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

#[test]
fn a_followup_continues_the_open_ticket() {
    let home = Home::new("followup");
    home.ok(&["init"]);
    let first = home.ok(&["ask", "make a health endpoint"]);
    assert!(first.contains("ticket "), "ask:\n{}", first);

    // The person adds a detail while the ticket is still open.
    let second = home.ok(&["ask", "also add a /ready route"]);
    assert!(
        second.contains("continuing ticket"),
        "the follow-up must say which ticket continues:\n{}",
        second
    );
    assert!(
        second.contains("[result]"),
        "the follow-up must run the work:\n{}",
        second
    );
}

#[test]
fn a_trigger_says_where_the_work_is_queued() {
    let home = Home::new("work-hint");
    home.ok(&["init"]);

    // No daemon is running: the operator must be told the work is waiting.
    let waiting = home.ok(&["trigger", "make a health endpoint"]);
    assert!(
        waiting.contains("no daemon is running"),
        "the trigger must say where the work is queued:\n{}",
        waiting
    );

    // With a daemon running, the trigger says who will do the work.
    let door = Door::open(&home);
    let running = home.ok(&["trigger", "also add a /ready route"]);
    assert!(
        running.contains("will run it"),
        "the trigger must say who runs the work:\n{}",
        running
    );
    drop(door);
}

#[test]
fn the_assessors_decision_is_visible_in_the_status() {
    let home = Home::new("decided");
    home.ok(&["init"]);

    // An inferred trigger needs the assessor.  No explicit request is made
    // here: an explicit `ask` writes its own accept decision and would hide
    // whether the assessor's row is the one on screen.
    home.ok(&[
        "trigger",
        "maybe we should add a dark mode",
        "--source",
        "mail",
    ]);
    let door = Door::open(&home);
    let decided = wait_until(Duration::from_secs(30), || {
        home.count("SELECT COUNT(*) FROM decision") > 0
    });
    assert!(decided, "the assessor must decide:\n{}", door.daemon.log());
    drop(door);

    let status = home.ok(&["status"]);
    assert!(
        status.contains("decisions:"),
        "the status must show the decisions:\n{}",
        status
    );
    assert!(
        status
            .lines()
            .any(|l| l.trim_start().starts_with("accept ")),
        "the assessor's decision must be visible:\n{}",
        status
    );
}

#[test]
fn the_work_root_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new("work-root");
    home.ok(&["init"]);
    let mode = std::fs::metadata(home.dir.join("work"))
        .expect("the work root")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o700,
        "the work root must be owner-only, not {:o}",
        mode
    );
}

#[test]
fn a_stopped_ticket_is_visible_in_the_status() {
    let home = Home::new("outcome");
    home.ok(&["init"]);
    home.ok(&["ask", "make a health endpoint"]);

    // The person withdraws the mandate.
    home.ok(&["ask", "rushd stop"]);

    let status = home.ok(&["status"]);
    // A line of its own: the home path in the status contains the tag, so a
    // bare `contains("stopped")` would pass without any outcome line.
    assert!(
        status
            .lines()
            .any(|l| l.trim_start().starts_with("stopped")),
        "the status must show the outcome:\n{}",
        status
    );
}

#[test]
fn a_quiet_worker_is_named_and_the_fault_stays() {
    let home = Home::new("quiet");
    home.ok(&["init"]);
    home.ok(&["config", "STUCK_SECS", "5"]);
    let door = Door::open(&home);

    // A ticket with work on it.
    let trigger = door.post("/trigger", "{\"text\":\"rushd do the thing\"}");
    assert_eq!(trigger.code, 200, "trigger: {}", trigger.body);
    assert!(
        wait_until(Duration::from_secs(60), || {
            home.count("SELECT COUNT(*) FROM ticket") >= 1
        }),
        "the ticket must exist:\n{}",
        door.daemon.log()
    );
    let ticket: String = home
        .conn()
        .query_row("SELECT id FROM ticket LIMIT 1", [], |r| r.get(0))
        .expect("a ticket");

    // A worker that went quiet: the assignment is old and its pid is dead.
    // No model is that slow, so the harness writes the row.
    home.conn()
        .execute(
            "INSERT INTO assignment(id,ticket,state,pid,started_at)
             VALUES('asg_quiet',?1,'running',1,
                    strftime('%Y-%m-%dT%H:%M:%SZ','now','-120 seconds'))",
            rusqlite::params![&ticket],
        )
        .expect("the quiet assignment is written");

    // The watchdog names it.  The status line is the witness: the home path
    // carries the tag, so a bare `contains("stuck")` would pass without any
    // fault line.
    let named = wait_until(Duration::from_secs(60), || {
        home.ok(&["status"])
            .lines()
            .any(|l| l.trim_start().starts_with("stuck "))
    });
    assert!(
        named,
        "the watchdog must report the quiet worker:\n{}",
        door.daemon.log()
    );

    // The fault stays: the watchdog's own report ends the assignment, and
    // that is not the end of the fault.  The ticket is still open, so the
    // operator must keep seeing it.
    std::thread::sleep(Duration::from_secs(8));
    let status = home.ok(&["status"]);
    assert!(
        status.lines().any(|l| l.trim_start().starts_with("stuck ")),
        "the fault must survive the watchdog's own report:\n{}",
        status
    );

    // The release gate is red while the fault stands.
    let doctor = home.run(&["doctor", "--strict"]);
    assert!(
        !doctor.status.success(),
        "an open fault must hold the gate red:\n{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        String::from_utf8_lossy(&doctor.stderr)
    );
}
