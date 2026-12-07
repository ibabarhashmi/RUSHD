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
//!   hold the real spec, the scripted steps are removed from the environment,
//!   and the hidden overrides — `RUSHD_BRAIN_CMD` and the provider base URLs
//!   — are removed too, so nothing can answer instead of the provider;
//! - **only the product's own surface.** The command line, the door, the
//!   daemon, the files the product writes.  The assertions read what the
//!   product prints; the store is read only to explain a failure;
//! - **assertions are about the system**, never about the model's wording.
//!   What the model says changes; what the product does with it must not;
//! - **the cost and the time are bounded.** `MAX_TURNS 8`, a deadline on
//!   every command, a deadline on every wait.

mod support;
use std::time::Duration;
use support::*;

/// A local command: init, config, doctor, status.  These do not talk to a
/// provider, so they are quick; the deadline only catches a wedged process.
const LOCAL_DEADLINE: u64 = 60;
/// One provider call.
const PROBE_DEADLINE: u64 = 240;
/// A work chain: one assessment plus up to eight worker turns.
const ASK_DEADLINE: u64 = 600;
/// The daemon's pass: the same work, through the door.
const DOOR_DEADLINE: u64 = 600;

/// The provider this run talks to.  `RUSHD_E2E_BRAIN` wins; then `RUSHD_BRAIN`;
/// otherwise the documented default.
///
/// The mock is refused wherever it is named — a silent fall-through to a real
/// provider would spend money without being asked, and a silent fall-through
/// to the mock would prove nothing.
fn brain_spec() -> String {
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
        "the real-brain journey refuses the mock brain: point RUSHD_E2E_BRAIN at a real provider"
    );
    assert!(
        !spec.contains('@'),
        "the real-brain journey refuses a custom endpoint ({}): a local server that \
         answers like a provider proves nothing about the provider",
        spec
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
    home.bounded_ok(&["init"], LOCAL_DEADLINE);
    home.bounded_ok(&["brain", "set", &spec], LOCAL_DEADLINE);
    home.bounded_ok(&["config", "MAX_TURNS", "8"], LOCAL_DEADLINE);
    (home, spec)
}

/// The product must be on the real brain, and the budget must be the bound
/// the suite claims.  Both facts are read from the product's own output.
fn assert_real_brain(home: &Home, spec: &str) {
    let shown = home.bounded_ok(&["brain"], LOCAL_DEADLINE);
    assert_eq!(
        shown.trim(),
        spec,
        "the product must use the real brain:\n{}",
        shown
    );
    let config = home.bounded_ok(&["config"], LOCAL_DEADLINE);
    let budget = config
        .lines()
        .find_map(|line| line.trim().strip_prefix("max_turns:"))
        .unwrap_or("")
        .trim()
        .to_string();
    assert_eq!(
        budget, "8",
        "the turn budget must be the bound the suite claims:\n{}",
        config
    );
}

/// The lines the product delivered to its channel: the reply id, the purpose,
/// the channel, the ticket and the text — one line, tab separated.
fn deliveries(home: &Home) -> Vec<Vec<String>> {
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    outbox
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.split('\t').map(|f| f.to_string()).collect())
        .collect()
}

/// The result deliveries for one ticket.
fn results_for(home: &Home, ticket: &str) -> Vec<Vec<String>> {
    deliveries(home)
        .into_iter()
        .filter(|fields| fields.len() >= 5 && fields[2] == "result" && fields[4] == ticket)
        .collect()
}

/// The files the model wrote in the work root, by name.
fn written(home: &Home, name: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let work = home.dir.join("work");
    let Ok(entries) = std::fs::read_dir(&work) else {
        return found;
    };
    for ticket in entries.flatten() {
        let dir = ticket.path();
        let file = dir.join(name);
        if file.is_file() {
            found.push(file);
        }
    }
    found
}

/// The store's own record of what the model did.  This is for a failure
/// message only: the assertions never depend on it.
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

