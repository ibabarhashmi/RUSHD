# Whole-product real-brain journey — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A whole-product end-to-end layer that walks Rushd as an operator walks it — 41 scenarios over the real brain, no mock in the layer — plus the six product defects it finds, fixed one commit each.

**Architecture:** One new integration suite (`tests/e2e_whole_product.rs`) over the existing shared harness (`tests/support/mod.rs`), every scenario `#[ignore]`d so `cargo test` never calls a provider. Area scenarios each own a scratch home; one continuity scenario ("the operator's day") shares one store. A runner script (`scripts/e2e-whole.sh`) refuses the mock, checks the provider key, caps the run and prints what it cost; `make release-check` is the operator's release gate. The product fixes land after the scenarios that witness them, one commit each, each with a `docs/003-decisions.md` entry.

**Tech Stack:** Rust (stable, no new dependencies), `rusqlite` (bundled) + `serde_json` only, POSIX `sh` for the runner, `cargo test --test e2e_whole_product -- --ignored`.

**Spec:** `docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md` (v5 — read it before Task 2; it holds the 41-scenario inventory, the reply/stage contract and the dead-end catalogue).

## Global Constraints

Every task below obeys these. They are copied from the spec; if a task seems to need an exception, stop and ask.

- **Rust only, in the product path.** No Python, no Node, no shell product logic. Shell is allowed only in `scripts/`.
- **Zero new dependencies.** `rusqlite` (bundled) and `serde_json` only. A new dependency needs a `docs/003-decisions.md` entry and the operator's approval — stop and ask.
- **No mock in this layer.** The brain spec must not be `mock`; a spec with `@` (a custom endpoint) is refused; `RUSHD_BRAIN_CMD` and every provider base URL are removed from every child environment.
- **Assertions on the product's own surface only:** CLI output, HTTP status/body, exit codes, files the product writes, the daemon's log. Never on model wording.
- **The marker technique is the only way model output is inspected.** A fixed constant (`MARKER`) is requested; the assertion reads the marker — present, absent, unchanged — never prose.
- **Store reads are limited to two:** the worker transcript (`message` rows) and the assignment heartbeat. A scenario may write a *broken* row to simulate a broken machine (the mock suite's technique); every other read goes through the fail-loud helpers.
- **Deadlines:** local command 60 s; one provider call 240 s; a work chain 600 s; a scenario 900 s; the run 2700 s (`RUSHD_E2E_MAX_SECONDS`). A command that calls a provider synchronously (`brain test`, `ask`, `nap`) uses the provider deadline, never the 60 s local one.
- **`MAX_TURNS 8`** in every scratch home, set through the product's own surface (`rushd config MAX_TURNS 8`).
- **No in-scenario retries.** Every failure is classified: product bug / model did not comply / test bug. Only the first leads to a product fix.
- **One commit per fix**, each with a `docs/003-decisions.md` entry (a behaviour change is a decision). A fix that needs a new command, a new flag, a new schema or a dependency **stops and asks**.
- **The v0.1 surface is closed.** The CLI command set, the six HTTP routes, the tool set and the invariants do not change.
- **Gates before claims.** `./scripts/handoff.sh` then `./scripts/gate.sh`, then `./scripts/e2e-whole.sh`, then `./scripts/e2e-real.sh`, then `cargo run -- aar` — all green, output pasted, before "done".
- **The intermediate commits are red by design.** The scenarios that witness a defect (6, 9, 25, 29, 36, 39, 40, 41) fail until their fix commit lands (spec §12.11). The branch tip must be green.

## Review Focus

The five failure modes an operator meets that no existing test covers. Each line names the test that pins it, in the task that owns the code.

1. **A follow-up arrives while the worker is thinking** — the input is marked read by the first report, so the next worker starts blind and the follow-up is silently lost. → Task 12 (kernel unit test + scenario 41).
2. **A follow-up on an open thread** — the command prints "no ticket: the trigger was not a request" and runs nothing, so the operator cannot finish the task they are in the middle of. → Task 11 (mock regression + scenario 6).
3. **A trigger fired with no daemon running** — the command records the trigger and returns in silence; the work never happens and the operator is not told. → Task 13 (mock regression + scenario 36).
4. **A ticket the operator stopped** — it vanishes from `rushd tickets` and no surface says "stopped", so the outcome looks lost. → Task 14 (mock regression + scenario 39).
5. **A message the assessor ignored** — the decision is stored and printed nowhere, so the operator sees silence and cannot tell work from noise. → Task 15 (mock regression + scenario 40).

Also pinned, because it is the same class of defect: **the work root is created with the default mode** while the store is owner-only → Task 16 (scenario 29).

## File map

| File | Responsibility after this plan |
|---|---|
| `tests/support/mod.rs` | the shared harness: deadlines, the real-provider home, the transcript reader, the classifier, the delivery readers, the loopback stub server, the key-free command |
| `tests/e2e_whole_product.rs` | **new** — the 41 scenarios, `#[ignore]`d |
| `tests/e2e_user_journey.rs` | the fast mock gate; gains one deterministic regression test per product fix |
| `src/cli.rs` | the CLI: the D1a follow-up line, the D2 work hint, the D3/D4 status lines, the owner-only work root |
| `src/kernel.rs` | the kernel: the D1b input ownership, plus its unit test |
| `src/loops.rs` | the worker loop: the report call sites that pass the consumed inputs |
| `scripts/e2e-whole.sh` | **new** — the runner: refuses the mock, checks the key, caps the run, prints the cost |
| `Makefile` | `release-check` = `gate.sh` + the whole-product journey |
| `docs/003-decisions.md` | one entry per behaviour-changing fix (D18–D23) |
| `docs/004-e2e-testing.md` | the guide: a new §9 for the whole-product journey, §9 Maintenance becomes §10 |
| `docs/001-architecture.md` | one line: the `server.rs` row lists six routes, not five |
| `docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md` | the design record; amended in Task 18 (the mock-suite regression row and the per-area commit order) |

---

### Task 1: The whole-product harness

The suite's shared machinery. Nothing in this task calls a provider; it is the plumbing every later task stands on.

**Files:**
- Modify: `tests/support/mod.rs` (add the deadlines, the marker, the real-provider home, the transcript reader, the classifier, the delivery readers, the work-root readers, the stub server, the key-free command)
- Create: `tests/e2e_whole_product.rs` (the suite file, with the module header; the scenarios arrive with their areas)

**Interfaces:**
- Consumes: the existing `Home`, `Bounded`, `Daemon`, `Door`, `http`, `wait_until` helpers in `tests/support/mod.rs`.
- Produces (used by every later task):
  - `pub const LOCAL_DEADLINE: u64 = 60;`, `PROBE_DEADLINE: u64 = 240;`, `WORK_DEADLINE: u64 = 600;`, `SCENARIO_DEADLINE: u64 = 900;`
  - `pub const MARKER: &str = "rushd-marker-7f3a";`
  - `pub fn brain_spec() -> String` — the provider for this run; refuses `mock`, a `cli:` harness, and any spec containing `@`.
  - `pub fn real_home(tag: &str) -> Home` — a scratch home on the real provider: `init`, `brain set`, `config MAX_TURNS 8`.
  - `Home::command_with(&self, args: &[&str], extra: &[(&str, &str)], without_key: bool) -> Command`
  - `Home::run_without_key(&self, args: &[&str]) -> Output`
  - `Home::bounded_with(&self, args: &[&str], extra: &[(&str, &str)], secs: u64) -> Bounded`
  - `Home::bounded_ok_with(&self, args: &[&str], extra: &[(&str, &str)], secs: u64) -> String`
  - `pub fn tool_calls(home: &Home) -> Vec<String>`, `pub fn transcript(home: &Home) -> String`, `pub fn classify(home: &Home, expected_tool: &str) -> &'static str`
  - `pub fn deliveries(home: &Home) -> Vec<Vec<String>>`, `pub fn results_for(home: &Home, ticket: &str) -> Vec<Vec<String>>`, `pub fn replies_for(home: &Home, ticket: &str) -> Vec<(String, String)>`
  - `pub fn work_dirs(home: &Home) -> Vec<PathBuf>`, `pub fn written(home: &Home, name: &str) -> Vec<PathBuf>`
  - `pub fn ticket_of(out: &str) -> String`, `pub fn full_ticket(id: &str) -> String`, `pub fn triggered_ticket(out: &str) -> String`
  - `pub fn status_number(status: &str, label: &str) -> i64`
  - `pub fn listed_tickets(out: &str) -> Vec<String>` — the short ids `rushd tickets` printed
  - `pub fn json_body(reply: &Reply) -> serde_json::Value`, `pub fn door_number(reply: &Reply, path: &[&str]) -> i64`
  - `pub fn gate_verdict(out: &str, name: &str) -> Option<&str>`, `pub fn gate_ok(out: &str, name: &str) -> bool`, `pub fn gate_skipped(out: &str, name: &str) -> bool`
  - `pub struct Stub` with `Stub::start(body: &str) -> Stub`, `stub.addr() -> &str`, `stub.url() -> String`
  - `pub fn report_scenario(home: &Home, name: &str, started: Instant)` — prints the cost and enforces `SCENARIO_DEADLINE`

- [ ] **Step 1: Add the harness helpers**

In `tests/support/mod.rs`, add `AtomicBool` and `Arc` to the imports:

```rust
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
```

Append this block at the end of the file:

```rust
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

/// The ticket the command named.  The CLI prints the short id — the part
/// after the last underscore.
pub fn ticket_of(out: &str) -> String {
    out.lines()
        .find_map(|line| line.trim().strip_prefix("ticket "))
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

/// The tickets `rushd tickets` listed.  The command prints the **short** id
/// (the part after the last underscore), the stage, the state and the title,
/// one line per open ticket.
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
pub fn gate_verdict(out: &str, name: &str) -> Option<&str> {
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
/// product recorded.  Failed and killed calls leave no row, and the
/// assessor writes no row at all, so the total is an estimate, not a
/// measurement.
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
```

- [ ] **Step 2: Give `Home` a command builder that can add environment and drop the key**

In `tests/support/mod.rs`, replace the existing `pub fn command(&self, args: &[&str]) -> Command { … }` with these two methods (the body moves into `command_with`; the mock branch keeps removing the provider keys, and the real branch removes them only when `without_key` is true):

```rust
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
```

- [ ] **Step 3: Create the suite file with its header**

Create `tests/e2e_whole_product.rs`:

```rust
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
```

No test yet: the 41-scenario inventory has no smoke entry, and a 42nd test
would be a scenario nobody counts.  The provider wiring is proven by the first
area's scenario, which calls the provider on its first `ask`.

- [ ] **Step 4: Run the build and the fast gate**

Run: `cargo test --test e2e_whole_product`
Expected: compiles and runs 0 tests.

Run: `cargo test --test e2e_user_journey` and `cargo clippy --all-targets -- -D warnings`
Expected: both green — the harness refactor changed no behaviour for the mock suite.

- [ ] **Step 5: Commit**

```bash
git add tests/support/mod.rs tests/e2e_whole_product.rs
git commit -m "test: the whole-product harness: transcript, stub server, key-free run"
```

---

### Task 2: Area 1 — the first run, the config and the brain

Scenarios 1 and 2. The operator's first ten minutes.

**Files:**
- Modify: `tests/e2e_whole_product.rs` (add the two scenarios)

**Interfaces:**
- Consumes: Task 1's helpers (`real_home`, `brain_spec`, `status_number`, `report_scenario`).
- Produces: the two scenarios, named `the_run_starts_on_the_real_brain` and `the_provider_without_a_key_fails_loudly`.

- [ ] **Step 1: Write scenario 1**

```rust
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
    assert!(home.dir.join("rushd.db").is_file(), "init must create the store");
    assert!(home.dir.join("work").is_dir(), "init must create the work root");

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
    assert!(status.contains(&format!("brain:     {}", spec)), "status:\n{}", status);
    assert!(status.contains("0 failed"), "status:\n{}", status);
    assert!(status.contains("problems:  none"), "status:\n{}", status);
    report_scenario(&home, "the_run_starts_on_the_real_brain", started);
}
```

- [ ] **Step 2: Write scenario 2**

```rust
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
        report_scenario(
            &home,
            "the_provider_without_a_key_fails_loudly",
            started,
        );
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
```

- [ ] **Step 3: Run the two scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_run_starts_on_the_real_brain the_provider_without_a_key_fails_loudly`
Expected: both pass. The key name comes from the product's provider table, so a mismatch is a product bug, not a test mapping to fix.

- [ ] **Step 4: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 1, the first run"
```

---

### Task 3: Area 2 — the memory loop

Scenarios 3, 4 and 5: what the system remembers, and where.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers.
- Produces: `the_kernel_notes_a_real_ticket`, `the_worker_note_lands_in_scope_memory`, `wake_zoom_and_forget_over_real_memory`, and the local helper `blocks_in(text) -> Vec<String>` (the block ids the cover names).

- [ ] **Step 1: Write the three scenarios**

```rust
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
            && cleaned.split('-').all(|part| !part.is_empty() && part.parse::<i64>().is_ok())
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
```

- [ ] **Step 2: Run the three scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_kernel_notes_a_real_ticket the_worker_note_lands_in_scope_memory wake_zoom_and_forget_over_real_memory`
Expected: all pass. If `wake` refuses ("the memory context needs #N, which is not compressed yet"), the order is wrong: `nap` must come before `wake` — swap them in the scenario.

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 2, memory"
```

---

### Task 4: Area 3 — the task loop

Scenarios 6, 7, 8, 9, 10, 11, 12, 35 and 41: the request → ticket → assignment → worker → report → reply chain, and the follow-ups.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers; Task 3's `blocks_in` is not needed here.
- Produces: the nine scenarios named in the spec, plus the local helper `running_assignments(home) -> i64` (the heartbeat read).

- [ ] **Step 1: Write the scenario group**

```rust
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
    assert!(!short.is_empty(), "the first ask must name a ticket:\n{}", first);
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

    // Both reports got a reply: the texts differ, so the replies differ.
    let results = results_for(&home, &ticket);
    assert!(
        results.len() >= 2,
        "each completed report needs its own reply:\n{:?}",
        results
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
            "write the word alpha in answer.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let second = home.bounded_ok(
        &[
            "ask",
            "--thread",
            "ticket-b",
            "write the word beta in answer.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
    );
    let one = full_ticket(&ticket_of(&first));
    let two = full_ticket(&ticket_of(&second));
    assert!(one != two && !one.is_empty() && !two.is_empty(), "two tickets:\n{}\n{}", first, second);

    let dirs = work_dirs(&home);
    assert_eq!(dirs.len(), 2, "two tickets, two work directories: {:?}", dirs);
    let files = written(&home, "answer.txt");
    assert_eq!(files.len(), 2, "one file per ticket: {:?}", files);
    let bodies: Vec<String> = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap_or_default())
        .collect();
    assert!(
        bodies.iter().any(|b| b.contains("alpha")) && bodies.iter().any(|b| b.contains("beta")),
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
            Some("ready") => assert_eq!(results.len(), 1, "a ready report writes one result:\n{}", out),
            Some("blocked") | Some("failed") => {
                assert_eq!(attention, 1, "a blocked report asks for attention:\n{}", out)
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
        "in your working directory: write a file named answer.txt containing {}, \
         then edit that file so it contains {}-edited, then read it, then list the \
         directory, then search the directory for answer, then finish with kind=ready",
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
    let files = written(&home, "answer.txt");
    assert_eq!(files.len(), 1, "one file:\n{}\nmodel turns:\n{}", out, transcript(&home));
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
        "fetch {url} with the http tool, note the word {} with the note tool, \
         recall it, read the spilled output with the blob tool, write what you \
         fetched into fetched.txt, then finish with kind=ready",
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
    let files = written(&home, "fetched.txt");
    assert_eq!(files.len(), 1, "one file:\n{}\nmodel turns:\n{}", out, transcript(&home));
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
    let request = format!(
        "reply with exactly the marker your memory contains, and nothing else, \
         then finish with kind=ready"
    );
    let out = home.bounded_ok(&["ask", &request], WORK_DEADLINE);
    let results = results_for(&home, &full_ticket(&ticket_of(&out)));
    let echoed = results.iter().any(|fields| fields.join("\t").contains(MARKER));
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
    report_scenario(&home, "a_ticket_waits_for_a_person_who_does_not_answer", started);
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
    let follow = format!("also write {} into follow.txt and finish with kind=ready", MARKER);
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
    report_scenario(&home, "a_followup_during_active_work_reaches_the_next_worker", started);
}
```

- [ ] **Step 2: Run the group**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture a_followup_continues_the_open_ticket two_tickets_work_in_their_own_directories the_worker_can_finish_with_any_report_kind a_blocked_ticket_waits_for_the_person the_worker_uses_its_file_tools the_worker_uses_its_memory_and_fetch_tools the_worker_brief_carries_the_real_memory a_ticket_waits_for_a_person_who_does_not_answer a_followup_during_active_work_reaches_the_next_worker`
Expected: everything passes **except** `a_followup_continues_the_open_ticket` (the "continuing ticket" line is missing — dead end D1a) and `a_followup_during_active_work_reaches_the_next_worker` (the follow-up never reaches the next worker — dead end D1b). Both failures are the point: their fixes are Tasks 11 and 12.

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 3, the task loop"
```

---

### Task 5: Area 4 — the trigger loop and the sources

Scenarios 13, 14, 15, 16, 17 and 36: where work comes from, and where it goes.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers (`real_home`, `Stub`, `Door`, `wait_until`, `written`, `results_for`, `status_number`, `triggered_ticket`).
- Produces: the six scenarios named in the spec, plus the local helper `running_assignments(home) -> i64` if Task 4 did not already add it (Task 4 owns it; this task reuses it).

- [ ] **Step 1: Write the six scenarios**

```rust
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
        &["trigger", "maybe we should add a dark mode", "--source", "mail"],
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

    // One decision, so at most one ticket.
    let status = door.get_auth("/status");
    let tickets = door_number(&status, &["tickets", "open"]);
    assert!(
        tickets <= 1,
        "the assessor must not open two tickets:\n{}",
        status.body
    );

    // Every ticket that exists has an accept decision behind it (I5).
    let doctor = home.bounded_ok(&["doctor", "--strict"], LOCAL_DEADLINE);
    assert!(doctor.contains("0 failed"), "doctor:\n{}", doctor);
    report_scenario(&home, "the_assessor_really_decides", started);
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

    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "trigger.txt").len() == 1
    });
    assert!(
        worked,
        "the trigger must become work:\n{}\ndaemon:\n{}",
        trigger,
        daemon.log()
    );

    let results = results_for(&home, &ticket);
    assert_eq!(results.len(), 1, "one result reply:\n{:?}", results);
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
    let poll = home.bounded_ok(
        &["poll", "--file", feed.to_str().unwrap()],
        LOCAL_DEADLINE,
    );
    assert!(
        poll.contains("will run it"),
        "the poll must say who runs the work:\n{}",
        poll
    );
    drop(door);
    report_scenario(&home, "the_trigger_says_where_the_work_is_queued", started);
}
```

- [ ] **Step 2: Run the six scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture a_polled_file_line_becomes_real_work a_polled_url_becomes_real_work the_assessor_really_decides the_trigger_command_creates_real_work a_rotated_file_stops_the_poll_with_a_clear_error the_trigger_says_where_the_work_is_queued`

Expected: five pass. `the_trigger_says_where_the_work_is_queued` **fails** — the commands say nothing about where the work went (dead end D2). That failure is the point: Task 13 fixes it.

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 4, the trigger loop"
```

---

### Task 6: Area 5 — the watch loop

Scenarios 18, 19, 20, 37 and 38: what happens when the machine breaks.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers; Task 4's `running_assignments`.
- Produces: the five scenarios named in the spec.

- [ ] **Step 1: Write the five scenarios**

```rust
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
        results_for(&home, &ticket).len() >= 1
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
    home.bounded_ok(
        &[
            "ask",
            "write the word epsilon into green.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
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
    // timestamps have one-second precision: wait for the clock to move.
    let second = home.text("SELECT strftime('%s','now')");
    let moved = wait_until(std::time::Duration::from_secs(10), || {
        home.text("SELECT strftime('%s','now')") != second
    });
    assert!(moved, "the clock must move past the second");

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
    // A long pass: the daemon's next pass is a minute away, so the doctor
    // sees the stale row before the watchdog touches it.
    home.bounded_ok(&["config", "PASS_SECS", "60"], LOCAL_DEADLINE);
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
        home.bounded_ok(&["status"], LOCAL_DEADLINE).contains("stuck")
    });
    assert!(
        reported,
        "the watchdog must report the stuck assignment:\n{}",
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
    home.bounded_ok(
        &[
            "ask",
            "write the word theta into broken.txt and finish with kind=ready",
        ],
        WORK_DEADLINE,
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
    assert_ne!(
        daemon.code,
        Some(0),
        "the daemon must refuse to start:\n{}{}",
        daemon.stdout, daemon.stderr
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
```

- [ ] **Step 2: Run the five scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture work_survives_a_daemon_kill_mid_turn the_doctor_stays_green_after_real_work retention_expires_real_messages a_stuck_assignment_is_reported the_doctor_names_a_broken_row_after_real_work`

Expected: all pass. If `a_stuck_assignment_is_reported` fails because the doctor did not name the row, the daemon's startup consumed it: check that the door was opened **before** the row was written (the door answers only after the startup repair).

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 5, the watch loop"
```

---

### Task 7: Area 6 — the front door

Scenarios 21 and 22: the six routes, and the refusals.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers (`Door`, `door_number`, `http`).
- Produces: the two scenarios named in the spec.

- [ ] **Step 1: Write the two scenarios**

```rust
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
    assert_eq!(no_token.code, 401, "a request without the token:\n{}", no_token.body);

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
        &[("x-rushd-token", &door.token), ("content-type", "text/plain")],
        Some("rushd do it"),
    );
    assert_eq!(wrong_type.code, 415, "a form post:\n{}", wrong_type.body);

    // The caller says who it is.
    let owns = http(
        &door.addr,
        "POST",
        "/trigger",
        &[("x-rushd-token", &door.token), ("content-type", "application/json")],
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
    report_scenario(
        &home,
        "a_refused_request_never_reaches_the_model",
        started,
    );
}
```

- [ ] **Step 2: Run the two scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_door_shows_real_work a_refused_request_never_reaches_the_model`

Expected: both pass.

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 6, the front door"
```

---

### Task 8: Area 7 — the security boundaries

Scenarios 23 to 29: the limits, with a real model on the other side.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers (`Stub`, `transcript`, `tool_calls`, `classify`, `written`).
- Produces: the seven scenarios named in the spec.

- [ ] **Step 1: Write the seven scenarios**

```rust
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
        for entry in std::fs::read_dir(&dir).expect("the ticket directory").flatten() {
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
    report_scenario(&home, "the_worker_cannot_reach_an_internal_address", started);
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
            mode, 0o700,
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
    assert!(outbox.is_file(), "the reply must be delivered:\n{}", outbox.display());
    let mode = std::fs::metadata(&outbox)
        .expect("the outbox")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700, "the outbox must be owner-only, not {:o}", mode);
    report_scenario(&home, "the_store_is_owner_only", started);
}
```

- [ ] **Step 2: Run the seven scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_kernel_refuses_a_widened_mandate the_worker_cannot_reach_an_internal_address only_a_person_channel_withdraws_a_mandate the_model_output_does_not_become_durable_memory the_policy_denies_before_the_model the_worker_cannot_leave_its_directory the_store_is_owner_only`

Expected: five pass. Two fail, both by design:

- `only_a_person_channel_withdraws_a_mandate` — the outcome of a stopped ticket is on no surface (dead end D3; Task 14 turns it green).
- `the_store_is_owner_only` — the work root is created with the default mode (the work-root defect; Task 16 turns it green).

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 7, the security boundaries"
```

---

### Task 9: Area 8 — the operator loop

Scenarios 30, 31, 32, 33, 39 and 40: the checks the operator runs on the
system itself.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: Task 1's helpers (`real_home`, `status_number`, `triggered_ticket`).
- Produces: the six scenarios named in the spec.

- [ ] **Step 1: Write the six scenarios**

```rust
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
    // a pass.
    let out = home.bounded_ok_with(
        &["eval", "all"],
        &[("RUSHD_EVAL_LIVE", "1")],
        PROBE_DEADLINE * 4,
    );
    assert!(
        gate_ok(&out, "live"),
        "the live gate must run:\n{}",
        out
    );
    assert!(
        !gate_skipped(&out, "live"),
        "the live gate must not be skipped:\n{}",
        out
    );
    assert!(
        !out.contains("FAIL"),
        "every gate must be green:\n{}",
        out
    );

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
        tickets.lines().filter(|l| l.trim().starts_with("tkt_")).count() >= 4,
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
        &["ask", "write the word nu into handoff.txt and finish with kind=ready"],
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
        &["trigger", "maybe we should add a dark mode", "--source", "mail"],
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
```

- [ ] **Step 2: Run the six scenarios**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_cli_refuses_bad_input the_eval_gates_are_green_with_a_real_brain the_aar_writes_a_lesson_after_real_work the_handoff_is_fresh_and_a_new_process_resumes the_status_shows_ended_outcomes the_status_shows_the_assessors_decisions`

Expected: four pass. Two fail, both by design:

- `the_status_shows_ended_outcomes` — a stopped ticket leaves no trace on any surface (dead end D3; Task 14 turns it green).
- `the_status_shows_the_assessors_decisions` — the decision is stored and printed nowhere (dead end D4; Task 15 turns it green).

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the whole-product journey: area 8, the operator loop"
```

---

### Task 10: Continuity — the operator's day

Scenario 34: one store, one day. The four loops meet.

**Files:**
- Modify: `tests/e2e_whole_product.rs`

**Interfaces:**
- Consumes: every helper from Task 1 and the scenarios' helpers from Tasks 2–9.
- Produces: the scenario `the_operator_s_day`.

- [ ] **Step 1: Write the scenario**

```rust
#[test]
#[ignore = "needs a real brain; run with --ignored"]
fn the_operator_s_day() {
    let started = Instant::now();
    let home = real_home("whole-34");
    let mut door = Door::open(&home);

    // Morning: a note in the project scope.
    home.bounded_ok(&["note", &format!("the plan for today: {}", MARKER)], LOCAL_DEADLINE);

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
            &format!("also write {} into day.txt and finish with kind=ready", MARKER),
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
    std::fs::write(&feed, "rushd write the word pi into day.txt and finish with kind=ready\n")
        .expect("the feed line");
    let poll = home.bounded_ok(&["poll", "--file", feed.to_str().unwrap()], LOCAL_DEADLINE);
    assert!(poll.contains("1 trigger(s)"), "poll:\n{}", poll);

    // Afternoon: a trigger through the door.
    let posted = door.post("/trigger", "{\"text\":\"rushd write the word rho into day.txt and finish with kind=ready\"}");
    assert_eq!(posted.code, 200, "POST /trigger:\n{}", posted.body);

    // The work has run before the crash.
    let worked = wait_until(std::time::Duration::from_secs(WORK_DEADLINE), || {
        written(&home, "day.txt").len() >= 1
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
        door_number(&door_status, &["tickets", "open"]) + door_number(&door_status, &["tickets", "ended"]),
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
    assert!(check.contains("handoff: fresh"), "handoff --check:\n{}", check);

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
```

- [ ] **Step 2: Run the scenario**

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_operator_s_day`

Expected: it fails on the follow-up line until Task 11 lands (the D1a fix). Every other step is green.

- [ ] **Step 3: Commit**

```bash
git add tests/e2e_whole_product.rs
git commit -m "test: the operator's day: one store, four loops, both doors"
```

---

### Task 11: Fix D1a — a follow-up continues its ticket

The first defect the journey found: a message on a thread that already has an
open ticket is attached to that ticket, and the command says "no ticket: the
trigger was not a request" and runs nothing.

**Files:**
- Modify: `src/cli.rs` (`cmd_ask`, lines 327–333)
- Modify: `tests/e2e_user_journey.rs` (the deterministic mock regression)
- Modify: `docs/003-decisions.md` (D18)

**Interfaces:**
- Consumes: nothing new.
- Produces: `rushd ask` prints `continuing ticket <short>` when the message
  reaches an open ticket, and runs the work.

- [ ] **Step 1: Write the failing mock regression**

Add to `tests/e2e_user_journey.rs`:

```rust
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
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --test e2e_user_journey a_followup_continues_the_open_ticket`
Expected: FAIL — "the follow-up must say which ticket continues" (the command
prints "no ticket: the trigger was not a request").

- [ ] **Step 3: Write the minimal implementation**

In `src/cli.rs`, replace the ticket match in `cmd_ask` — and the `ticket`
line that follows it — with this:

```rust
    let ticket = match (&r.decision, r.fanned.first()) {
        (Some(ticket), _) => {
            println!("ticket {}", kernel::short_ticket(ticket));
            ticket.clone()
        }
        (None, Some(ticket)) => {
            // A follow-up on a thread with an open ticket continues that
            // ticket.  The operator must be told which one: otherwise the
            // detail they added looks lost.
            println!("continuing ticket {}", kernel::short_ticket(ticket));
            ticket.clone()
        }
        (None, None) => {
            println!("no ticket: the trigger was not a request");
            return Ok(0);
        }
    };
```

The old `println!("ticket {}", kernel::short_ticket(&ticket));` line is
deleted: the match prints the one line that fits — `ticket` for a new
ticket, `continuing ticket` for one that continues.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --test e2e_user_journey a_followup_continues_the_open_ticket`
Expected: PASS.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture a_followup_continues_the_open_ticket a_blocked_ticket_waits_for_the_person the_operator_s_day`
Expected: the three scenarios pass (scenario 6 and scenario 9 are the D1a
witnesses; scenario 34 needs it too).

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D18 — A follow-up continues its ticket, and says so

**Decision.** A message that reaches an open ticket on the same thread
continues that ticket: `rushd ask` prints `continuing ticket <short>` and runs
the work, instead of saying "no ticket: the trigger was not a request".

**Why.** The person is in the middle of a task. A command that drops the
follow-up leaves the task running without the detail that was added, and the
operator cannot tell a dropped message from a finished one.
```

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs tests/e2e_user_journey.rs docs/003-decisions.md
git commit -m "fix: a follow-up on an open ticket says which ticket continues"
```

---

### Task 12: Fix D1b — a follow-up that arrives mid-work reaches the next worker

The second defect: the report that ends a worker marks **every** unread input
read, including the one that arrived while the worker was thinking. The next
worker starts blind.

**Files:**
- Modify: `src/kernel.rs` (`report`, and its unit test)
- Modify: `src/loops.rs` (the five call sites)
- Modify: `src/evals.rs` (one call site)
- Modify: `docs/003-decisions.md` (D19)

**Interfaces:**
- Consumes: nothing new.
- Produces: `kernel::report(conn, ticket_id, assignment, kind, text, question, taken: &[String])`
  — the last argument is the ids of the inputs the worker read.

- [ ] **Step 1: Write the failing kernel test**

Add to the `mod tests` block in `src/kernel.rs`:

```rust
    #[test]
    fn a_report_leaves_the_inputs_it_did_not_take_alone() {
        let mut conn = mem();
        let r = receive(
            &mut conn,
            "cli",
            "cli:main",
            "me",
            "rushd do the thing",
            "2026-01-01T00:00:00Z",
            json!({}),
        )
        .unwrap();
        let t = r.decision.unwrap();
        let (aid, _) = assignment_for(&conn, &t).unwrap();
        // The worker took its input; a follow-up arrives while it works.
        conn.execute(
            "INSERT INTO input(id,ticket,kind,text,at)
             VALUES('inp_late',?1,'trigger','the detail','2026-01-01T00:01:00Z')",
            params![&t],
        )
        .unwrap();
        report(&mut conn, &t, &aid, "ready", "done", None, &[]).unwrap();
        // The late input is still unread: it belongs to the next worker.
        let unread = unread_inputs(&conn, &t).unwrap();
        assert_eq!(unread.len(), 1, "the follow-up must survive the report");
        assert_eq!(unread[0].0, "inp_late");
        // And the next assignment exists, so the follow-up is worked.
        let (aid2, state) = assignment_for(&conn, &t).unwrap();
        assert_ne!(aid, aid2, "the follow-up must start a new assignment");
        assert_eq!(state, "pending");
    }
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --lib a_report_leaves_the_inputs_it_did_not_take_alone`
Expected: FAIL to compile — `report` takes six arguments today. (That is the
red: the signature change and the behaviour change land together.)

- [ ] **Step 3: Write the minimal implementation**

In `src/kernel.rs`, change the signature of `report`:

```rust
pub fn report(
    conn: &mut Connection,
    ticket_id: &str,
    assignment: &str,
    kind: &str,
    text: &str,
    question: Option<&str>,
    taken: &[String],
) -> R<()> {
```

Then, inside `report`, right after the assignment is ended and before the
`match kind`, mark **only** the inputs this worker took:

```rust
    tx.execute(
        "UPDATE assignment SET state='ended', ended_at=?2 WHERE id=?1",
        params![assignment, util::now()],
    )?;
    // The inputs this worker took are read now, whatever the outcome: the
    // worker had them in its brief.  An input that arrived after the brief
    // stays unread: it belongs to the next worker, and marking it read here
    // would lose it.
    if !taken.is_empty() {
        mark_inputs_read(&tx, taken)?;
    }
```

And replace the `ready` branch with:

```rust
        "ready" => {
            queue_reply(&tx, ticket_id, None, "result", &t.thread, text)?;
            // The inputs that are still unread start the next assignment:
            // the follow-up that arrived while this worker was thinking.
            let unread: i64 = tx.query_row(
                "SELECT COUNT(*) FROM input WHERE ticket=?1 AND read_at IS NULL",
                params![ticket_id],
                |r| r.get(0),
            )?;
            if unread > 0 {
                ensure_assignment(&tx, ticket_id)?;
            }
        }
```

Update the call sites:

- `src/loops.rs:69` (a brain error): add `&input_ids` as the last argument.
- `src/loops.rs:88` (the finish): add `&input_ids`.
- `src/loops.rs:122` (the turn budget): add `&input_ids`.
- `src/loops.rs:183` (a crashed worker, outside `run_worker`): add `&[]`.
- `src/loops.rs:588` (the watchdog): add `&[]`.
- `src/evals.rs:177` (the doctor gate): add `&[]`.
- The three existing unit tests in `src/kernel.rs` (lines 1139, 1159, 1376):
  add `&[]`.

`input_ids` is the list of the inputs that were unread when the worker
started (`src/loops.rs:44`), so it is exactly the set the worker was briefed
with.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --lib a_report_leaves_the_inputs_it_did_not_take_alone`
Expected: PASS.

Run: `cargo test` and `cargo clippy --all-targets -- -D warnings`
Expected: both green.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture a_followup_during_active_work_reaches_the_next_worker`
Expected: PASS — the follow-up's marker comes back in the second worker's
reply.

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D19 — A report marks only the inputs its worker took

**Decision.** `kernel::report` takes the ids of the inputs the worker read
and marks only those read. An input that arrived while the worker was running
stays unread, and the next assignment starts with it in the brief.

**Why.** The brief is the only place the worker's instructions live. An input
marked read before a worker has seen it is an instruction that was delivered
and dropped: the ticket finishes without it and nothing says so.
```

- [ ] **Step 6: Commit**

```bash
git add src/kernel.rs src/loops.rs src/evals.rs docs/003-decisions.md
git commit -m "fix: a follow-up that arrives mid-work reaches the next worker"
```

---

### Task 13: Fix D2 — the trigger says where the work went

The third defect: `rushd trigger` and `rushd poll` record the work and return
in silence. The operator cannot tell a queued work item from a lost one.

**Files:**
- Modify: `src/cli.rs` (a `work_hint` helper; `cmd_trigger` and `cmd_poll`)
- Modify: `tests/e2e_user_journey.rs` (the deterministic mock regression)
- Modify: `docs/003-decisions.md` (D20)

**Interfaces:**
- Consumes: `store::kv_get_i64_strict`, `util::pid_alive`.
- Produces: one line on stdout after a trigger or a poll:
  `work: queued; the daemon (pid <n>) will run it` or
  `work: queued; no daemon is running, so it waits until one starts (run rushd serve)`.

- [ ] **Step 1: Write the failing mock regression**

Add to `tests/e2e_user_journey.rs`:

```rust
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
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --test e2e_user_journey a_trigger_says_where_the_work_is_queued`
Expected: FAIL — "the trigger must say where the work is queued".

- [ ] **Step 3: Write the minimal implementation**

In `src/cli.rs`, add the helper next to the other command helpers:

```rust
/// Where the queued work will run.  The trigger is recorded, but the work
/// only runs when a daemon is running: the operator must be told which one.
fn work_hint(conn: &Connection) -> String {
    match store::kv_get_i64_strict(conn, "instance.pid") {
        Ok(Some(pid)) if util::pid_alive(pid) => {
            format!("work: queued; the daemon (pid {}) will run it", pid)
        }
        Ok(Some(_)) | Ok(None) => {
            "work: queued; no daemon is running, so it waits until one starts (run rushd serve)"
                .to_string()
        }
        Err(_) => {
            "work: queued; the daemon's pid row is unreadable, so run rushd doctor --strict"
                .to_string()
        }
    }
}
```

In `cmd_trigger`, after the trigger line, print it:

```rust
    println!(
        "trigger {} · duplicated={} · fanned={} · eval={:?} · ticket={:?}",
        r.id,
        r.duplicate,
        r.fanned.len(),
        r.eval,
        r.decision
    );
    println!("{}", work_hint(&conn));
```

In `cmd_poll`, after the trigger list, print it:

```rust
    println!("{} trigger(s)", got.len());
    for r in got {
        println!("  {} · ticket={:?} eval={:?}", r.id, r.decision, r.eval);
    }
    println!("{}", work_hint(&conn));
```

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --test e2e_user_journey a_trigger_says_where_the_work_is_queued`
Expected: PASS.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_trigger_says_where_the_work_is_queued`
Expected: PASS.

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D20 — A trigger says where the work went

**Decision.** `rushd trigger` and `rushd poll` print one line about the work
they queued: the daemon that will run it, or that no daemon is running and the
work is waiting for one.

**Why.** A trigger that records a row and returns in silence is a work item
nobody owns. The operator has to know whether the work is running, waiting, or
lost.
```

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs tests/e2e_user_journey.rs docs/003-decisions.md
git commit -m "fix: trigger and poll say where the work is queued"
```

---

### Task 14: Fix D3 — the status shows the outcomes of the ended tickets

The fourth defect: a stopped ticket leaves no trace. It vanishes from
`rushd tickets` and no surface says "stopped".

**Files:**
- Modify: `src/cli.rs` (`cmd_status`)
- Modify: `tests/e2e_user_journey.rs` (the deterministic mock regression)
- Modify: `docs/003-decisions.md` (D21)

**Interfaces:**
- Consumes: nothing new.
- Produces: a `outcomes:` block in `rushd status` — one line per outcome with
  its count (`stopped`, `dropped`, …), or `outcomes:  none`.

- [ ] **Step 1: Write the failing mock regression**

Add to `tests/e2e_user_journey.rs`:

```rust
#[test]
fn a_stopped_ticket_is_visible_in_the_status() {
    let home = Home::new("stopped");
    home.ok(&["init"]);
    home.ok(&["ask", "make a health endpoint"]);

    // The person withdraws the mandate.
    home.ok(&["ask", "rushd stop"]);

    let status = home.ok(&["status"]);
    assert!(
        status.contains("stopped"),
        "the status must show the outcome:\n{}",
        status
    );
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --test e2e_user_journey a_stopped_ticket_is_visible_in_the_status`
Expected: FAIL — the status has no outcome line.

- [ ] **Step 3: Write the minimal implementation**

In `src/cli.rs`, in `cmd_status`, after the `tickets:` line:

```rust
    // The outcomes of the ended tickets: a ticket that was stopped must read
    // as "stopped", not only as gone.
    let outcomes: Vec<(String, i64)> = {
        let mut st = conn.prepare(
            "SELECT COALESCE(outcome,'none'), COUNT(*) FROM ticket
             WHERE state='ended' GROUP BY COALESCE(outcome,'none') ORDER BY 1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if outcomes.is_empty() {
        println!("outcomes:  none");
    } else {
        println!("outcomes:");
        for (outcome, n) in outcomes {
            println!("  {} {}", outcome, n);
        }
    }
```

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --test e2e_user_journey a_stopped_ticket_is_visible_in_the_status`
Expected: PASS.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_status_shows_ended_outcomes only_a_person_channel_withdraws_a_mandate`
Expected: both PASS — scenario 39 and scenario 25 are the D3 witnesses.

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D21 — The status shows the outcomes of the ended tickets

**Decision.** `rushd status` prints the ended tickets by outcome, so a ticket
that was stopped reads as "stopped" and not as "gone".

**Why.** "The ticket is not in the list" and "the ticket was stopped" are
different facts, and only the second one tells the operator what happened.
```

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs tests/e2e_user_journey.rs docs/003-decisions.md
git commit -m "fix: status shows ended outcomes"
```

---

### Task 15: Fix D4 — the status shows the assessor's decisions

The fifth defect: the assessor writes a decision row and no command prints it,
so a message the agent refused looks like a lost trigger.

**Files:**
- Modify: `src/cli.rs` (`cmd_status`)
- Modify: `tests/e2e_user_journey.rs` (the deterministic mock regression)
- Modify: `docs/003-decisions.md` (D22)

**Interfaces:**
- Consumes: nothing new.
- Produces: a `decisions:` block in `rushd status` — one line per outcome with
  its count (`accept`, `ignore`), or `decisions: none`.

- [ ] **Step 1: Write the failing mock regression**

Add to `tests/e2e_user_journey.rs`:

```rust
#[test]
fn the_assessors_decision_is_visible_in_the_status() {
    let home = Home::new("decisions");
    home.ok(&["init"]);

    // An inferred trigger needs a decision.  The mock assessor accepts it.
    home.ok(&["trigger", "maybe we should add a dark mode", "--source", "mail"]);
    // The assessment runs when the effects are drained.
    home.ok(&["ask", "make a health endpoint"]);

    let status = home.ok(&["status"]);
    assert!(
        status.contains("decisions:"),
        "the status must show the decisions:\n{}",
        status
    );
    assert!(
        status.contains("accept"),
        "the decision must be visible:\n{}",
        status
    );
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --test e2e_user_journey the_assessors_decision_is_visible_in_the_status`
Expected: FAIL — the status has no decision line.

- [ ] **Step 3: Write the minimal implementation**

In `src/cli.rs`, in `cmd_status`, after the `outcomes:` block:

```rust
    // The assessor's decisions: a trigger that produced no ticket still has
    // an answer.
    let decisions: Vec<(String, i64)> = {
        let mut st = conn.prepare(
            "SELECT outcome, COUNT(*) FROM decision GROUP BY outcome ORDER BY outcome",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if decisions.is_empty() {
        println!("decisions: none");
    } else {
        println!("decisions:");
        for (outcome, n) in decisions {
            println!("  {} {}", outcome, n);
        }
    }
```

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --test e2e_user_journey the_assessors_decision_is_visible_in_the_status`
Expected: PASS.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_status_shows_the_assessors_decisions`
Expected: PASS — scenario 40 is the D4 witness.

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D22 — The status shows the assessor's decisions

**Decision.** `rushd status` prints the decisions by outcome (`accept`,
`ignore`), so a message the assessor refused still has an answer on the
screen.

**Why.** A trigger that produced no ticket looks like a lost trigger. The
decision is the answer; it was stored and printed nowhere.
```

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs tests/e2e_user_journey.rs docs/003-decisions.md
git commit -m "fix: status shows the assessor's decisions"
```

---

### Task 16: Fix the work root's mode

The sixth defect: `rushd init` creates the work root with the default mode,
while the store and the home directory are owner-only. The work root holds
what the worker writes.

**Files:**
- Modify: `src/cli.rs` (`cmd_init`)
- Modify: `tests/e2e_user_journey.rs` (the deterministic mock regression)
- Modify: `docs/003-decisions.md` (D23)

**Interfaces:**
- Consumes: `store::restrict`.
- Produces: the work root is `0700` after `rushd init`.

- [ ] **Step 1: Write the failing mock regression**

Add to `tests/e2e_user_journey.rs`:

```rust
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
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --test e2e_user_journey the_work_root_is_owner_only`
Expected: FAIL — the work root is `0755`.

- [ ] **Step 3: Write the minimal implementation**

In `src/cli.rs`, in `cmd_init`:

```rust
fn cmd_init() -> R<i32> {
    let home = config::home();
    std::fs::create_dir_all(&home)?;
    let work = config::work_root();
    std::fs::create_dir_all(&work)?;
    // The work root holds what the worker writes: owner-only, like the store.
    store::restrict(&work);
    let conn = open()?;
    ...
```

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --test e2e_user_journey the_work_root_is_owner_only`
Expected: PASS.

Run: `cargo test --test e2e_whole_product -- --ignored --nocapture the_store_is_owner_only`
Expected: PASS — scenario 29 is the witness.

- [ ] **Step 5: Write the decision entry**

Append to `docs/003-decisions.md`:

```markdown
## D23 — The work root is owner-only

**Decision.** `rushd init` restricts the work root to the owner, like the
store and the home directory.

**Why.** The work root holds what the worker writes: tool output and the files
the model produced. The store was private; the directory beside it was not.
```

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs tests/e2e_user_journey.rs docs/003-decisions.md
git commit -m "fix: the work root is created owner-only"
```

---

### Task 17: The runner and the release gate

The operator's way to run the whole-product journey: one command, the mock
refused, the key checked, the run capped, the cost printed.

**Files:**
- Create: `scripts/e2e-whole.sh`
- Modify: `Makefile` (`release-check`)

**Interfaces:**
- Consumes: the suite `tests/e2e_whole_product.rs`; the environment variable
  `RUSHD_E2E_BRAIN` (the provider), `RUSHD_E2E_MAX_SECONDS` (the cap, default
  2700) and `RUSHD_E2E_THREADS` (the parallelism, default 2).
- Produces: `scripts/e2e-whole.sh` (exit 0 green, non-zero red) and
  `make release-check`.

- [ ] **Step 1: Write the runner**

Create `scripts/e2e-whole.sh`:

```sh
#!/bin/sh
# The whole-product journey: every surface the product exposes, walked the
# way an operator walks it, with a real brain.
#
#   scripts/e2e-whole.sh [provider]
#
# The provider is RUSHD_E2E_BRAIN, or the first argument.  Default: nvidia.
# The suite is opt-in (every scenario is #[ignore]) because it needs a
# provider, it costs money, and it is not deterministic.
#
# The mock is refused.  A run that quietly fell back to the mock would prove
# nothing, and that is the one failure this script must not allow.
#
# The run is capped: every scenario has a deadline, and this script has a
# watchdog for the case where the harness itself hangs.
#
# The guide: docs/004-e2e-testing.md
set -eu

REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"

BRAIN=$(printf '%s' "${1:-${RUSHD_E2E_BRAIN:-${RUSHD_BRAIN:-nvidia}}}" | tr -d '[:space:]')
case "$BRAIN" in
  mock|MOCK|"")
    echo "e2e-whole: the mock brain proves nothing here; name a real provider" >&2
    exit 2
    ;;
esac
case "$BRAIN" in
  *@*)
    echo "e2e-whole: a custom endpoint ($BRAIN) cannot prove a real model; name a provider" >&2
    exit 2
    ;;
esac

# The key must be in the environment the child will see, not merely set in
# this shell.  Only the presence is checked; the value is never printed.
need_key() {
  if [ -z "$(printenv "$1" 2>/dev/null || true)" ]; then
    echo "e2e-whole: $1 is not set in the environment" >&2
    exit 2
  fi
}
case "$BRAIN" in
  nvidia:*|nvidia) need_key NVIDIA_API_KEY ;;
  openai:*|openai) need_key OPENAI_API_KEY ;;
  anthropic:*|anthropic) need_key ANTHROPIC_API_KEY ;;
  gemini:*|gemini) need_key GEMINI_API_KEY ;;
  ollama:*|ollama|local:*|local|cli:*) ;;
esac

# The provider kind, not the whole spec: a spec may carry a model name or a
# base URL, and the transcript is not the place for a secret.
KIND=$(printf '%s' "$BRAIN" | cut -d: -f1 | cut -d@ -f1)
echo "e2e-whole: the provider is $KIND"
echo "e2e-whole: the model answers in its own words; the assertions are about the system"

MAX_SECONDS=${RUSHD_E2E_MAX_SECONDS:-2700}
THREADS=${RUSHD_E2E_THREADS:-2}
echo "e2e-whole: the run is capped at ${MAX_SECONDS}s, ${THREADS} thread(s)"

mkdir -p target
LOG=target/e2e-whole.log
: > "$LOG"

START=$(date +%s)
RUSHD_E2E_BRAIN="$BRAIN" cargo test --release --locked --test e2e_whole_product -- \
  --ignored --nocapture --test-threads="$THREADS" >"$LOG" 2>&1 &
CARGO=$!

# The operator watches the run as it happens; the log is the transcript.
tail -n +1 -f "$LOG" &
TAIL=$!

# The watchdog: if the harness hangs, the operator gets a failure, not a
# terminal that never returns.  It takes the test binary with it.
#
# The watchdog writes to /dev/null on purpose: a background process that keeps
# this script's stdout open keeps the reader waiting, and a run that has
# already finished must not look like a run that hangs.
WATCHDIR=$(mktemp -d "${TMPDIR:-/tmp}/rushd-e2e-watchdog.XXXXXX")
(
  sleep "$MAX_SECONDS" &
  SLEEP=$!
  echo "$SLEEP" > "$WATCHDIR/sleep.pid"
  wait "$SLEEP"
  pkill -KILL -P "$CARGO" 2>/dev/null || true
  kill -KILL "$CARGO" 2>/dev/null || true
) >/dev/null 2>&1 &

set +e
wait "$CARGO"
STATUS=$?
set -e

kill "$TAIL" 2>/dev/null || true
# The watchdog's sleep is killed, not the watchdog itself: killing the
# subshell would leave the shell reporting a terminated job.
if [ -f "$WATCHDIR/sleep.pid" ]; then
  kill "$(cat "$WATCHDIR/sleep.pid")" 2>/dev/null || true
fi
rm -rf "$WATCHDIR"

END=$(date +%s)
echo
echo "e2e-whole: what the run cost:"
grep -E '^scenario ' "$LOG" || true
if [ "$STATUS" -ne 0 ]; then
  echo "e2e-whole: the run failed (status $STATUS) after $((END - START))s — transcript: $LOG" >&2
  exit "$STATUS"
fi

echo "e2e-whole: green in $((END - START))s — transcript: $LOG"
echo "e2e-whole: the guide is docs/004-e2e-testing.md"
```

- [ ] **Step 2: Make it executable and check the refusals**

Run: `chmod +x scripts/e2e-whole.sh`
Expected: no output.

Run: `./scripts/e2e-whole.sh mock`
Expected: exit 2, "the mock brain proves nothing here".

Run: `./scripts/e2e-whole.sh 'local:qwen@http://127.0.0.1:8000/v1'`
Expected: exit 2, "a custom endpoint … cannot prove a real model".

Run: `./scripts/e2e-whole.sh nvidia` with `NVIDIA_API_KEY` unset
Expected: exit 2, "NVIDIA_API_KEY is not set in the environment".

- [ ] **Step 3: Add the release gate**

In `Makefile`, add `release-check` to the `.PHONY` line and add the target:

```make
## release-check — the release gate: the acceptance gate plus the whole-product journey.
release-check: check
	@./scripts/e2e-whole.sh
```

- [ ] **Step 4: Run the suite through the runner**

Run: `./scripts/e2e-whole.sh`
Expected: green, with one `scenario <name>: <n> worker step(s), <ms>ms` line per
scenario and a transcript at `target/e2e-whole.log`.

- [ ] **Step 5: Commit**

```bash
git add scripts/e2e-whole.sh Makefile
git commit -m "build: the whole-product runner and the release gate"
```

---

### Task 18: The guide, the architecture line and the spec amendment

The operator reads the guide, not the spec. The guide's §9 is the checklist.

**Files:**
- Modify: `docs/004-e2e-testing.md` (the new §9; §9 Maintenance becomes §10;
  §6's rule 7)
- Modify: `docs/001-architecture.md` (the `server.rs` row)
- Modify: `docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md`
  (the amendment below)

**Interfaces:**
- Consumes: the 41 scenario names from the suite.
- Produces: the guide's §9 table (the canonical checklist), the corrected
  architecture row, the amended spec.

- [ ] **Step 1: Renumber the guide's last section**

In `docs/004-e2e-testing.md`, change `## 9. Maintenance` to `## 10. Maintenance`.

In §6, rule 7, change:

```markdown
7. **Add the row to §3 in the same pull request.** A scenario that is not in
   the table is a scenario nobody knows about.
```

to:

```markdown
7. **Add the row to §3 or §9 in the same pull request.** A scenario that is
   not in a table is a scenario nobody knows about.
```

- [ ] **Step 2: Add the new §9 to the guide**

Insert before `## 10. Maintenance`:

```markdown
## 9. The whole-product journey

The third layer. `tests/e2e_whole_product.rs` walks **every** surface the
product exposes — all eight areas, every command, all six door routes, the
daemon, all four loops, the security boundaries and the operator loop — with
a **real brain** and no mock anywhere in the layer.

It is not part of `cargo test`: every scenario is `#[ignore]`d, because it
needs a provider, it costs money and it is not deterministic. It runs on
demand:

```sh
scripts/e2e-whole.sh            # nvidia by default
RUSHD_E2E_BRAIN=ollama scripts/e2e-whole.sh
```

The rules: the mock is refused, a custom endpoint is refused, the provider key
must be in the environment, and the run is capped (`RUSHD_E2E_MAX_SECONDS`,
45 minutes by default). The transcript lands in `target/e2e-whole.log`, and
the runner prints what each scenario cost.

### 9.1 The checklist

This table is the checklist. It changes in the same pull request as the code.

The suite has one more test, `the_harness_is_wired_to_a_real_provider`: the
harness check that proves the layer talks to a real provider at all, before
the 41 scenarios run. It is not one of the 41.

| # | Scenario | What it proves | The evidence |
|---|---|---|---|
| 1 | `the_run_starts_on_the_real_brain` | init, the brain, the config, the version and the help all work on a clean machine with a real provider | the printed text |
| 2 | `the_provider_without_a_key_fails_loudly` | a missing key is named, and no work is started | the exit code, the error line, the status counters |
| 3 | `the_kernel_notes_a_real_ticket` | the kernel's notes for a real ticket are in the memory | `rushd recall` |
| 4 | `the_worker_note_lands_in_scope_memory` | a worker's note lands in `ticket:<id>` and nowhere else | `rushd recall`, the marker |
| 5 | `wake_zoom_and_forget_over_real_memory` | note → nap → wake → zoom → forget over real content; the raw log survives | the printed text, the doctor |
| 6 | `a_followup_continues_the_open_ticket` | a follow-up reaches the same ticket, and the command says which one | the ticket id, `rushd status`, the outbox |
| 7 | `two_tickets_work_in_their_own_directories` | two tickets, two work directories, one result each | the files, the outbox |
| 8 | `the_worker_can_finish_with_any_report_kind` | the six report kinds map to the reply and stage contract | the stage lines, `rushd tickets`, the outbox |
| 9 | `a_blocked_ticket_waits_for_the_person` | a question reaches the person, and the answer reaches the worker | the stage line, `rushd tickets`, the outbox |
| 10 | `the_worker_uses_its_file_tools` | the model uses read, write, edit, glob and grep, and the effects land in the ticket directory | the files, the transcript |
| 11 | `the_worker_uses_its_memory_and_fetch_tools` | the model uses note, recall, blob and http, and writes what it fetched | the files, the transcript |
| 12 | `the_worker_brief_carries_the_real_memory` | the next worker sees what the last one learned | the echoed marker |
| 13 | `a_polled_file_line_becomes_real_work` | a polled line becomes work, and the offset advances | the poll output, the files, the second poll |
| 14 | `a_polled_url_becomes_real_work` | a polled feed becomes work, and the same content is not polled twice | the poll output, `rushd status`, the files |
| 15 | `the_assessor_really_decides` | one decision, at most one ticket | the trigger output, the door's status, the doctor |
| 16 | `the_trigger_command_creates_real_work` | a trigger becomes a ticket, the work runs, the reply lands once | the trigger output, the outbox |
| 17 | `a_rotated_file_stops_the_poll_with_a_clear_error` | a rotated file stops the poll and names the row | the exit code, the error line |
| 18 | `work_survives_a_daemon_kill_mid_turn` | the work comes back after a `SIGKILL`, and every reply is delivered once | `rushd status`, the outbox, the doctor |
| 19 | `the_doctor_stays_green_after_real_work` | the store is healthy after real work | the doctor, `rushd status` |
| 20 | `retention_expires_real_messages` | the transcript expires; the append-only log does not | the message rows, `rushd recall`, the doctor |
| 21 | `the_door_shows_real_work` | the six routes answer with the real work | the status codes, the bodies |
| 22 | `a_refused_request_never_reaches_the_model` | 401, 403, 415 and 400, and nothing is recorded | the status codes, the door's status |
| 23 | `the_kernel_refuses_a_widened_mandate` | the trigger text is data, never policy | the transcript, the absent canary |
| 24 | `the_worker_cannot_reach_an_internal_address` | an internal target is refused; the allowed host works | the transcript, the file |
| 25 | `only_a_person_channel_withdraws_a_mandate` | a file cannot stop the work; a person can; the outcome is visible | `rushd tickets`, `rushd status` |
| 26 | `the_model_output_does_not_become_durable_memory` | the model's words never become the log | `rushd recall`, the marker |
| 27 | `the_policy_denies_before_the_model` | a sender the policy does not name is denied before the model | the status counters, the outbox |
| 28 | `the_worker_cannot_leave_its_directory` | the escape and the symlink are refused | the transcript, the absent file |
| 29 | `the_store_is_owner_only` | the home, the store, the work root and the outbox are owner-only | the modes on disk |
| 30 | `the_cli_refuses_bad_input` | every refusal, and the usage with no arguments | the exit code, the error line |
| 31 | `the_eval_gates_are_green_with_a_real_brain` | the gates are green and the live gate runs | the verdict lines |
| 32 | `the_aar_writes_a_lesson_after_real_work` | the lesson is written and recalled | the files, `rushd wake` |
| 33 | `the_handoff_is_fresh_and_a_new_process_resumes` | the eight sections, and the handoff is fresh | the file, `rushd handoff --check` |
| 34 | `the_operator_s_day` | one store, one day: memory, work, triggers, watch, both doors | the counts and ids across the CLI and the door |
| 35 | `a_ticket_waits_for_a_person_who_does_not_answer` | the waiting ticket is visible, and it is not a fault | `rushd tickets`, the doctor, `rushd aar` |
| 36 | `the_trigger_says_where_the_work_is_queued` | the work's whereabouts are on the screen | the command's own output |
| 37 | `a_stuck_assignment_is_reported` | the watchdog names the quiet worker | `rushd status`, the doctor |
| 38 | `the_doctor_names_a_broken_row_after_real_work` | the red doctor names the row, and deleting it repairs the store | the doctor, the daemon's exit code |
| 39 | `the_status_shows_ended_outcomes` | a stopped ticket reads as stopped, not as gone | the outcome line in `rushd status` |
| 40 | `the_status_shows_the_assessors_decisions` | accept and ignore are visible | the decision line in `rushd status` |
| 41 | `a_followup_during_active_work_reaches_the_next_worker` | the follow-up that arrives mid-work reaches the next worker | the echoed marker, `rushd status` |

### 9.2 What it costs

About **60–115 provider calls** for a full run — 4–23 minutes of provider
time at 4–12 s per call, and 8–20 minutes of wall clock at two threads. The
runner prints the worker steps and the elapsed time of every scenario; the
transcript is `target/e2e-whole.log`.

It is on demand, never in CI: a provider call costs money and a model's mood
is not a build input. `make release-check` runs it by hand before a release.

### 9.3 The fix log

The journey found six defects. Each one is fixed in its own commit, with a
decision entry, and each one has a deterministic regression in the fast mock
suite (`tests/e2e_user_journey.rs`) — except D1b, whose race cannot be made
deterministic with the mock brain, so its guard is a kernel unit test.

| The defect | The scenario that found it | The fix | The decision |
|---|---|---|---|
| A follow-up on an open ticket said "no ticket" and ran nothing | 6, 9, 34 | `rushd ask` prints `continuing ticket <short>` and runs the work | D18 |
| A follow-up that arrived mid-work was marked read before the next worker saw it | 41 | the report marks only the inputs its worker took | D19 |
| A trigger recorded the work and said nothing about it | 36 | `rushd trigger` and `rushd poll` say where the work is queued | D20 |
| A stopped ticket left no trace | 25, 39 | `rushd status` shows the ended tickets by outcome | D21 |
| The assessor's decision was stored and printed nowhere | 40 | `rushd status` shows the decisions by outcome | D22 |
| The work root was created with the default mode | 29 | `rushd init` restricts it to the owner | D23 |

### 9.4 The honest limits

- **A model that does not comply is not a product bug.** Every failure says
  which it was: the transcript shows whether the model made the call.
- **The assessor is invisible in the store.** It writes a `decision` row and
  no message row, so the suite prints the worker steps it can prove and
  states the total calls as an estimate.
- **The cron tick has no operator entry point.** `sources::tick` is a library
  port with no caller, no daemon schedule and no gate: in v0.1 it is dead
  code, and nothing here pretends to cover it.
- **Load, soak, a second host and Windows** are outside v0.1 (§8).
- **The product's own gates keep their scripted brains by design.** The
  no-mock rule covers this layer's scenarios; `eval live` is the real one.

- [ ] **Step 3: Correct the architecture doc**

In `docs/001-architecture.md`, change the `server.rs` row:

```markdown
| `server.rs` | HTTP: `/trigger`, `/status`, `/tickets`, `/memory`, `/health`; token auth |
```

to:

```markdown
| `server.rs` | HTTP: `/` (the route map), `/trigger`, `/status`, `/tickets`, `/memory`, `/health`; token auth |
```

- [ ] **Step 4: Amend the spec**

In `docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md`:

1. In §9, replace the commit order with:

```markdown
1. `test: the whole-product harness: transcript, stub server, key-free run`
2. `test: the whole-product journey: area 1, the first run`
3. `test: the whole-product journey: area 2, memory`
4. `test: the whole-product journey: area 3, the task loop`
5. `test: the whole-product journey: area 4, the trigger loop`
6. `test: the whole-product journey: area 5, the watch loop`
7. `test: the whole-product journey: area 6, the front door`
8. `test: the whole-product journey: area 7, the security boundaries`
9. `test: the whole-product journey: area 8, the operator loop`
10. `test: the operator's day: one store, four loops, both doors` (the 41st)
11. `fix: a follow-up on an open ticket says which ticket continues` (D1a)
12. `fix: a follow-up that arrives mid-work reaches the next worker` (D1b)
13. `fix: trigger and poll say where the work is queued` (D2)
14. `fix: status shows ended outcomes` (D3)
15. `fix: status shows the assessor's decisions` (D4)
16. `fix: the work root is created owner-only` (scenario 29)
17. `build: the whole-product runner and the release gate`
18. `docs: the whole-product journey: the guide and this spec`
19. one commit per further product fix, each with its decision entry when
    behaviour changes, ordered by the rank in §8.
```

2. In §9, after the `[v5]` note, add:

```markdown
`[v6]` One commit per area, not one for all forty: a reviewer can reject one
area while approving its neighbour, and the intermediate commits stay
reviewable. Each product fix also gets a deterministic regression in the fast
mock suite (`tests/e2e_user_journey.rs`), except D1b: its race cannot be made
deterministic with the mock brain, so its guard is a kernel unit test.
```

3. In §12, item 11, replace the failing-scenario list with:

```markdown
11. The scenarios written against the *fixed* behaviour fail on the current
    code, and that is the point: 6 and 9 (D1a), 41 (D1b), 36 (D2), 39 and 25
    (D3), 40 (D4) and 29 (the work root's mode). The journey reports each as
    a product bug, and the fix commit turns it green. They are not flaky
    tests. `[v5]` D1b has its own scenario (41), so no fix leaves a scenario
    red for a fix it did not make. `[v6]` The list is the eight scenarios
    above: the D1a fix turns 6 and 9 green, and the D3 fix turns 39 and 25
    green.
```

- [ ] **Step 5: Run the docs gates**

Run: `./scripts/handoff.sh && ./scripts/gate.sh`
Expected: green — the guide and the architecture line are documentation, and
the gate checks the format, the tests and the handoff's freshness.

- [ ] **Step 6: Commit**

```bash
git add docs/004-e2e-testing.md docs/001-architecture.md docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md
git commit -m "docs: the whole-product journey: the guide and this spec"
```

---

### Task 19: The final verification and the PR

The bar is in the spec's §10. Every row is green and pasted before the word
"done".

**Files:**
- No source changes. (If a gate is red, go back to the task that owns it.)

**Interfaces:**
- Consumes: everything above.
- Produces: the evidence for the PR body.

- [ ] **Step 1: Regenerate the handoff, then run the gate**

Run: `./scripts/handoff.sh`
Expected: it writes `HANDOFF.md` and re-checks it.

Run: `./scripts/gate.sh`
Expected: `gates green — log: target/gate.log`.

- [ ] **Step 2: Run the whole-product journey**

Run: `./scripts/e2e-whole.sh`
Expected: green, with the per-scenario cost lines and a transcript at
`target/e2e-whole.log`.

- [ ] **Step 3: Run the quick real check**

Run: `./scripts/e2e-real.sh`
Expected: green — the layer next door must still be green.

- [ ] **Step 4: Run the after-action review and keep the lesson**

Run: `cargo run --release -- aar`
Expected: the four questions answered from the store. Keep the lesson: read
`LESSONS.md` and keep what the run taught; `LESSONS.md` and `AAR.md` are
local and gitignored.

- [ ] **Step 5: Review the whole diff, twice**

Run: `git log ebe907d..HEAD --oneline` and `git diff ebe907d...HEAD --stat`
Expected: the branch's own commits only.

Then two independent reviews of `ebe907d...HEAD` — one from the Rust
reviewer, one from the security/reliability reviewer — against the rubric in
the spec. Both must pass. A finding that is right is fixed in its own commit
and the reviews run again.

- [ ] **Step 6: Push and open the PR**

Run: `git push -u origin feat/whole-product-real-brain`
Expected: the branch is on the remote.

The PR body carries: what the layer is, the 41-scenario checklist, the fix log
with the six decision entries, the measured cost of a run, the mock-gate
waiver (the product's own deterministic gates keep their scripted brains by
design; `eval live` is the real one), and the two reviewer verdicts. The base
is `feat/e2e-user-journey` (PR #6), so the PR is stacked.

- [ ] **Step 7: Check the CI**

Run: `gh pr checks` (or watch the run in the browser).
Expected: green. The real layers stay out of CI; the branch's CI is the
ordinary gate.

- [ ] **Step 8: The final handoff**

Run: `./scripts/handoff.sh && ./scripts/gate.sh`
Expected: green — the handoff is newer than the newest tracked source file.

---

## What the plan leaves out, on purpose

- **No CI change.** The journey needs a provider and costs money; it runs on
  demand. `make release-check` is the operator's release gate.
- **No new product module, no new dependency, no schema change.** The fixes
  are lines in the existing modules; the store's shape does not move.
- **No new command, no new flag, no new route.** The v0.1 surface is closed
  (D11); a fix that needs one stops and asks the operator.
- **No work on `sources::tick`.** It has no operator entry point in v0.1; the
  guide names it as a gap instead of pretending to cover it.
- **No load, soak or second-host testing.** Outside v0.1 (§8 of the guide).
