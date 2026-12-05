//! The real-brain journey: the product as an end user drives it, with a real
//! model and no mock anywhere.
//!
//! The mock suite (`tests/e2e_user_journey.rs`) proves the **system**.  This
//! suite proves the **wiring to a model**: that the same binary, the same
//! command line, the same door and the same daemon answer when a real
//! provider stands behind the brain adapter.
//!
//! It is opt-in: every scenario is `#[ignore]`, because it needs a provider,
//! it costs money and it is not deterministic.  Run it with
//!
//! ```sh
//! scripts/e2e-real.sh
//! ```
//!
//! The rules, on top of the shared harness:
//!
//! - **no mock anywhere.** The brain spec must not be `mock`, the store must
//!   hold the real spec, and the scripted steps are removed from the
//!   environment — a real run cannot degrade into a scripted one;
//! - **only the product's own surface.** The command line, the door, the
//!   daemon.  No library calls, no internals, no writing rows by hand;
//! - **assertions are about the system**, never about the model's wording.
//!   What the model says changes; what the product does with it must not;
//! - **the cost is bounded.** `MAX_TURNS 8`, one work chain per scenario, and
//!   a deadline on every wait.

mod support;
use std::time::Duration;
use support::*;

/// The provider this run talks to.  `RUSHD_E2E_BRAIN` wins; then `RUSHD_BRAIN`
/// when it is not the mock; otherwise the documented default.
fn brain_spec() -> String {
    let spec = std::env::var("RUSHD_E2E_BRAIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("RUSHD_BRAIN")
                .ok()
                .filter(|s| !s.trim().is_empty() && s.trim() != "mock")
        })
        .unwrap_or_else(|| "nvidia".to_string());
    assert_ne!(
        spec.trim(),
        "mock",
        "the real-brain journey refuses the mock brain: point RUSHD_E2E_BRAIN at a real provider"
    );
    spec
}

/// A scratch home wired to a real provider, the way a user wires it: the
/// brain is set in the store, and the turn budget is bounded so one run
/// cannot cost more than it should.
///
/// The budget is 8 turns.  A careful worker needs five to do the honest
/// thing — look, write, read back, then call `finish` — and the model's
/// first instinct may be a tool the operator disabled.  Four turns cut the
/// worker off before `finish` and turned correct behaviour into a failure;
/// eight leaves margin while still capping the cost.
fn real_home(tag: &str) -> (Home, String) {
    let spec = brain_spec();
    let home = Home::new_real(tag, &spec);
    home.ok(&["init"]);
    home.ok(&["brain", "set", &spec]);
    home.ok(&["config", "MAX_TURNS", "8"]);
    (home, spec)
}

/// The brain the product will actually use must be the real one.
fn assert_real_brain(home: &Home, spec: &str) {
    let stored = home.text("SELECT v FROM kv WHERE k='brain'");
    assert!(
        stored.contains(spec),
        "the store must hold the real brain ({}): {}",
        spec,
        stored
    );
    assert!(
        !stored.contains("mock"),
        "the store must not hold the mock brain: {}",
        stored
    );
    let shown = home.ok(&["brain"]);
    assert!(
        !shown.contains("mock"),
        "the product must not be on the mock brain: {}",
        shown
    );
}

/// The report the model produced, and what it said.
fn report(home: &Home) -> (String, String) {
    let kind = home.text("SELECT kind FROM report ORDER BY rowid LIMIT 1");
    let text = home.text("SELECT text FROM report ORDER BY rowid LIMIT 1");
    (kind, text)
}

