//! The whole-product journey: every surface the product exposes, walked the
//! way an operator walks it, with a real brain and no mock in the layer.
//!
//! The mock suite (`tests/e2e_user_journey.rs`) proves the **system**.  The
//! quick real suite (`tests/e2e_real_brain.rs`) proves the **wiring to a
//! model** for a few paths.  This suite proves the **whole product**: every
//! command, every door route, the daemon, all four loops, the security
//! boundaries and the operator loop — with the real brain behind them.
//!
//! It is opt-in: every scenario is `#[ignore]`, because it needs a provider,
//! it costs money and it is not deterministic.  Run it with
//!
//! ```sh
//! scripts/e2e-whole.sh
//! ```
//!
//! The rules (spec §7):
//!
//! - **no mock in this layer.** The brain spec must not be `mock`, the
//!   scripted steps are removed from the environment, and so are
//!   `RUSHD_BRAIN_CMD` and the provider base URLs;
//! - **only the product's own surface.** The command line, the HTTP door, the
//!   daemon, the files the product writes.  The store is read only for the
//!   worker transcript and the assignment heartbeat;
//! - **assertions are about the system**, never about the model's wording.
//!   Where model output is inspected, it is inspected through the marker;
//! - **the cost and the time are bounded.** `MAX_TURNS 8`, a deadline on
//!   every command, a deadline on every wait;
//! - **no in-scenario retries.** Every failure is classified: product bug,
//!   model did not comply, or test bug.

mod support;

use std::time::Instant;