/// How many worker turns the work cost.  The provider call is the only thing
/// in a real run that costs money, so the transcript says how many it used.
/// This is a diagnostic, not an assertion.
fn turns_used(home: &Home) -> i64 {
    home.text("SELECT CAST(COALESCE(SUM(turns),0) AS TEXT) FROM session")
        .parse()
        .unwrap_or(0)
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_brain_answers_a_step() {
    let (home, spec) = real_home("real-step");
    assert_real_brain(&home, &spec);

    let out = home.bounded_ok(&["brain", "test"], PROBE_DEADLINE);

    // The adapter that answered, by name: the provider, not the mock.
    let name = out
        .lines()
        .find_map(|line| line.trim().strip_prefix("brain:"))
        .unwrap_or("")
        .trim()
        .to_string();
    assert!(!name.is_empty(), "brain test:\n{}", out);
    assert!(
        !name.starts_with("mock"),
        "the real journey must not use the mock brain:\n{}",
        out
    );
    let kind = spec.split(':').next().unwrap_or(&spec);
    assert!(
        name.starts_with(kind),
        "the answer must come from the provider ({}), not from {}:\n{}",
        kind,
        name,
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
    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        !text.is_empty(),
        "the model must answer with words:\n{}",
        out
    );
    println!("the provider answered: {}", text);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_request_is_answered_end_to_end() {
    let (home, spec) = real_home("real-ask");
    assert_real_brain(&home, &spec);

    let out = home.bounded_ok(
        &[
            "ask",
            "reply with one short sentence about what a kernel loop does, then finish with kind=ready",
        ],
        ASK_DEADLINE,
    );
    assert!(out.contains("ticket "), "ask:\n{}", out);
    // The product's own words for the outcome: a ready report answers with a
    // result, anything else asks for attention.
    assert!(
        out.contains("[result]"),
        "the work must end ready:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );
    assert!(
        out.contains("stage: person/review"),
        "the ticket must wait for the person:\n{}",
        out
    );

    // The system is healthy after the real work.
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(
        doctor.contains("0 failed") && doctor.contains("0 warnings"),
        "the doctor must be green after a real run:\n{}",
        doctor
    );
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("problems:  none"),
        "a real run must leave no open problem:\n{}",
        status
    );
    assert!(
        status.contains("0 failed"),
        "no effect may fail in a real run:\n{}",
        status
    );
    println!("the model said: {}", out);
    println!("the worker used {} model turn(s)", turns_used(&home));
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
    let body: serde_json::Value =
        serde_json::from_str(&accepted.body).unwrap_or_else(|e| panic!("trigger: {}", e));
    let ticket = body.get("ticket").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        ticket.starts_with("tkt_"),
        "the door must hand back the ticket: {}",
        accepted.body
    );

    // The daemon does the work in its pass, with the real brain behind it,
    // and delivers the answer to the channel.
    let delivered = wait_until(Duration::from_secs(DOOR_DEADLINE), || {
        !results_for(&home, ticket).is_empty()
    });
    assert!(
        delivered,
        "the daemon must deliver the answer:\n{}\ndaemon:\n{}",
        deliveries(&home)
            .iter()
            .map(|f| f.join("\t"))
            .collect::<Vec<_>>()
            .join("\n"),
        door.daemon.log()
    );

    // Exactly one answer for that ticket: the reply is sent once.
    let results = results_for(&home, ticket);
    assert_eq!(
        results.len(),
        1,
        "the answer must be delivered once:\n{}",
        deliveries(&home)
            .iter()
            .map(|f| f.join("\t"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    println!(
        "the door delivered:\n{}",
        results[0]
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\t")
    );

    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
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

    let out = home.bounded_ok(
        &[
            "ask",
            "write a file named hello.txt in your working directory containing the word hello, then finish with kind=ready",
        ],
        ASK_DEADLINE,
    );

    // The model was given a directory and a write tool; it must have used it.
    // The file is the effect; what it says inside is the model's business.
    let files = written(&home, "hello.txt");
    assert_eq!(
        files.len(),
        1,
        "the model must have written exactly one file with its own tool:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );
    let body = std::fs::read_to_string(&files[0]).unwrap_or_default();
    assert!(
        !body.trim().is_empty(),
        "the file must not be empty:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );
    println!(
        "the model wrote {} ({} bytes)",
        files[0].display(),
        body.trim().len()
    );
    println!("the worker used {} model turn(s)", turns_used(&home));

    assert!(
        out.contains("[result]"),
        "the work must end ready:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_store_is_healthy_after_real_work() {
    let (home, spec) = real_home("real-health");
    assert_real_brain(&home, &spec);

    let out = home.bounded_ok(
        &[
            "ask",
            "say hello in one short sentence, then finish with kind=ready",
        ],
        ASK_DEADLINE,
    );
    assert!(
        out.contains("[result]"),
        "the work must succeed:\n{}\nmodel turns:\n{}",
        out,
        turns(&home)
    );

    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(
        doctor.contains("0 failed") && doctor.contains("0 warnings"),
        "the doctor must be green after a real run:\n{}",
        doctor
    );
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("problems:  none"),
        "a real run must leave no open problem:\n{}",
        status
    );
    assert!(
        status.contains("0 failed"),
        "no effect may fail in a real run:\n{}",
        status
    );

    // The kernel noted the ticket — the note is the product's own wording.
    let recall = home.bounded_ok(&["recall", "reported ready"], LOCAL_DEADLINE);
    assert!(
        recall.contains("reported ready"),
        "the kernel must have noted the ticket in the memory:\n{}",
        recall
    );

    // The operator's own loop still works after real work.
    let aar = home.bounded_ok(&["aar"], LOCAL_DEADLINE);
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