/// The model's turns, as the store recorded them.  A failed real run must
/// show what the model did, not only that it did not finish.
fn turns(home: &Home) -> String {
    let conn = home.conn();
    let Ok(mut stmt) = conn.prepare("SELECT role || ': ' || content FROM message ORDER BY id")
    else {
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

/// How many model turns the work cost.  The provider call is the only thing
/// in a real run that costs money, so the run must say how many it used.
fn calls(home: &Home) -> i64 {
    home.text("SELECT CAST(COALESCE(SUM(turns),0) AS TEXT) FROM session")
        .parse()
        .unwrap_or(0)
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_brain_answers_a_step() {
    let (home, spec) = real_home("real-step");
    assert_real_brain(&home, &spec);

    let out = home.ok(&["brain", "test"]);
    assert!(out.contains("brain: "), "brain test:\n{}", out);
    assert!(
        !out.contains("brain: mock"),
        "the real journey must not use the mock brain:\n{}",
        out
    );

    // The answer must be a step the product can act on: the tool on its own
    // line, the arguments as one JSON object.
    let tool = out
        .lines()
        .find_map(|line| line.trim().strip_prefix("tool:"))
        .unwrap_or("")
        .trim()
        .to_string();
    assert!(!tool.is_empty(), "the model must name a tool:\n{}", out);
    assert!(
        !tool.contains("mock"),
        "the tool must not be the mock's:\n{}",
        out
    );
    assert_eq!(
        tool, "finish",
        "the model must follow the contract `brain test` asks for:\n{}",
        out
    );

    let args = out
        .lines()
        .find_map(|line| line.trim().strip_prefix("args:"))
        .unwrap_or_else(|| panic!("the step must carry its arguments:\n{}", out));
    let args: serde_json::Value = serde_json::from_str(args.trim())
        .unwrap_or_else(|e| panic!("the arguments must be one JSON object ({}): {}", e, args));

    // The words must be the model's, not the fallback the mock answers with.
    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        !text.is_empty(),
        "the model must answer with words:\n{}",
        out
    );
    assert_ne!(
        text, "mock: nothing left",
        "the model must answer, not the fallback:\n{}",
        out
    );
    println!("the provider answered: {}", text);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_request_is_answered_end_to_end() {
    let (home, spec) = real_home("real-ask");
    assert_real_brain(&home, &spec);

    let out = home.ok(&[
        "ask",
        "reply with one short sentence about what a kernel loop does, then finish with kind=ready",
    ]);
    assert!(out.contains("ticket "), "ask:\n{}", out);

    // The model produced a report, and it is the kind the request asked for.
    let (kind, said) = report(&home);
    assert!(!kind.is_empty(), "the real brain must report:\n{}", out);
    assert_eq!(
        kind, "ready",
        "a finished request must be reported ready:\n{}\nmodel said: {}",
        out, said
    );

    // The user got an answer, and it is the model's own words.
    let reply = home.text("SELECT text FROM reply WHERE purpose='result' ORDER BY rowid LIMIT 1");
    assert!(!reply.is_empty(), "the user must get an answer:\n{}", out);
    assert_ne!(
        reply, "mock: nothing left",
        "the answer must come from the model:\n{}",
        out
    );
    assert_ne!(
        reply, "did the thing",
        "the answer must not be the mock suite's answer:\n{}",
        out
    );
    println!("the model said: {}", reply);
    println!("the worker used {} model turn(s)", calls(&home));

    // And it was delivered.
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    assert!(
        outbox.contains(&reply),
        "the answer must be delivered:\n{}",
        outbox
    );

    // The system is healthy after the real work.
    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed"),
        "the doctor must be green after a real run:\n{}",
        doctor
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM effect WHERE state='failed'"),
        0,
        "no effect may fail in a real run"
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_door_answers_a_real_request() {
    let (home, spec) = real_home("real-door");
    assert_real_brain(&home, &spec);
    let door = Door::open(&home);

    let accepted = door.post(
        "/trigger",
        "{\"text\":\"rushd reply with one short sentence, then finish with kind=ready\"}",
    );
    assert_eq!(accepted.code, 200, "trigger: {}", accepted.body);
    assert!(
        accepted.body.contains("\"ticket\":\"tkt_"),
        "the door must hand back the ticket: {}",
        accepted.body
    );

    // The daemon does the work in its pass, with the real brain behind it.
    assert!(
        wait_until(Duration::from_secs(240), || {
            home.count("SELECT COUNT(*) FROM report") >= 1
        }),
        "the daemon must run the work with the real brain:\n{}",
        door.daemon.log()
    );
    let (kind, said) = report(&home);
    assert_eq!(
        kind, "ready",
        "the work must be reported ready:\nmodel said: {}",
        said
    );

    // The reply reaches the channel.
    assert!(
        wait_until(Duration::from_secs(120), || {
            !std::fs::read_to_string(home.dir.join("outbox.log"))
                .unwrap_or_default()
                .trim()
                .is_empty()
        }),
        "the reply must be delivered:\n{}",
        door.daemon.log()
    );
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    println!("the door delivered:\n{}", outbox);
    println!("the worker used {} model turn(s)", calls(&home));

    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed"),
        "the doctor must be green after a real run:\n{}",
        doctor
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_uses_its_tools() {
    let (home, spec) = real_home("real-tools");
    assert_real_brain(&home, &spec);

    let out = home.ok(&[
        "ask",
        "write a file named hello.txt in your working directory containing the word hello, then finish with kind=ready",
    ]);

    // The model was given a directory and a write tool; it must have used it.
    let dir = home.text("SELECT dir FROM ticket ORDER BY rowid LIMIT 1");
    assert!(
        !dir.is_empty(),
        "the ticket must have a working directory:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );
    let file = std::path::Path::new(&dir).join("hello.txt");
    assert!(
        file.exists(),
        "the model must have written the file with its own tool ({}):\n{}\nmodel turns:\n{}",
        dir,
        out,
        turns(&home)
    );
    let body = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        body.to_lowercase().contains("hello"),
        "the file must hold what was asked:\n{}\nmodel turns:\n{}",
        body,
        turns(&home)
    );

    let (kind, said) = report(&home);
    assert_eq!(
        kind,
        "ready",
        "the work must be reported ready:\nmodel said: {}\nmodel turns:\n{}",
        said,
        turns(&home)
    );
    println!("the worker used {} model turn(s)", calls(&home));
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_store_is_healthy_after_real_work() {
    let (home, spec) = real_home("real-health");
    assert_real_brain(&home, &spec);

    home.ok(&[
        "ask",
        "say hello in one short sentence, then finish with kind=ready",
    ]);
    println!("the worker used {} model turn(s)", calls(&home));

    let doctor = home.ok(&["doctor", "--strict"]);
    assert!(
        doctor.contains("0 failed") && doctor.contains("0 warnings"),
        "the doctor must be green after a real run:\n{}",
        doctor
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM problem WHERE cleared=0"),
        0,
        "a real run must leave no open problem"
    );
    assert_eq!(
        home.count("SELECT COUNT(*) FROM effect WHERE state='failed'"),
        0,
        "no effect may fail in a real run"
    );
    assert!(
        home.count("SELECT COUNT(*) FROM memory WHERE text LIKE 'ticket % reported %'") >= 1,
        "the kernel must have noted the ticket in the memory"
    );

    // The operator's own loop still works after real work.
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
}