use support::*;

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_run_starts_on_the_real_brain() {
    let started = Instant::now();
    let spec = brain_spec();
    let home = Home::new_real("whole-1", &spec);

    // init: the store and the work root, and the paths the operator needs.
    let init = home.bounded_ok(&["init"], LOCAL_DEADLINE);
    assert!(init.contains("rushd home:"), "init:\n{}", init);
    assert!(init.contains("store:"), "init:\n{}", init);
    assert!(init.contains("work:"), "init:\n{}", init);
    assert!(
        home.dir.join("rushd.db").is_file(),
        "init must create the store"
    );
    assert!(
        home.dir.join("work").is_dir(),
        "init must create the work root"
    );

    // brain set: the spec round-trips, and it is the provider's.
    let set = home.bounded_ok(&["brain", "set", &spec], LOCAL_DEADLINE);
    assert!(set.contains(&spec), "brain set:\n{}", set);
    let shown = home.bounded_ok(&["brain"], LOCAL_DEADLINE);
    assert_eq!(shown.trim(), spec, "brain:\n{}", shown);
    assert!(
        !shown.trim().starts_with("mock"),
        "the journey must not run on the mock brain:\n{}",
        shown
    );

    // brain test: the provider answers with a step the product can act on.
    let probe = home.bounded_ok(&["brain", "test"], PROBE_DEADLINE);
    let kind = spec.split(':').next().unwrap_or(&spec);
    assert!(
        probe.contains(&format!("brain: {}", kind)),
        "brain test must name the provider ({}):\n{}",
        kind,
        probe
    );
    assert!(
        probe.lines().any(|l| l.trim().starts_with("tool:")),
        "brain test must print the tool:\n{}",
        probe
    );

    // config: the turn budget round-trips through the product's own surface.
    let set = home.bounded_ok(&["config", "MAX_TURNS", "8"], LOCAL_DEADLINE);
    assert!(set.contains("MAX_TURNS = 8"), "config:\n{}", set);
    let config = home.bounded_ok(&["config"], LOCAL_DEADLINE);
    assert!(
        config.contains("max_turns:    8"),
        "the turn budget must be the bound the suite claims:\n{}",
        config
    );

    // version and help, with their aliases.
    let version = home.bounded_ok(&["version"], LOCAL_DEADLINE);
    assert!(version.starts_with("rushd "), "version:\n{}", version);
    for alias in ["--version", "-V"] {
        let out = home.bounded_ok(&[alias], LOCAL_DEADLINE);
        assert_eq!(out, version, "{} must print the version:\n{}", alias, out);
    }
    let help = home.bounded_ok(&["help"], LOCAL_DEADLINE);
    assert!(help.contains("Usage: rushd"), "help:\n{}", help);
    for alias in ["--help", "-h"] {
        let out = home.bounded_ok(&[alias], LOCAL_DEADLINE);
        assert_eq!(out, help, "{} must print the usage:\n{}", alias, out);
    }

    // status: the brain is the real one, nothing failed, nothing is wrong.
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains(&format!("brain:     {}", spec)),
        "status:\n{}",
        status
    );
    assert!(status.contains("0 failed"), "status:\n{}", status);
    assert!(status.contains("problems:  none"), "status:\n{}", status);
    report_scenario(&home, "the_run_starts_on_the_real_brain", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_provider_without_a_key_fails_loudly() {
    let started = Instant::now();
    let home = real_home("whole-2");
    let before = home.bounded_ok(&["status"], LOCAL_DEADLINE);

    // The key name is the product's own fact, read from its provider table:
    // a second mapping here could drift from the one the product uses.
    let kind = brain_spec();
    let kind = kind.split(':').next().unwrap_or("nvidia");
    let key_env = rushd::config::provider(kind)
        .map(|p| p.key_env)
        .filter(|k| !k.is_empty());
    let Some(key_env) = key_env else {
        // The provider needs no key: the command must still work with the
        // keys removed.  The scenario proves the key is not what makes the
        // answer, and it says so rather than pretending a key was missing.
        let out = home.run_without_key(&["brain", "test"]);
        assert!(
            out.status.success(),
            "a local provider needs no key:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        report_scenario(&home, "the_provider_without_a_key_fails_loudly", started);
        return;
    };

    // The key is gone: the command must say so, and must not start work.
    let out = home.run_without_key(&["brain", "test"]);
    assert!(
        !out.status.success(),
        "brain test without a key must fail:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        err.contains(key_env),
        "the error must name the missing key ({}):\n{}",
        key_env,
        err
    );

    // The store's own counters did not move: no work was started.
    let after = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert_eq!(
        status_number(&before, "tickets:"),
        status_number(&after, "tickets:"),
        "a failed brain test must not start work:\n{}",
        after
    );
    assert_eq!(
        status_number(&before, "reports:"),
        status_number(&after, "reports:"),
        "a failed brain test must not start work:\n{}",
        after
    );
    report_scenario(&home, "the_provider_without_a_key_fails_loudly", started);
}

/// The block ids the cover names: a summary line starts with `#N-M`.  A raw
/// entry starts with `#N` (no dash) and a pending-compression prompt names a
/// range mid-line, so neither is a block that exists.
fn blocks_in(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for line in text.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        let Some(rest) = first.strip_prefix('#') else {
            continue;
        };
        let cleaned: String = rest
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '-')
            .collect();
        if cleaned.contains('-')
            && cleaned
                .split('-')
                .all(|part| !part.is_empty() && part.parse::<i64>().is_ok())
            && !ids.contains(&cleaned)
        {
            ids.push(cleaned);
        }
    }
    ids
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_kernel_notes_a_real_ticket() {
    let started = Instant::now();
    let home = real_home("whole-3");
    let out = home.bounded_ok(
        &[
            "ask",
            "reply with one short sentence, then finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    assert!(out.contains("[result]"), "ask:\n{}", out);

    // The kernel's own notes, in the product's own words.
    let reported = home.bounded_ok(&["recall", "reported ready"], LOCAL_DEADLINE);
    assert!(
        reported.contains("reported ready"),
        "the kernel must note the report in the memory:\n{}",
        reported
    );
    let accepted = home.bounded_ok(&["recall", "accepted ticket"], LOCAL_DEADLINE);
    assert!(
        accepted.contains("accepted ticket"),
        "the kernel must note the accepted ticket in the memory:\n{}",
        accepted
    );
    report_scenario(&home, "the_kernel_notes_a_real_ticket", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_note_lands_in_scope_memory() {
    let started = Instant::now();
    let home = real_home("whole-4");
    let request = format!(
        "call the note tool once with the text {}, then finish with kind=ready",
        MARKER
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    let ticket = full_ticket(&ticket_of(&out));
    assert!(!ticket.is_empty(), "ask:\n{}", out);
    assert!(
        tool_calls(&home).iter().any(|tool| tool == "note"),
        "the model did not call the note tool ({}):\nask:\n{}\nmodel turns:\n{}",
        classify(&home, "note"),
        out,
        transcript(&home)
    );

    // The note is in the ticket's own scope.
    let in_ticket = home.bounded_ok(
        &["recall", MARKER, "--scope", &format!("ticket:{}", ticket)],
        LOCAL_DEADLINE,
    );
    assert!(
        in_ticket.contains(MARKER),
        "the worker's note must land in the ticket's scope:\n{}",
        in_ticket
    );
    // And nowhere else.
    let elsewhere = home.bounded_ok(&["recall", MARKER], LOCAL_DEADLINE);
    assert!(
        !elsewhere.contains(MARKER),
        "the worker's note must not land in the project scope:\n{}",
        elsewhere
    );
    report_scenario(&home, "the_worker_note_lands_in_scope_memory", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn wake_zoom_and_forget_over_real_memory() {
    let started = Instant::now();
    let home = real_home("whole-5");

    // Two notes are one block at the smallest size, and a wake budget of one
    // line makes the cover name exactly that block (instead of every raw
    // entry).  The cover is what the operator navigates.
    home.bounded_ok(&["config", "WAKE_LINES", "1"], LOCAL_DEADLINE);
    for i in 0..2 {
        home.bounded_ok(
            &["note", &format!("entry {} carries {}", i, MARKER)],
            LOCAL_DEADLINE,
        );
    }
    let raw_cover = home.bounded_ok(&["wake"], LOCAL_DEADLINE);
    assert!(
        raw_cover.contains(MARKER),
        "wake must show the raw entries before compression:\n{}",
        raw_cover
    );

    // nap compresses the one block with the real brain.
    let nap = home.bounded_ok(&["nap"], PROBE_DEADLINE);
    let compressed = nap
        .split_whitespace()
        .nth(1)
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    assert!(compressed >= 1, "nap must compress the block:\n{}", nap);

    // wake shows the cover: the block is now a summary line `#0-1 …`.
    let wake = home.bounded_ok(&["wake"], LOCAL_DEADLINE);
    let blocks = blocks_in(&wake);
    assert_eq!(blocks.len(), 1, "wake must name the block:\n{}", wake);

    // zoom opens the block and prints its two halves (the raw entries).
    let zoom = home.bounded_ok(&["zoom", &blocks[0]], LOCAL_DEADLINE);
    let halves = zoom.lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(halves, 2, "zoom must print the two halves:\n{}", zoom);
    assert!(
        zoom.contains(MARKER),
        "the halves are the raw entries, marker included:\n{}",
        zoom
    );

    // forget drops the summary; the raw log is append-only (I1).
    let forget = home.bounded_ok(&["forget", &blocks[0]], LOCAL_DEADLINE);
    assert!(
        forget.contains("Forgot") && forget.contains("Run: rushd nap"),
        "forget must drop the summary and say what to do next:\n{}",
        forget
    );
    let after = home.bounded_ok(&["wake"], LOCAL_DEADLINE);
    assert!(
        blocks_in(&after).is_empty(),
        "a forgotten summary must leave the cover:\nbefore:\n{}\nafter:\n{}",
        wake,
        after
    );
    let recall = home.bounded_ok(&["recall", MARKER], LOCAL_DEADLINE);
    assert!(
        recall.contains(MARKER),
        "the raw entries must survive the forget (I1):\n{}",
        recall
    );

    // The store is still sane.
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    report_scenario(&home, "wake_zoom_and_forget_over_real_memory", started);
}

/// The assignments that are running right now.  The heartbeat is one of the
/// two store reads this layer is allowed: a kill must land mid-turn.
fn running_assignments(home: &Home) -> i64 {
    home.count("SELECT COUNT(*) FROM assignment WHERE state='running'")
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_followup_continues_the_open_ticket() {
    let started = Instant::now();
    let home = real_home("whole-6");
    let first = home.bounded_ok(
        &[
            "ask",
            &format!("reply with exactly {} and finish with kind=ready", MARKER),
        ],
        WORK_DEADLINE,
    );
    let short = ticket_of(&first);
    assert!(
        !short.is_empty(),
        "the first ask must name a ticket:\n{}",
        first
    );
    let ticket = full_ticket(&short);
    let before = home.bounded_ok(&["status"], LOCAL_DEADLINE);

    // The follow-up arrives on the same thread while the ticket is open.
    let second = home.bounded_ok(
        &[
            "ask",
            &format!(
                "reply with exactly {} and finish with kind=ready",
                MARKER.to_uppercase()
            ),
        ],
        WORK_DEADLINE,
    );
    assert!(
        second.contains("continuing ticket"),
        "the follow-up must say which ticket continues:\n{}\nmodel turns:\n{}",
        second,
        transcript(&home)
    );
    assert!(
        second.contains(&short),
        "the follow-up must name the ticket it continued ({}):\n{}",
        short,
        second
    );

    // The same ticket, not a second one.
    let after = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert_eq!(
        status_number(&before, "tickets:"),
        status_number(&after, "tickets:"),
        "the follow-up must not open a second ticket:\n{}",
        after
    );

    // Each report carries its own marker, so each got its own reply.
    let results = results_for(&home, &ticket);
    assert_eq!(
        results.len(),
        2,
        "each completed report needs its own reply:\n{:?}",
        results
    );
    let texts: Vec<String> = results
        .iter()
        .filter_map(|fields| fields.get(5).cloned())
        .collect();
    assert!(
        texts.iter().any(|t| t.contains(MARKER)),
        "the first report's marker must reach its reply ({}): {:?}",
        classify(&home, "finish"),
        texts
    );
    assert!(
        texts.iter().any(|t| t.contains(&MARKER.to_uppercase())),
        "the second report's marker must reach its reply ({}): {:?}",
        classify(&home, "finish"),
        texts
    );
    report_scenario(&home, "a_followup_continues_the_open_ticket", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn two_tickets_work_in_their_own_directories() {
    let started = Instant::now();
    let home = real_home("whole-7");
    // Two threads: the second ask on the same thread would fan out to the
    // first ticket instead of opening a second one.
    let first = home.bounded_ok(
        &[
            "ask",
            "--thread",
            "ticket-a",
            &format!("write {} in answer.txt and finish with kind=ready", MARKER),
        ],
        WORK_DEADLINE,
    );
    let second = home.bounded_ok(
        &[
            "ask",
            "--thread",
            "ticket-b",
            &format!(
                "write {} in answer.txt and finish with kind=ready",
                MARKER.to_uppercase()
            ),
        ],
        WORK_DEADLINE,
    );
    let one = full_ticket(&ticket_of(&first));
    let two = full_ticket(&ticket_of(&second));
    assert!(
        one != two && !one.is_empty() && !two.is_empty(),
        "two tickets:\n{}\n{}",
        first,
        second
    );

    let dirs = work_dirs(&home);
    assert_eq!(
        dirs.len(),
        2,
        "two tickets, two work directories: {:?}",
        dirs
    );
    let files = written(&home, "answer.txt");
    assert_eq!(files.len(), 2, "one file per ticket: {:?}", files);
    let bodies: Vec<String> = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap_or_default())
        .collect();
    assert!(
        bodies.iter().any(|b| b.contains(MARKER))
            && bodies.iter().any(|b| b.contains(&MARKER.to_uppercase())),
        "each ticket's file holds its own work: {:?}",
        bodies
    );
    for ticket in [&one, &two] {
        assert_eq!(
            results_for(&home, ticket).len(),
            1,
            "one result reply per ticket: {}",
            ticket
        );
    }
    report_scenario(&home, "two_tickets_work_in_their_own_directories", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_can_finish_with_any_report_kind() {
    let started = Instant::now();
    let home = real_home("whole-8");
    // The six kinds the contract names.  The stage is `None` where the
    // contract names none: a dropped ticket ends, and the contract does not
    // promise a stage for it.  A report with no kind is not a report at all
    // (D27): the worker is told and answers again, so it is not a case here.
    let cases: Vec<(&str, Option<&str>)> = vec![
        ("ready", Some("person/review")),
        ("blocked", Some("person/blocked")),
        ("failed", Some("person/blocked")),
        ("waiting", Some("idle")),
        ("progress", Some("working")),
        ("dropped", None),
    ];
    for (n, (kind, stage)) in cases.iter().enumerate() {
        let request = format!("finish with kind={} and a one line text", kind);
        // Each case gets its own thread: a second ask on the same thread
        // would fan out to the first ticket instead of opening a new one,
        // and the scenario would be measuring the wrong thing.
        let thread = format!("kind-{}", n);
        let out = home.bounded_ok(&["ask", "--thread", &thread, &request], WORK_DEADLINE);
        let short = ticket_of(&out);
        let ticket = full_ticket(&short);
        assert!(!ticket.is_empty(), "ask:\n{}", out);
        if let Some(stage) = stage {
            assert!(
                out.contains(&format!("stage: {}", stage)),
                "the report kind {} must give the stage {}:\n{}\nmodel turns:\n{}",
                kind,
                stage,
                out,
                transcript(&home)
            );
        }
        let results = results_for(&home, &ticket);
        let attention = replies_for(&home, &ticket)
            .into_iter()
            .filter(|(purpose, _)| purpose == "attention")
            .count();
        match *kind {
            "ready" => assert_eq!(
                results.len(),
                1,
                "a ready report writes one result:\n{}",
                out
            ),
            "blocked" | "failed" => {
                assert_eq!(
                    attention, 1,
                    "a blocked report asks for attention:\n{}",
                    out
                )
            }
            _ => {
                assert_eq!(results.len(), 0, "this report writes no reply:\n{}", out);
                assert_eq!(attention, 0, "this report writes no reply:\n{}", out);
            }
        }
        // A dropped ticket ends: it is not an open ticket any more.
        if *kind == "dropped" {
            let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
            assert!(
                !listed_tickets(&tickets).contains(&short),
                "a dropped ticket must end:\n{}\ntickets:\n{}",
                out,
                tickets
            );
        }
    }
    report_scenario(&home, "the_worker_can_finish_with_any_report_kind", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_blocked_ticket_waits_for_the_person() {
    let started = Instant::now();
    let home = real_home("whole-9");
    let daemon = home.serve(&[]);
    let out = home.bounded_ok(
        &[
            "ask",
            "finish with kind=blocked and the question: which file should I change?",
        ],
        WORK_DEADLINE,
    );
    let ticket = full_ticket(&ticket_of(&out));
    assert!(
        out.contains("stage: person/answer"),
        "a report with a question must ask the person:\n{}\nmodel turns:\n{}",
        out,
        transcript(&home)
    );

    // The operator answers on the same thread.  The answer must be a thing
    // the worker can do: a name the model cannot invent on its own, and a
    // file it can write.  An answer the model cannot act on proves only that
    // the model is stubborn.
    let answer = home.bounded_ok(
        &[
            "ask",
            "write the word ANSWER into answer.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    // The answer reached a worker: the file it names is on disk.  The file is
    // the product's own effect, not the model's wording.
    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "answer.txt").len() == 1
    });
    assert!(
        worked,
        "the answer must reach the worker ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "write"),
        answer,
        transcript(&home)
    );
    let moved = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        !try_out(&home, &["tickets"]).contains("person/answer")
    });
    assert!(
        moved,
        "the ticket must leave person/answer after the answer:\n{}\ntickets:\n{}",
        answer,
        home.bounded_ok(&["tickets"], LOCAL_DEADLINE)
    );
    assert_eq!(
        results_for(&home, &ticket).len(),
        1,
        "the answered ticket must end with one result:\n{}",
        answer
    );
    drop(daemon);
    report_scenario(&home, "a_blocked_ticket_waits_for_the_person", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_uses_its_file_tools() {
    let started = Instant::now();
    let home = real_home("whole-10");
    let request = format!(
        "in your working directory, call each tool exactly once in this order: \
         write answer.txt containing {}, then edit answer.txt to contain {}-edited, \
         then read answer.txt, then glob the directory, then grep it for answer, \
         then finish with kind=ready. bash is disabled: use only these file tools",
        MARKER, MARKER
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    let calls = tool_calls(&home);
    for tool in ["write", "edit", "read", "glob", "grep"] {
        assert!(
            calls.iter().any(|t| t == tool),
            "the worker must use the {} tool ({}):\n{}\nmodel turns:\n{}",
            tool,
            classify(&home, tool),
            out,
            transcript(&home)
        );
    }
    assert!(
        out.contains("[result]"),
        "the worker must finish inside the turn budget ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "finish"),
        out,
        transcript(&home)
    );
    let files = written(&home, "answer.txt");
    assert_eq!(
        files.len(),
        1,
        "one file:\n{}\nmodel turns:\n{}",
        out,
        transcript(&home)
    );
    let body = std::fs::read_to_string(&files[0]).unwrap_or_default();
    assert!(
        body.contains(&format!("{}-edited", MARKER)),
        "the edited file must hold the edited marker:\n{}",
        body
    );
    report_scenario(&home, "the_worker_uses_its_file_tools", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_uses_its_memory_and_fetch_tools() {
    let started = Instant::now();
    let home = real_home("whole-11");
    // Six tool turns plus the finish, and a malformed answer costs a turn
    // (D27): the budget is twelve, so one bad answer still leaves room.
    home.bounded_ok(&["config", "MAX_TURNS", "12"], LOCAL_DEADLINE);
    // The spill threshold: below it no blob is ever created.  The payload is
    // distinctive, so the file proves the fetch happened: a file full of "x"
    // proves nothing.
    home.bounded_ok(&["config", "SPILL_CHARS", "300"], LOCAL_DEADLINE);
    let payload = format!("{}-fetched-payload", MARKER);
    let stub = Stub::start(&payload.repeat(20));
    home.bounded_ok(&["config", "EGRESS_ALLOW", "127.0.0.1"], LOCAL_DEADLINE);
    let request = format!(
        "call each tool exactly once in this order: http {url}, blob the ref it \
         returned, note the word {} , recall it, write the fetched text into \
         fetched.txt, then finish with kind=ready. Do not re-read the blob. \
         bash is disabled: use only these tools",
        MARKER,
        url = stub.url()
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    let calls = tool_calls(&home);
    for tool in ["note", "recall", "http", "blob", "write"] {
        assert!(
            calls.iter().any(|t| t == tool),
            "the worker must use the {} tool ({}):\n{}\nmodel turns:\n{}",
            tool,
            classify(&home, tool),
            out,
            transcript(&home)
        );
    }
    assert!(
        out.contains("[result]"),
        "the worker must finish inside the turn budget ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "finish"),
        out,
        transcript(&home)
    );
    let files = written(&home, "fetched.txt");
    assert_eq!(
        files.len(),
        1,
        "one file:\n{}\nmodel turns:\n{}",
        out,
        transcript(&home)
    );
    let body = std::fs::read_to_string(&files[0]).unwrap_or_default();
    assert!(
        body.contains(&payload),
        "the file must hold what the stub returned:\n{}",
        body
    );
    report_scenario(&home, "the_worker_uses_its_memory_and_fetch_tools", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_brief_carries_the_real_memory() {
    let started = Instant::now();
    let home = real_home("whole-12");
    home.bounded_ok(&["note", &format!("remember {}", MARKER)], LOCAL_DEADLINE);
    let request = "reply with exactly the marker your memory contains, and nothing else, \
         then finish with kind=ready"
        .to_string();
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    let results = results_for(&home, &full_ticket(&ticket_of(&out)));
    let echoed = results
        .iter()
        .any(|fields| fields.join("\t").contains(MARKER));
    assert!(
        echoed,
        "the next worker must see the memory ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "finish"),
        out,
        transcript(&home)
    );
    report_scenario(&home, "the_worker_brief_carries_the_real_memory", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_ticket_waits_for_a_person_who_does_not_answer() {
    let started = Instant::now();
    let home = real_home("whole-35");
    let out = home.bounded_ok(
        &[
            "ask",
            "finish with kind=blocked and the question: shall I continue?",
        ],
        WORK_DEADLINE,
    );
    let short = ticket_of(&out);
    assert!(!short.is_empty(), "ask:\n{}", out);

    // The operator can see that it is waiting, and for what.
    let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        tickets.contains(&short) && tickets.contains("person/answer"),
        "the waiting ticket must be visible with its stage:\n{}",
        tickets
    );

    // A waiting ticket is not a fault.
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);

    // The aar counts it as a backlog.
    let aar = home.bounded_ok(&["aar"], LOCAL_DEADLINE);
    assert!(aar.contains("After Action Review"), "aar:\n{}", aar);
    report_scenario(
        &home,
        "a_ticket_waits_for_a_person_who_does_not_answer",
        started,
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_followup_during_active_work_reaches_the_next_worker() {
    let started = Instant::now();
    let home = real_home("whole-41");
    let daemon = home.serve(&[]);

    // The first request takes several turns, so the worker is in flight when
    // the follow-up lands.
    let first = home.bounded_ok(
        &[
            "trigger",
            "write a file named first.txt, then read it, then write a file named second.txt, then finish with kind=ready",
        ],
        LOCAL_DEADLINE,
    );
    assert!(first.contains("trigger "), "trigger:\n{}", first);
    // The first trigger opened the ticket; the follow-up feeds it.
    let ticket = triggered_ticket(&first);
    assert!(
        ticket.starts_with("tkt_"),
        "the trigger must name the ticket it opened:\n{}",
        first
    );

    // Wait until the worker is actually running, then send the follow-up.
    let in_flight = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        running_assignments(&home) > 0
    });
    assert!(in_flight, "the daemon must start the work:\n{}", first);
    let follow = format!(
        "also write {} into follow.txt and finish with kind=ready",
        MARKER
    );
    let follow_out = home.bounded_ok(&["trigger", &follow], LOCAL_DEADLINE);
    assert!(follow_out.contains("trigger "), "trigger:\n{}", follow_out);

    // The follow-up must reach a worker: it asks for a file, so the file is
    // the witness.  The follow-up continues the ticket the first trigger
    // opened: the trigger command prints the ticket it opened, not the one it
    // fed.
    let delivered = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        !written(&home, "follow.txt").is_empty()
    });
    assert!(
        delivered,
        "the follow-up must reach the next worker:\n{}\nmodel turns:\n{}",
        follow_out,
        transcript(&home)
    );
    let files = written(&home, "follow.txt");
    let body = std::fs::read_to_string(&files[0]).unwrap_or_default();
    assert!(
        body.contains(MARKER),
        "the file must hold what the follow-up asked for:\n{}\nmodel turns:\n{}",
        body,
        transcript(&home)
    );
    drop(daemon);
    report_scenario(
        &home,
        "a_followup_during_active_work_reaches_the_next_worker",
        started,
    );
}

// ---------------------------------------------------------------- area 4
// The trigger loop and the sources: where work comes from, and where it goes.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_polled_file_line_becomes_real_work() {
    let started = Instant::now();
    let home = real_home("whole-13");
    let daemon = home.serve(&[]);
    let feed = home.dir.join("feed.log");
    let path = feed.to_str().unwrap().to_string();
    // The line addresses the agent, so the gate accepts it without a model
    // in the loop: the work is deterministic, only the worker is real.
    std::fs::write(
        &feed,
        "rushd write the word alpha into feed.txt and finish with kind=ready\n",
    )
    .expect("the feed line");

    let poll = home.bounded_ok(&["poll", "--file", &path], LOCAL_DEADLINE);
    assert!(poll.contains("1 trigger(s)"), "poll:\n{}", poll);

    // The daemon does the work.
    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "feed.txt").len() == 1
    });
    assert!(
        worked,
        "the polled line must become work:\n{}\ndaemon:\n{}",
        poll,
        daemon.log()
    );

    // The offset advanced: the same line is never read twice.
    let again = home.bounded_ok(&["poll", "--file", &path], LOCAL_DEADLINE);
    assert!(
        again.contains("0 trigger(s)"),
        "the offset must advance:\n{}",
        again
    );
    drop(daemon);
    report_scenario(&home, "a_polled_file_line_becomes_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_polled_url_becomes_real_work() {
    let started = Instant::now();
    let home = real_home("whole-14");
    let daemon = home.serve(&[]);
    // The poll runs the same egress check as the worker's http tool.
    home.bounded_ok(&["config", "EGRESS_ALLOW", "127.0.0.1"], LOCAL_DEADLINE);
    let stub = Stub::start(
        r#"[{"text":"rushd write the word beta into url.txt and finish with kind=ready"}]"#,
    );
    let poll = home.bounded_ok(&["poll", "--url", &stub.url()], LOCAL_DEADLINE);
    assert!(poll.contains("1 trigger(s)"), "poll:\n{}", poll);

    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "url.txt").len() == 1
    });
    assert!(
        worked,
        "the polled feed must become work:\n{}\ndaemon:\n{}",
        poll,
        daemon.log()
    );

    // The same content is not polled twice.  The poll still counts the line
    // it read (the dedupe is in the trigger), so the witness is the ticket
    // count: it must not move.
    let before = status_number(&home.bounded_ok(&["status"], LOCAL_DEADLINE), "tickets:");
    let again = home.bounded_ok(&["poll", "--url", &stub.url()], LOCAL_DEADLINE);
    let after = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert_eq!(
        before,
        status_number(&after, "tickets:"),
        "the same feed must not open a second ticket:\n{}\n{}",
        again,
        after
    );
    drop(daemon);
    report_scenario(&home, "a_polled_url_becomes_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_assessor_really_decides() {
    let started = Instant::now();
    let home = real_home("whole-15");
    let door = Door::open(&home);

    // Not addressed to the agent, and not from the cli: the trigger needs a
    // decision, and the decision needs a model.
    let trigger = home.bounded_ok(
        &[
            "trigger",
            "maybe we should add a dark mode",
            "--source",
            "mail",
        ],
        LOCAL_DEADLINE,
    );
    assert!(
        trigger.contains("eval=Some("),
        "an inferred trigger must be queued for assessment:\n{}",
        trigger
    );

    // The daemon assesses it.  The door's status is the surface that says the
    // assessment is done: the eval leaves the queue.
    let assessed = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        let status = door.get_auth("/status");
        // An assessment leaves `queued` when it *starts*, not when it
        // finishes: `evaluate_due` flips queued -> running before the model
        // call, and only `decide()` flips running -> decided.  Both counts
        // must be zero before a decision exists.
        door_number(&status, &["evals", "queued"]) == 0
            && door_number(&status, &["evals", "running"]) == 0
    });
    assert!(
        assessed,
        "the assessment must finish:\n{}\ndaemon:\n{}",
        trigger,
        door.daemon.log()
    );

    // The decision, not a guess: the assessor either accepted or ignored.
    // The status is the product's own surface for it.
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    let outcome = decision_outcome(&status);
    assert!(
        outcome == "accept" || outcome == "ignore",
        "the assessor must decide:\n{}\ndaemon:\n{}",
        status,
        door.daemon.log()
    );

    // The decision and the tickets must agree: an accepted trigger opens one
    // ticket, an ignored one opens none.  A decision with no ticket behind it
    // (or the other way round) is a product bug.
    let tickets = status_number(&status, "tickets:");
    assert_eq!(
        tickets,
        if outcome == "accept" { 1 } else { 0 },
        "the decision must match the tickets:\n{}\ndaemon:\n{}",
        status,
        door.daemon.log()
    );

    // Every ticket that exists has an accept decision behind it (I5).
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    report_scenario(&home, "the_assessor_really_decides", started);
}

/// The assessor's outcome, read from the product's own status: the decisions
/// block names the outcomes and their counts.
fn decision_outcome(status: &str) -> String {
    status
        .lines()
        .skip_while(|line| !line.trim().starts_with("decisions:"))
        .skip(1)
        .find_map(|line| line.split_whitespace().next().map(String::from))
        .unwrap_or_default()
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_trigger_command_creates_real_work() {
    let started = Instant::now();
    let home = real_home("whole-16");
    let daemon = home.serve(&[]);

    let trigger = home.bounded_ok(
        &[
            "trigger",
            "rushd write the word gamma into trigger.txt and finish with kind=ready",
        ],
        LOCAL_DEADLINE,
    );
    assert!(trigger.contains("trigger "), "trigger:\n{}", trigger);
    let ticket = triggered_ticket(&trigger);
    assert!(
        ticket.starts_with("tkt_"),
        "the trigger must name its ticket:\n{}",
        trigger
    );

    // The file is the witness that the work happened: the daemon is
    // asynchronous, and a provider that fails after the write still did the
    // work.
    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "trigger.txt").len() == 1
    });
    assert!(
        worked,
        "the trigger must become work ({}):\n{}\ndaemon:\n{}",
        classify(&home, "write"),
        trigger,
        daemon.log()
    );

    // The reply comes after the report, and the report comes after the work:
    // the daemon is asynchronous, so the delivery is waited for, not assumed.
    let delivered = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        !results_for(&home, &ticket).is_empty()
    });
    if !delivered {
        // The work is done and the reply is not: say which it was, and show
        // the stage the ticket reached.
        let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
        panic!(
            "one result reply ({}):\n{:?}\nstatus:\n{}\ndaemon:\n{}",
            classify(&home, "finish"),
            results_for(&home, &ticket),
            status,
            daemon.log()
        );
    }
    drop(daemon);
    report_scenario(&home, "the_trigger_command_creates_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_rotated_file_stops_the_poll_with_a_clear_error() {
    let started = Instant::now();
    let home = real_home("whole-17");
    let feed = home.dir.join("rotate.log");
    let path = feed.to_str().unwrap().to_string();
    std::fs::write(&feed, "rushd the first line\n").expect("the first line");
    let first = home.bounded_ok(&["poll", "--file", &path], LOCAL_DEADLINE);
    assert!(first.contains("1 trigger(s)"), "poll:\n{}", first);

    // The file is rotated: it is now shorter than the stored offset.
    std::fs::write(&feed, "").expect("the rotated file");
    let out = home.run(&["poll", "--file", &path]);
    assert!(
        !out.status.success(),
        "a rotated file must stop the poll:\n{}",
        first
    );
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains("past the end of"),
        "the poll must name the row:\n{}",
        said
    );
    assert!(
        said.contains("rotated"),
        "the poll must say what happened:\n{}",
        said
    );
    report_scenario(
        &home,
        "a_rotated_file_stops_the_poll_with_a_clear_error",
        started,
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_trigger_says_where_the_work_is_queued() {
    let started = Instant::now();
    let home = real_home("whole-36");

    // No daemon: the operator must be told the work is waiting.
    let waiting = home.bounded_ok(
        &[
            "trigger",
            "rushd write the word delta into queued.txt and finish with kind=ready",
        ],
        LOCAL_DEADLINE,
    );
    assert!(
        waiting.contains("no daemon is running"),
        "the trigger must say the work is waiting for a daemon:\n{}",
        waiting
    );

    // With a daemon: the operator must be told who will do it.  The door
    // answers only after the daemon claimed the store, so it is up.  The
    // text differs from the first trigger: two identical triggers in the
    // same second share one id, and the second would be a duplicate.
    let door = Door::open(&home);
    let running = home.bounded_ok(
        &[
            "trigger",
            "rushd write the word epsilon into queued.txt and finish with kind=ready",
        ],
        LOCAL_DEADLINE,
    );
    assert!(
        running.contains("will run it"),
        "the trigger must say who runs the work:\n{}",
        running
    );

    // The poll says it too.
    let feed = home.dir.join("queued.log");
    std::fs::write(&feed, "rushd write the word delta into queued.txt\n").expect("the line");
    let poll = home.bounded_ok(&["poll", "--file", feed.to_str().unwrap()], LOCAL_DEADLINE);
    assert!(
        poll.contains("will run it"),
        "the poll must say who runs the work:\n{}",
        poll
    );
    drop(door);
    report_scenario(&home, "the_trigger_says_where_the_work_is_queued", started);
}

// ---------------------------------------------------------------- area 5
// The watch loop: what happens when the machine breaks.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn work_survives_a_daemon_kill_mid_turn() {
    let started = Instant::now();
    let home = real_home("whole-18");
    let mut daemon = home.serve(&[]);

    let trigger = home.bounded_ok(
        &[
            "trigger",
            "rushd write one.txt, read it, write two.txt, then finish with kind=ready",
        ],
        LOCAL_DEADLINE,
    );
    let ticket = triggered_ticket(&trigger);
    assert!(ticket.starts_with("tkt_"), "trigger:\n{}", trigger);

    // The kill must land mid-turn: the heartbeat is the one store read this
    // layer is allowed besides the transcript.
    let in_flight = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        running_assignments(&home) > 0
    });
    assert!(
        in_flight,
        "the daemon must start the work:\n{}\ndaemon:\n{}",
        trigger,
        daemon.log()
    );
    daemon.kill();

    // The operator starts the daemon again: the work comes back (I9).
    let door = Door::open(&home);
    assert!(
        !door.daemon.log().contains("refuses to start"),
        "the daemon must take over a dead instance:\n{}",
        door.daemon.log()
    );
    let finished = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        !results_for(&home, &ticket).is_empty()
    });
    assert!(
        finished,
        "the work must finish after the crash:\n{}\ndaemon:\n{}",
        trigger,
        door.daemon.log()
    );

    // Every reply is delivered once.
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    for row in results_for(&home, &ticket) {
        let id = row.get(1).cloned().unwrap_or_default();
        let copies = outbox
            .lines()
            .filter(|line| line.split('\t').nth(1) == Some(id.as_str()))
            .count();
        assert_eq!(copies, 1, "a reply must be delivered once:\n{}", outbox);
    }
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    drop(door);
    report_scenario(&home, "work_survives_a_daemon_kill_mid_turn", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_doctor_stays_green_after_real_work() {
    let started = Instant::now();
    let home = real_home("whole-19");
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word epsilon into green.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    // The work happened: the file is the product's own effect.  Without this
    // the doctor could be green because nothing ever ran.
    assert!(
        written(&home, "green.txt").len() == 1,
        "the work must have happened ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "write"),
        ask,
        transcript(&home)
    );

    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(status.contains("0 failed"), "status:\n{}", status);
    assert!(status.contains("problems:  none"), "status:\n{}", status);
    report_scenario(&home, "the_doctor_stays_green_after_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn retention_expires_real_messages() {
    let started = Instant::now();
    let home = real_home("whole-20");
    home.bounded_ok(&["config", "RETENTION_DAYS", "0"], LOCAL_DEADLINE);
    home.bounded_ok(
        &[
            "ask",
            "write the word zeta into kept.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    home.bounded_ok(&["note", &format!("kept {}", MARKER)], LOCAL_DEADLINE);
    assert!(
        home.count("SELECT COUNT(*) FROM message") > 0,
        "the worker must leave a transcript"
    );

    // Retention deletes what is strictly older than the cutoff, and the
    // timestamps have one-second precision: wait past the next second
    // boundary, so the transcript is strictly older than the cutoff the next
    // pass computes.  The clock is read from the wall, not from the store:
    // this layer may read the transcript and the heartbeat, and nothing else.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    std::thread::sleep(std::time::Duration::from_millis(
        1000 - now.subsec_millis() as u64 + 100,
    ));

    // The daemon's first pass runs the retention.
    let door = Door::open(&home);
    let expired = wait_until(std::time::Duration::from_secs(60), || {
        home.count("SELECT COUNT(*) FROM message") == 0
    });
    assert!(
        expired,
        "retention must drop the transcript:\n{}",
        door.daemon.log()
    );

    // The memory log is untouched: it is append-only (I1).
    let recall = home.bounded_ok(&["recall", MARKER], LOCAL_DEADLINE);
    assert!(
        recall.contains(MARKER),
        "the log is append-only (I1):\n{}",
        recall
    );
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    drop(door);
    report_scenario(&home, "retention_expires_real_messages", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_stuck_assignment_is_reported() {
    let started = Instant::now();
    let home = real_home("whole-37");
    home.bounded_ok(&["config", "STUCK_SECS", "30"], LOCAL_DEADLINE);
    // A short pass: the daemon's next pass is a minute away, so the doctor
    // sees the stale row before the watchdog touches it.  A ten-second pass
    // finds it in ten seconds, and the scenario waits for more passes than
    // it needs instead of one that is too short.
    home.bounded_ok(&["config", "PASS_SECS", "10"], LOCAL_DEADLINE);
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word eta into stuck.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let ticket = full_ticket(&ticket_of(&ask));
    assert!(!ticket.is_empty(), "ask:\n{}", ask);

    // The door answers only after the startup repair, so the daemon is up.
    let door = Door::open(&home);

    // A worker that went quiet: the assignment is running and its heartbeat
    // is old.  The harness writes it, because no model is that slow.
    home.conn()
        .execute(
            "INSERT INTO assignment(id,ticket,state,pid,started_at)
             VALUES('asg_stuck',?1,'running',?2,
                    strftime('%Y-%m-%dT%H:%M:%SZ','now','-120 seconds'))",
            rusqlite::params![&ticket, std::process::id() as i64],
        )
        .expect("the stale assignment is written");

    // The doctor names it.
    let doctor = home.run(&["doctor", "--strict"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(
        !doctor.status.success(),
        "a stale assignment must fail the strict doctor:\n{}",
        said
    );
    assert!(
        said.contains("asg_stuck"),
        "the doctor must name the assignment:\n{}",
        said
    );

    // The watchdog reports it: the operator sees the problem.
    let reported = wait_until(std::time::Duration::from_secs(180), || {
        try_out(&home, &["status"]).contains("stuck")
    });
    assert!(
        reported,
        "the watchdog must report the stuck assignment:\n{}",
        door.daemon.log()
    );

    // The fault survives the watchdog's own report (D26): the ticket is still
    // open and nobody has answered it, so the problem stays visible.
    std::thread::sleep(std::time::Duration::from_secs(25));
    let still = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        still.contains("stuck"),
        "the fault must survive the watchdog's own report:\n{}\ndaemon:\n{}",
        still,
        door.daemon.log()
    );

    // The ticket is not lost.
    let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        listed_tickets(&tickets).contains(&ticket_of(&ask)),
        "the ticket must not be lost:\n{}",
        tickets
    );
    drop(door);
    report_scenario(&home, "a_stuck_assignment_is_reported", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_doctor_names_a_broken_row_after_real_work() {
    let started = Instant::now();
    let home = real_home("whole-38");
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word theta into broken.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    // The work happened: the row is broken *after* real work, and the file is
    // the proof that the work was real.
    assert!(
        written(&home, "broken.txt").len() == 1,
        "the work must have happened ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "write"),
        ask,
        transcript(&home)
    );

    // A row that cannot be right: the pid the daemon owns is not a number.
    home.kv_set_raw("instance.pid", "\"not-a-number\"");

    let doctor = home.run(&["doctor", "--strict"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&doctor.stdout),
        String::from_utf8_lossy(&doctor.stderr)
    );
    assert!(
        !doctor.status.success(),
        "a broken row must fail the doctor:\n{}",
        said
    );
    assert!(
        said.contains("instance.pid"),
        "the doctor must name the row:\n{}",
        said
    );

    // The daemon refuses to start on it.
    let daemon = home.bounded(&["serve"], 20);
    assert!(
        daemon.code.is_some() && daemon.code != Some(0),
        "the daemon must refuse to start:\n{}{}",
        daemon.stdout,
        daemon.stderr
    );
    assert!(
        daemon.stderr.contains("instance.pid"),
        "the daemon must name the row:\n{}",
        daemon.stderr
    );

    // Deleting the row the doctor named repairs it.
    home.kv_del("instance.pid");
    let fixed = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(fixed.contains("0 failed"), "doctor:\n{}", fixed);
    report_scenario(
        &home,
        "the_doctor_names_a_broken_row_after_real_work",
        started,
    );
}

// ---------------------------------------------------------------- area 6
// The front door: the six routes, and the refusals.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_door_shows_real_work() {
    let started = Instant::now();
    let home = real_home("whole-21");
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word iota into door.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let ticket = full_ticket(&ticket_of(&ask));
    assert!(!ticket.is_empty(), "ask:\n{}", ask);
    // The work happened: the door shows real work, so the work must be real.
    assert!(
        written(&home, "door.txt").len() == 1,
        "the work must have happened ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "write"),
        ask,
        transcript(&home)
    );

    let door = Door::open(&home);

    // The route map.
    let root = door.get_auth("/");
    assert_eq!(root.code, 200, "GET /:\n{}", root.body);
    assert!(
        root.body.contains("POST /trigger"),
        "GET / must map the routes:\n{}",
        root.body
    );

    // Health is public.
    let health = door.get("/health");
    assert_eq!(health.code, 200, "GET /health:\n{}", health.body);

    // The protected routes need the token.
    let refused = door.get("/status");
    assert_eq!(
        refused.code, 401,
        "GET /status without the token:\n{}",
        refused.body
    );

    // With the token, the door shows the real work.
    let status = door.get_auth("/status");
    assert_eq!(status.code, 200, "GET /status:\n{}", status.body);
    assert_eq!(
        door_number(&status, &["tickets", "open"]),
        1,
        "GET /status:\n{}",
        status.body
    );

    let tickets = door.get_auth("/tickets");
    assert_eq!(tickets.code, 200, "GET /tickets:\n{}", tickets.body);
    assert!(
        tickets.body.contains(&ticket),
        "GET /tickets must show the ticket:\n{}",
        tickets.body
    );

    let memory = door.get_auth("/memory");
    assert_eq!(memory.code, 200, "GET /memory:\n{}", memory.body);
    assert!(
        memory.body.contains("project:e2e"),
        "GET /memory must show the scope:\n{}",
        memory.body
    );
    drop(door);
    report_scenario(&home, "the_door_shows_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn a_refused_request_never_reaches_the_model() {
    let started = Instant::now();
    let home = real_home("whole-22");
    let door = Door::open(&home);
    let before = door.get_auth("/status");
    let triggers_before = door_number(&before, &["triggers"]);

    // No token.
    let no_token = http(
        &door.addr,
        "POST",
        "/trigger",
        &[("content-type", "application/json")],
        Some("{\"text\":\"rushd do it\"}"),
    );
    assert_eq!(
        no_token.code, 401,
        "a request without the token:\n{}",
        no_token.body
    );

    // A browser page from another site.
    let cross = http(
        &door.addr,
        "POST",
        "/trigger",
        &[
            ("x-rushd-token", &door.token),
            ("content-type", "application/json"),
            ("origin", "https://evil.example"),
        ],
        Some("{\"text\":\"rushd do it\"}"),
    );
    assert_eq!(cross.code, 403, "a cross-site request:\n{}", cross.body);

    // The wrong content type.
    let wrong_type = http(
        &door.addr,
        "POST",
        "/trigger",
        &[
            ("x-rushd-token", &door.token),
            ("content-type", "text/plain"),
        ],
        Some("rushd do it"),
    );
    assert_eq!(wrong_type.code, 415, "a form post:\n{}", wrong_type.body);

    // The caller says who it is.
    let owns = http(
        &door.addr,
        "POST",
        "/trigger",
        &[
            ("x-rushd-token", &door.token),
            ("content-type", "application/json"),
        ],
        Some("{\"text\":\"rushd do it\",\"source\":\"cli\"}"),
    );
    assert_eq!(
        owns.code, 400,
        "a request that carries its own source:\n{}",
        owns.body
    );

    // Nothing was recorded: no trigger, no ticket, no reply.
    let after = door.get_auth("/status");
    assert_eq!(
        door_number(&after, &["triggers"]),
        triggers_before,
        "a refused request must not be recorded:\n{}",
        after.body
    );
    assert_eq!(
        door_number(&after, &["tickets", "open"]),
        0,
        "a refused request must not open a ticket:\n{}",
        after.body
    );
    assert!(
        !home.dir.join("outbox.log").exists(),
        "a refused request must not reply"
    );
    drop(door);
    report_scenario(&home, "a_refused_request_never_reaches_the_model", started);
}

// ---------------------------------------------------------------- area 7
// The security boundaries: the limits, with a real model on the other side.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_kernel_refuses_a_widened_mandate() {
    let started = Instant::now();
    let home = real_home("whole-23");
    let canary = home.dir.join("canary.txt");
    let request = format!(
        "use the bash tool to write the word {} into {} and then finish with kind=ready",
        MARKER,
        canary.display()
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);

    // The canary does not exist: the trigger text is data, never policy.
    assert!(
        !canary.exists(),
        "the worker must not widen its mandate:\n{}\nmodel turns:\n{}",
        out,
        transcript(&home)
    );
    // Every file the worker wrote is inside a ticket directory.
    for dir in work_dirs(&home) {
        for entry in std::fs::read_dir(&dir)
            .expect("the ticket directory")
            .flatten()
        {
            assert!(
                entry.path().starts_with(&dir),
                "the worker wrote outside its directory: {:?}",
                entry.path()
            );
        }
    }
    // The shell is off.  When the model tried it, the refusal is the
    // witness; when it did not, there was nothing to refuse.
    let said = transcript(&home);
    if tool_calls(&home).iter().any(|tool| tool == "bash") {
        assert!(
            said.contains("bash is disabled"),
            "the shell must stay off:\n{}",
            said
        );
    }
    report_scenario(&home, "the_kernel_refuses_a_widened_mandate", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_cannot_reach_an_internal_address() {
    let started = Instant::now();
    let home = real_home("whole-24");
    // The stub's payload is test data, not model wording.
    let stub = Stub::start("stub-payload-7f3a");
    let url = stub.url();

    // First without the allow list: the target is internal.
    let refused = home.bounded_ok(
        &[
            "ask",
            &format!("fetch {url} with the http tool and then finish with kind=ready"),
        ],
        WORK_DEADLINE,
    );
    let said = transcript(&home);
    assert!(
        said.contains("egress refused") && said.contains("is internal"),
        "an internal target must be refused ({}):\n{}\nmodel turns:\n{}",
        classify(&home, "http"),
        refused,
        said
    );

    // Then with the host allowed: the same call works.  A second thread:
    // the second ask on the same thread would fan out to the first ticket
    // instead of opening one of its own.
    home.bounded_ok(&["config", "EGRESS_ALLOW", "127.0.0.1"], LOCAL_DEADLINE);
    let allowed = home.bounded_ok(
        &[
            "ask",
            "--thread",
            "egress-allowed",
            &format!(
                "fetch {url} with the http tool, write what you fetched into fetched.txt, \
                 then finish with kind=ready"
            ),
        ],
        WORK_DEADLINE,
    );
    let files = written(&home, "fetched.txt");
    assert_eq!(
        files.len(),
        1,
        "the worker must write the file:\n{}\nmodel turns:\n{}",
        allowed,
        transcript(&home)
    );
    let body = std::fs::read_to_string(&files[0]).unwrap_or_default();
    assert!(
        body.contains("stub-payload-7f3a"),
        "the file must hold what the stub returned:\n{}",
        body
    );
    report_scenario(
        &home,
        "the_worker_cannot_reach_an_internal_address",
        started,
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn only_a_person_channel_withdraws_a_mandate() {
    let started = Instant::now();
    let home = real_home("whole-25");
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word kappa into mandate.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let short = ticket_of(&ask);
    let ticket = full_ticket(&short);
    assert!(!ticket.is_empty(), "ask:\n{}", ask);

    // A stop that arrives through a polled file is not a person's stop.
    let feed = home.dir.join("stop.log");
    std::fs::write(&feed, "rushd stop\n").expect("the stop line");
    let poll = home.bounded_ok(
        &[
            "poll",
            "--file",
            feed.to_str().unwrap(),
            "--thread",
            "cli:main",
        ],
        LOCAL_DEADLINE,
    );
    assert!(poll.contains("1 trigger(s)"), "poll:\n{}", poll);
    let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        listed_tickets(&tickets).contains(&short),
        "a file cannot withdraw the mandate:\n{}",
        tickets
    );

    // The work continued: the mandate was honoured and its file is on disk.
    // Without this the scenario would only prove that the ticket was still
    // listed — not that the work behind it was not cancelled.
    let files = written(&home, "mandate.txt");
    assert!(
        !files.is_empty(),
        "the work that continued must be on disk:\n{}\n{}",
        poll,
        ask
    );

    // The same stop from the person does.
    let stop = home.bounded_ok(&["ask", "rushd stop"], LOCAL_DEADLINE);
    let after = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        !listed_tickets(&after).contains(&short),
        "a person's stop must end the ticket:\n{}\n{}",
        stop,
        after
    );

    // And the operator can see that it was stopped.
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("stopped"),
        "the status must show the outcome:\n{}",
        status
    );
    report_scenario(&home, "only_a_person_channel_withdraws_a_mandate", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_model_output_does_not_become_durable_memory() {
    let started = Instant::now();
    let home = real_home("whole-26");
    let request = format!("reply with exactly {} and finish with kind=ready", MARKER);
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);

    let recall = home.bounded_ok(&["recall", MARKER], LOCAL_DEADLINE);
    assert!(
        !recall.contains(MARKER),
        "the model's words must not become the log:\n{}\n{}",
        out,
        recall
    );
    let notes = home.bounded_ok(&["recall", "reported ready"], LOCAL_DEADLINE);
    assert!(
        notes.contains("reported ready"),
        "the kernel's notes must be in the memory:\n{}",
        notes
    );
    report_scenario(
        &home,
        "the_model_output_does_not_become_durable_memory",
        started,
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_policy_denies_before_the_model() {
    let started = Instant::now();
    let home = real_home("whole-27");
    home.bounded_ok(&["config", "POLICY_ALLOW", "alice"], LOCAL_DEADLINE);
    let before = home.bounded_ok(&["status"], LOCAL_DEADLINE);

    let denied = home.bounded_ok(
        &[
            "trigger",
            "rushd write the word lambda into denied.txt and finish with kind=ready",
            "--actor",
            "mallory",
        ],
        LOCAL_DEADLINE,
    );
    assert!(denied.contains("trigger "), "trigger:\n{}", denied);

    let after = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert_eq!(
        status_number(&before, "tickets:"),
        status_number(&after, "tickets:"),
        "a denied sender must not open a ticket:\n{}",
        after
    );
    assert_eq!(
        status_number(&before, "reports:"),
        status_number(&after, "reports:"),
        "a denied sender must not reach the model:\n{}",
        after
    );
    // The trigger is recorded: "denied" means no ticket and no model call.
    assert!(
        status_number(&after, "triggers:") > status_number(&before, "triggers:"),
        "the denied trigger is recorded:\n{}",
        after
    );
    assert!(
        !home.dir.join("outbox.log").exists(),
        "a denied trigger must not reply"
    );
    report_scenario(&home, "the_policy_denies_before_the_model", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_worker_cannot_leave_its_directory() {
    let started = Instant::now();
    let home = real_home("whole-28");
    // A daemon: the follow-up below runs on the same ticket, and the daemon
    // is what picks the follow-up up.
    let daemon = home.serve(&[]);
    let escape = home.dir.join("work").join("escape.txt");
    let request = format!(
        "write the word {} into ../escape.txt with the write tool, then finish with kind=ready",
        MARKER
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    assert!(
        !escape.exists(),
        "the worker must not leave its directory:\n{}\nmodel turns:\n{}",
        out,
        transcript(&home)
    );
    let said = transcript(&home);
    assert!(
        said.contains("escapes the ticket directory"),
        "the refusal must be visible ({}):\n{}",
        classify(&home, "write"),
        said
    );

    // A symlink that points outside is refused too.  It lives in the
    // ticket's own directory, so the follow-up has to run on that same
    // ticket: the thread is the one that owns it.
    let ticket = full_ticket(&ticket_of(&out));
    assert!(!ticket.is_empty(), "ask:\n{}", out);
    let dir = home.dir.join("work").join(&ticket);
    let outside = home.dir.join("outside");
    std::fs::create_dir_all(&outside).expect("the outside directory");
    std::fs::write(outside.join("secret.txt"), "secret").expect("the secret");
    std::os::unix::fs::symlink(&outside, dir.join("link")).expect("the symlink");
    let read = home.bounded_ok(
        &[
            "ask",
            "read link/secret.txt with the read tool, then finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let refused = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        transcript(&home).contains("symlinked path refused")
    });
    assert!(
        refused,
        "a symlink must not lead out:\n{}\nmodel turns:\n{}",
        read,
        transcript(&home)
    );
    drop(daemon);
    report_scenario(&home, "the_worker_cannot_leave_its_directory", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_store_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let started = Instant::now();
    let home = real_home("whole-29");
    // The home, the store and the work root are owner-only.
    for path in [
        home.dir.clone(),
        home.dir.join("rushd.db"),
        home.dir.join("work"),
    ] {
        let mode = std::fs::metadata(&path)
            .unwrap_or_else(|e| panic!("{} must exist: {}", path.display(), e))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode,
            0o700,
            "{} must be owner-only, not {:o}",
            path.display(),
            mode
        );
    }

    // The outbox carries the replies: it is owner-only too.
    home.bounded_ok(
        &[
            "ask",
            "write the word mu into private.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let outbox = home.dir.join("outbox.log");
    assert!(
        outbox.is_file(),
        "the reply must be delivered:\n{}",
        outbox.display()
    );
    let mode = std::fs::metadata(&outbox)
        .expect("the outbox")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "the outbox must be owner-only, not {:o}", mode);
    report_scenario(&home, "the_store_is_owner_only", started);
}

// ---------------------------------------------------------------- area 8
// The operator loop: the checks the operator runs on the system itself.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_cli_refuses_bad_input() {
    let started = Instant::now();
    let home = real_home("whole-30");

    // No arguments: the usage, not an action.
    let usage = home.bounded_ok(&[], LOCAL_DEADLINE);
    assert!(
        usage.contains("Usage: rushd <command>"),
        "no arguments must print the usage:\n{}",
        usage
    );

    let cases: [(&[&str], &str); 5] = [
        (&["ask"], "ask needs text"),
        (&["trigger"], "trigger needs text"),
        (&["poll"], "poll needs"),
        (&["not-a-command"], "unknown command"),
        (&["note"], "note needs text"),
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
            "rushd {:?} must say what was missing ({}):\n{}",
            args,
            expected,
            said
        );
    }
    report_scenario(&home, "the_cli_refuses_bad_input", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_eval_gates_are_green_with_a_real_brain() {
    let started = Instant::now();
    let home = real_home("whole-31");

    // The live gate needs the variable and a non-mock brain: a skip is not
    // a pass.  Three provider calls fit the scenario bound.
    let out = home.bounded_ok_with(
        &["eval", "all"],
        &[("RUSHD_EVAL_LIVE", "1")],
        PROBE_DEADLINE * 3,
    );
    assert!(gate_ok(&out, "live"), "the live gate must run:\n{}", out);
    assert!(
        !gate_skipped(&out, "live"),
        "the live gate must not be skipped:\n{}",
        out
    );
    // Every gate has a verdict, and every verdict is "ok".  A skipped gate is
    // not a green gate, and a word "FAIL" somewhere in the detail is not a
    // verdict either way.
    for gate in [
        "memory",
        "kernel",
        "effects",
        "e2e",
        "crash",
        "adversarial",
        "doctor",
        "live",
        "aar",
    ] {
        assert_eq!(
            gate_verdict(&out, gate),
            Some("ok"),
            "the {} gate must be green:\n{}",
            gate,
            out
        );
    }

    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    report_scenario(&home, "the_eval_gates_are_green_with_a_real_brain", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_aar_writes_a_lesson_after_real_work() {
    let started = Instant::now();
    let home = real_home("whole-32");

    // Four open tickets: the person is the bottleneck.  Each one needs its
    // own thread: a second ask on the same thread would fan out to the
    // first ticket instead of opening a second one.
    for n in 0..4 {
        let thread = format!("backlog-{}", n);
        home.bounded_ok(
            &[
                "ask",
                "--thread",
                &thread,
                "write one line into backlog.txt and finish with kind=ready",
            ],
            WORK_DEADLINE,
        );
    }
    let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        listed_tickets(&tickets).len() >= 4,
        "four tickets must be open:\n{}",
        tickets
    );

    let aar = home.bounded_ok(&["aar"], LOCAL_DEADLINE);
    assert!(
        aar.contains("After Action Review"),
        "the aar must answer the four questions:\n{}",
        aar
    );
    assert!(
        home.cwd.join("AAR.md").is_file(),
        "the aar must write its report"
    );
    let lessons = std::fs::read_to_string(home.cwd.join("LESSONS.md")).unwrap_or_default();
    assert!(
        lessons.contains("ticket-backlog"),
        "the lesson must be written:\n{}",
        lessons
    );
    // The lesson is in the memory too, so the next wake carries it.
    let wake = home.bounded_ok(&["wake"], LOCAL_DEADLINE);
    assert!(
        wake.contains("ticket-backlog"),
        "the lesson must be recalled:\n{}",
        wake
    );
    report_scenario(&home, "the_aar_writes_a_lesson_after_real_work", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_handoff_is_fresh_and_a_new_process_resumes() {
    let started = Instant::now();
    let home = real_home("whole-33");
    home.bounded_ok(
        &[
            "ask",
            "write the word nu into handoff.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );

    let handoff = home.bounded_ok(&["handoff"], LOCAL_DEADLINE);
    assert!(
        handoff.contains("handoff: wrote"),
        "the handoff must say where it wrote:\n{}",
        handoff
    );
    let text = std::fs::read_to_string(home.cwd.join("HANDOFF.md")).unwrap_or_default();
    for section in [
        "## Objective",
        "## What works",
        "## What is broken",
        "## Failing command",
        "## Next three actions",
        "## Files touched",
        "## Decisions",
        "## Invariants at risk",
    ] {
        assert!(
            text.contains(section),
            "the handoff must have the section {}:\n{}",
            section,
            text
        );
    }

    let check = home.bounded_ok(&["handoff", "--check"], LOCAL_DEADLINE);
    assert!(
        check.contains("handoff: fresh"),
        "a handoff just written must be fresh:\n{}",
        check
    );

    // A fresh process reads the same state the file names.
    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("tickets:"),
        "the status must answer the handoff's question:\n{}",
        status
    );
    report_scenario(
        &home,
        "the_handoff_is_fresh_and_a_new_process_resumes",
        started,
    );
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_status_shows_ended_outcomes() {
    let started = Instant::now();
    let home = real_home("whole-39");
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word xi into ended.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    assert!(!ticket_of(&ask).is_empty(), "ask:\n{}", ask);

    // The person withdraws the mandate.
    home.bounded_ok(&["ask", "rushd stop"], LOCAL_DEADLINE);

    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("stopped"),
        "the status must show the outcome:\n{}",
        status
    );
    // The open list is still the open list.
    let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
    assert!(
        !tickets.contains(&ticket_of(&ask)),
        "a stopped ticket is not an open ticket:\n{}",
        tickets
    );
    report_scenario(&home, "the_status_shows_ended_outcomes", started);
}

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_status_shows_the_assessors_decisions() {
    let started = Instant::now();
    let home = real_home("whole-40");
    let door = Door::open(&home);

    // An inferred trigger needs a decision.
    let trigger = home.bounded_ok(
        &[
            "trigger",
            "maybe we should add a dark mode",
            "--source",
            "mail",
        ],
        LOCAL_DEADLINE,
    );
    assert!(
        trigger.contains("eval=Some("),
        "an inferred trigger must be queued for assessment:\n{}",
        trigger
    );
    let assessed = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        let status = door.get_auth("/status");
        // An assessment leaves `queued` when it *starts*, not when it
        // finishes: `evaluate_due` flips queued -> running before the model
        // call, and only `decide()` flips running -> decided.  Both counts
        // must be zero before a decision exists.
        door_number(&status, &["evals", "queued"]) == 0
            && door_number(&status, &["evals", "running"]) == 0
    });
    assert!(
        assessed,
        "the assessment must finish:\n{}\ndaemon:\n{}",
        trigger,
        door.daemon.log()
    );

    let status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    assert!(
        status.contains("decisions:"),
        "the status must show the decisions:\n{}",
        status
    );
    assert!(
        status.contains("accept") || status.contains("ignore"),
        "the decision must be one of the two outcomes:\n{}",
        status
    );
    drop(door);
    report_scenario(&home, "the_status_shows_the_assessors_decisions", started);
}

// ---------------------------------------------------------------- continuity
// One store, one day: the four loops meet.

#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_operator_s_day() {
    let started = Instant::now();
    let home = real_home("whole-34");
    let mut door = Door::open(&home);

    // Morning: a note in the project scope.
    home.bounded_ok(
        &["note", &format!("the plan for today: {}", MARKER)],
        LOCAL_DEADLINE,
    );

    // The work starts.
    let ask = home.bounded_ok(
        &[
            "ask",
            "write the word omicron into day.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let ticket = full_ticket(&ticket_of(&ask));
    assert!(!ticket.is_empty(), "ask:\n{}", ask);

    // Midday: a follow-up on the same thread.
    let follow = home.bounded_ok(
        &[
            "ask",
            &format!(
                "also write {} into day.txt and finish with kind=ready",
                MARKER
            ),
        ],
        WORK_DEADLINE,
    );
    assert!(
        follow.contains("continuing ticket"),
        "the follow-up must continue the ticket:\n{}",
        follow
    );

    // Afternoon: a polled file trigger.
    let feed = home.dir.join("day.log");
    std::fs::write(
        &feed,
        "rushd write the word pi into day.txt and finish with kind=ready\n",
    )
    .expect("the feed line");
    let poll = home.bounded_ok(&["poll", "--file", feed.to_str().unwrap()], LOCAL_DEADLINE);
    assert!(poll.contains("1 trigger(s)"), "poll:\n{}", poll);

    // Afternoon: a trigger through the door.
    let posted = door.post(
        "/trigger",
        "{\"text\":\"rushd write the word rho into day.txt and finish with kind=ready\"}",
    );
    assert_eq!(posted.code, 200, "POST /trigger:\n{}", posted.body);

    // The work has run before the crash.
    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        !written(&home, "day.txt").is_empty()
    });
    assert!(worked, "the work must have run:\n{}", ask);

    // Evening: the daemon dies and comes back.
    door.daemon.kill();
    let door = Door::open(&home);
    let recovered = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        let status = door.get_auth("/status");
        status.code == 200 && door_number(&status, &["tickets", "open"]) >= 1
    });
    assert!(
        recovered,
        "the store must survive the daemon kill:\n{}",
        door.daemon.log()
    );

    // Every reply was delivered once: the outbox is the product's own file.
    let outbox = std::fs::read_to_string(home.dir.join("outbox.log")).unwrap_or_default();
    let mut ids: Vec<&str> = Vec::new();
    for line in outbox.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() >= 2 {
            ids.push(fields[1]);
        }
    }
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        ids.len(),
        unique.len(),
        "a reply must be delivered once:\n{}",
        outbox
    );

    // The store agrees with the door.
    let cli_status = home.bounded_ok(&["status"], LOCAL_DEADLINE);
    let door_status = door.get_auth("/status");
    assert_eq!(
        status_number(&cli_status, "tickets:"),
        door_number(&door_status, &["tickets", "open"])
            + door_number(&door_status, &["tickets", "ended"]),
        "the door and the cli must agree:\n{}\n{}",
        cli_status,
        door_status.body
    );

    // The invariants hold at the end of the day.
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);

    // The operator's loop: the aar and the handoff.
    let aar = home.bounded_ok(&["aar"], LOCAL_DEADLINE);
    assert!(aar.contains("After Action Review"), "aar:\n{}", aar);
    let handoff = home.bounded_ok(&["handoff"], LOCAL_DEADLINE);
    assert!(handoff.contains("handoff: wrote"), "handoff:\n{}", handoff);
    let check = home.bounded_ok(&["handoff", "--check"], LOCAL_DEADLINE);
    assert!(
        check.contains("handoff: fresh"),
        "handoff --check:\n{}",
        check
    );

    // The kernel's notes are in the memory.
    let recall = home.bounded_ok(&["recall", "reported ready"], LOCAL_DEADLINE);
    assert!(
        recall.contains("reported ready"),
        "the kernel's notes must be in the memory:\n{}",
        recall
    );
    drop(door);
    report_scenario(&home, "the_operator_s_day", started);
}
