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
        "the first report's marker must reach its reply: {:?}",
        texts
    );
    assert!(
        texts.iter().any(|t| t.contains(&MARKER.to_uppercase())),
        "the second report's marker must reach its reply: {:?}",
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
    // The six kinds the contract names, plus the default.  The stage is
    // `None` where the contract names none: a dropped ticket ends, and the
    // contract does not promise a stage for it.
    let cases: Vec<(Option<&str>, Option<&str>)> = vec![
        (Some("ready"), Some("person/review")),
        (Some("blocked"), Some("person/blocked")),
        (Some("failed"), Some("person/blocked")),
        (Some("waiting"), Some("idle")),
        (Some("progress"), Some("working")),
        (Some("dropped"), None),
        (None, Some("idle")),
    ];
    for (n, (kind, stage)) in cases.iter().enumerate() {
        let request = match kind {
            Some(k) => format!("finish with kind={} and a one line text", k),
            None => "finish without naming a kind, with a one line text".to_string(),
        };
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
                kind.unwrap_or("none"),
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
        match kind {
            Some("ready") => assert_eq!(
                results.len(),
                1,
                "a ready report writes one result:\n{}",
                out
            ),
            Some("blocked") | Some("failed") => {
                assert_eq!(
                    attention, 1,
                    "a blocked report asks for attention:\n{}",
                    out
                )
            }
            Some("waiting") | Some("progress") | Some("dropped") | None => {
                assert_eq!(results.len(), 0, "this report writes no reply:\n{}", out);
                assert_eq!(attention, 0, "this report writes no reply:\n{}", out);
            }
            _ => {}
        }
        // A dropped ticket ends: it is not an open ticket any more.
        if kind == &Some("dropped") {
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

    // The operator answers on the same thread.
    let answer = home.bounded_ok(
        &["ask", "use answer.txt and finish with kind=ready"],
        WORK_DEADLINE,
    );
    let moved = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        let tickets = home.bounded_ok(&["tickets"], LOCAL_DEADLINE);
        !tickets.contains("person/answer")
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
    // The spill threshold: below it no blob is ever created.
    home.bounded_ok(&["config", "SPILL_CHARS", "300"], LOCAL_DEADLINE);
    let stub = Stub::start(&"x".repeat(600));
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
        body.contains('x'),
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

    // The follow-up must reach a worker: its marker ends up in a reply.
    // The follow-up continues the ticket the first trigger opened: the
    // trigger command prints the ticket it opened, not the one it fed.
    let delivered = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        results_for(&home, &ticket)
            .iter()
            .any(|fields| fields.join("\t").contains(MARKER))
    });
    assert!(
        delivered,
        "the follow-up must reach the next worker:\n{}\nmodel turns:\n{}",
        follow_out,
        transcript(&home)
    );
    drop(daemon);
    report_scenario(
        &home,
        "a_followup_during_active_work_reaches_the_next_worker",
        started,
    );
}
