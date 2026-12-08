# Whole-product real-brain journey — design spec

**Date:** 2026-12-06
**Branch:** `feat/whole-product-real-brain` (stacked on `feat/e2e-user-journey`, PR #6)
**Status:** design approved in conversation; **v7**. v2–v4 came from three
rounds of adversarial review (santa-method: two independent reviewers, same
rubric, all FAIL). v5 came from the diff-based review — two axes (standards
and spec) run in parallel over `ebe907d...HEAD`. Every finding is folded in
below and marked `[v2]`, `[v3]`, `[v4]`, `[v5]`, `[v6]`, `[v7]`.

## 1. Why this exists

PR #6 added two end-to-end layers: a deterministic mock suite (14 scenarios,
`tests/e2e_user_journey.rs`) and a real-brain suite (5 scenarios,
`tests/e2e_real_brain.rs`). Between them they prove that the binary works and
that one path works with a real model behind it. Neither proves that **the
whole product** works with a real model: the memory loop's read side over real
content, the trigger loop's assessor deciding for real, the watch loop
recovering a work chain that a real model was halfway through, the front door
showing real artifacts, the security boundaries holding when a real model is
the one trying to cross them.

The product's own map (`docs/001-architecture.md`) is four loops that meet in
one store. A bug that only appears when the loops meet — memory that never
reaches the next worker's brief, a follow-up that strands a ticket, a reply
delivered twice across a daemon restart — is invisible to a suite that tests
each loop in its own scratch home.

So: a third layer that walks the product as an operator walks it, with a real
brain, with no mock in its scenarios, and that records what it finds. Where it
finds a genuine bug, the bug is fixed in the same branch, one commit per fix —
and **operator-workflow defects are fixed first** (§8).

**What the adversarial review already found.** Four dead ends an operator
meets today, all verified in source:

| # | Dead end | Source |
|---|---|---|
| D1 | A follow-up on an open thread prints `no ticket: the trigger was not a request` and does nothing — the input is attached to the live ticket, but the operator is told there was no ticket. Worse: the input is marked read when the current report lands, *before* the next assignment reads it, so a follow-up that arrives during an active worker is lost | `src/cli.rs:327-335`, `src/kernel.rs:135-214`, `src/kernel.rs:769-786`, `src/loops.rs:41-44` |
| D2 | `rushd trigger` and `rushd poll` record a trigger and return; the work only happens if a daemon happens to be running, and nothing says so | `src/cli.rs:352-397` |
| D3 | A ticket stopped by the operator disappears from `rushd tickets` ("no open tickets"); the stopped outcome is on no surface | `src/cli.rs:400-417`, `src/kernel.rs:154-157` |
| D4 | The assessor's decision (accept / ignore) is written to the `decision` table and printed nowhere | `src/kernel.rs:463-484`, `src/cli.rs:419-443` |

These are the first fixes in the branch (§8, rank 1). Each has a scenario
that fails on the current code and passes after its fix.

## 2. Goal and non-goals

**Goal.** A maintainable journey that exercises every surface the product
exposes — every CLI command, every door route, the daemon, all four loops, the
security boundaries and the operator loop — with a real provider behind the
brain, and that fails loudly when the product is wrong.

**The operator's bar.** "Flawless from the operator's point of view" means one
thing concretely: **every path an operator can take ends in a clear, actionable
outcome.** A command that fails must say what was missing and what to do. A
ticket that waits must say it is waiting and for whom. Work that survives a
crash must not be duplicated. Nothing may end in silence, in a dead end, or in
an output only the implementation can read.

**Non-goals.**

- Not a replacement for the mock suite. The mock suite stays the fast
  deterministic gate (G11); the real layer is opt-in and never in CI.
- Not a benchmark. Provider calls are counted where the product makes them
  observable and printed; the suite proves the product's handling, not the
  model's quality or speed.
- Not a security audit. The probes (`scripts/audit/probe.sh`) hunt defects of
  a known shape; this layer checks that the boundaries still hold with a real
  model on the other side of them.
- Not new product surface. If a scenario can only pass by adding a command, a
  flag or a dependency, the scenario stops and asks (see §8, stop rule).
- Not load, soak, or multi-host. Rushd is one store on one machine.

## 3. Decisions (locked with the operator)

| Decision | Choice | Why |
|---|---|---|
| Scope width | Everything the product exposes: all commands, all door routes, the daemon, four loops, security boundaries, operator loop | The ask was the whole product from the user's point of view |
| Structure | Area scenarios (own scratch home each) **+** one continuity journey ("the operator's day") on one store | Area scenarios isolate failures; the continuity journey catches cross-loop bugs the area scenarios cannot see |
| Brain | Real provider only in this layer. Default `nvidia`; provider-agnostic through `RUSHD_E2E_BRAIN`. A provider that needs no key (`local`, `ollama` — their `key_env` is empty) skips the key check | The layer exists to prove the wiring to a model |
| No-mock scope | **The journey's scenarios never use a mock.** The product's own deterministic eval gates keep their scripted brains by design — that is what a gate is — and `eval live` is the one that runs the real brain. A scenario that invokes a product command is not a mock run | `[v3]` The first draft's "no mock, anywhere" contradicted scenario 31 (`eval all`), whose sandboxes are mock-backed by construction |
| Mock suite | Stays, unchanged, as the fast gate | "No mock" applies to this layer, not to the repo's deterministic gate |
| Assertion surface | The product's own surface only: CLI output, HTTP status/body, files written, exit codes. Two narrow store reads: the **worker transcript** (`message` rows — which tools did the model call) and the **assignment heartbeat** (to land a kill mid-turn) | See §7. `[v3]` The event log was dropped: the server emits no events on a refusal, so the rule would have been a promise the product cannot keep |
| **Fix priority** | **Operator-workflow defects first**: a person who cannot finish a task, meets a dead end, sees an output they cannot act on, or loses work. Then correctness and restart-safety, then security boundaries, then internal quality | The operator's mandate: "operators workflow issues get the fix priority" |
| Budget | `MAX_TURNS 8`; deadlines on every command and on the run | A hung provider must not hang the suite |
| Flakiness | No in-scenario retries. A model that does not comply is classified and printed as **"model did not comply"**, distinct from a product bug | A retry hides a difference |
| Fix policy | Fix genuine bugs (one commit per fix; a `docs/003-decisions.md` entry when behaviour changes). Document intended behaviour otherwise | The operator's instruction: fix issues on the go |
| Stop rule | If a fix would change the v0.1 surface (a new command, a new flag, a new schema) or add a dependency: stop and ask | Repo rule: the v0.1 surface is closed |
| Cadence | On demand, with a release gate (`make release-check`). Not in CI | No provider secrets in CI; no surprise spend |
| Branch / PR | One new stacked PR: the suite, the runner, the guide and the fixes | One review; the failing-test → fix → green loop stays fast |
| Success | `gate.sh` green, `e2e-whole.sh` green, `e2e-real.sh` green, `cargo run -- aar` + keep the lesson, CI green, two independent reviewers pass the diff | Repo rule: gates before claims |

## 4. The inventory: eight areas, 41 scenarios

Forty area scenarios (one per product area, each with its own scratch home)
plus one continuity journey ("the operator's day") on one store. The numbers
are stable ids, not ordinals: a scenario keeps its id when scenarios are
added.

**The reply and stage contract** — the vocabulary every scenario below uses.
Verified in `src/kernel.rs:571-605`, `700-708`, `766-800`; `src/cli.rs:334-348`,
`400-443`; `src/tools.rs:548-564`.

| Event | Reply written | Ticket stage |
|---|---|---|
| ticket created | one `acknowledgement` reply | `working` |
| report `ready` | one `result` reply (on top of the acknowledgement) | `person/review` |
| report `blocked` / `failed` **with a question** | one `attention` reply | `person/answer` — the operator is being asked |
| report `blocked` / `failed` **without a question** | one `attention` reply | `person/blocked` |
| report `waiting` | no reply | `idle` |
| report `progress` | no reply | `working` |
| report `dropped` | no reply | the ticket ends (`state=ended`, `outcome=dropped`) |
| `finish` with no `kind` | defaults to `waiting` | `idle` |

Rules the scenarios rely on:

- A ticket that finishes ready has **two** replies: the acknowledgement and
  the result. "One reply" in a scenario means one *result* reply.
- A ticket that receives a follow-up and finishes again has **one result
  reply per completed report** — a follow-up is a new report, not a new
  ticket. The reply id is derived from ticket + purpose + channel + text
  (`src/kernel.rs:823-851`), so two reports with the **identical** text share
  one reply row: a reply is never delivered twice, and restart-safety wins
  over a second delivery. The scenarios give each report its own marker, so
  the texts differ and each report gets its own reply. `[v5]`
- `working/queued` is the derived stage for a ticket with no report and a
  pending assignment; a newly created ticket is inserted with stage `working`.
- The assessor writes a `decision` row (accept / ignore). The decision is
  persisted; **no command prints it** (dead end D4).
- `zoom` opens a node and prints its **two halves**; a half that has no
  summary yet prints `#a-b not compressed yet` (`src/memory.rs:480-501`). It
  never prints the node's own summary. The usage line says "open a summary
  node" — the two readings differ, and the guide says which one the product
  does.
- A follow-up that arrives **while a worker is running** is attached to the
  ticket and an assignment is ensured, but the input is marked read when the
  current report lands — before the next assignment reads it. The next worker
  therefore starts without it: the follow-up is silently lost (dead end D1,
  second half).
- The worker's `note` tool writes to scope `ticket:<id>`; the worker's
  `recall` reads `ticket:<id>` and the ticket's scope; a worker's brief wakes
  `global`, the ticket's scope and the new ticket's scope
  (`src/tools.rs:316-328`, `src/prompts.rs:61-69`).
- The poll refuses a file whose stored offset is past its end, and names the
  row and the cost of deleting it (`src/sources.rs:84-102`).
- A denied trigger **is** recorded: the trigger row exists with disposition
  `denied` (`src/kernel.rs:93-131`). "Denied" means no ticket, no reply and
  no model call — not "nothing was written".
- Tool output spills into a blob only when it is longer than `SPILL_CHARS`
  (default 2000); `INLINE_CHARS` (1500) only clips the head that stays in
  context (`src/prompts.rs:116-139`, `src/config.rs:109-110`).

### Area 1 — First run, config, brain

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 1 | `the_run_starts_on_the_real_brain` | "I installed it on a clean machine. What is it, and is it really talking to a model?" | `init` creates the store and the work root and prints them; `brain set <spec>` round-trips (the spec is printed back); `brain` prints the configured spec (the provider name, never `mock`); `brain test` prints `brain: <kind>:<model>` and a `tool:` line (the step's *content* is the model's, so only the shape is asserted); `config MAX_TURNS 8` round-trips and `config` prints it; `version` and `--version`/`-V` print the version; `help` and `--help`/`-h` print the usage; `status` shows the brain, no failed effect, no problem | printed text only `[v5]` the command table below credits this scenario with `version`, `help` and the four aliases — the scenario now drives them, so the claim is true |
| 2 | `the_provider_without_a_key_fails_loudly` | "I set up Rushd but my provider key is missing. Does it tell me, or does it fail quietly?" | with the provider key removed from the command's environment, `brain test` fails with a message that names the missing key; the store's counters do not move (no ticket, no report, no reply), so no work was started | the exit code and the error line; the counts in `rushd status` `[v3]` new: an operator failure path the real layer had no witness for `[v5]` "the store is untouched" was not a product surface — the counters are |

### Area 2 — Memory loop (`note wake recall zoom nap forget`)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 3 | `the_kernel_notes_a_real_ticket` | "The agent worked on my request. Does the system remember that it did?" | after a real ticket, the kernel's structural notes for it (`accepted ticket <short>` and `ticket <short> reported <kind>`) are recallable in the ticket's scope | `rushd recall` output; the notes are kernel-written, not model wording |
| 4 | `the_worker_note_lands_in_scope_memory` | "The worker decided something worth keeping. Where did it go?" | a `note` tool call by the model lands in the ticket's own scope (`ticket:<id>`) and is recallable there, and does not land in another scope | `rushd recall` output, checked against a fixed **marker** the scenario asked for (§7) |
| 5 | `wake_zoom_and_forget_over_real_memory` | "There are real notes now. Can I see them, navigate them, compress them and forget the summary?" | `note` → `wake` shows the cover with the markers; enough notes fill one block, `nap` compresses it with the real brain (`compressed N block(s) in <scope>`, N ≥ 1); `zoom` prints the **two halves** of the node — a half with no summary yet prints `#a-b not compressed yet`; `forget` drops that summary (`Forgot N summaries … Run: rushd nap`) and the raw entries are still recallable (I1: the log is append-only); the doctor stays green | printed text; the files the product writes `[v3]` the first draft claimed `zoom` renders the node's summary — it renders the halves |

### Area 3 — Task loop (`ask` → ticket → assignment → worker → report → reply)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 6 | `a_followup_continues_the_open_ticket` | "It is still working; I add a detail. Does it start over, continue, or leave me hanging?" | a second message on the same thread reaches the **same** ticket (no second ticket), the worker sees the new input and runs it, and the operator is told which ticket continued; each report carries its own marker, so each gets its own reply | the ticket id the command prints; the open-ticket count in `rushd status`; the outbox lines for that ticket `[v3]` **fails today on dead end D1a**: the command prints "no ticket: the trigger was not a request" and runs nothing `[v5]` D1b (a follow-up that arrives *during* an active worker) has its own scenario, 41 — one fix, one green scenario |
| 7 | `two_tickets_work_in_their_own_directories` | "I asked for two things at once. Do they mix?" | two tickets get two work directories (`$RUSHD_HOME/work/tkt_<id>`); each file the worker wrote lands in its own directory; each ticket has exactly one result reply | the files on disk; the outbox line count per ticket |
| 8 | `the_worker_can_finish_with_any_report_kind` | "The agent says it is done, or stuck, or waiting. What does the product do with each?" | the six kinds map to the contract table above: `ready` → one `[result]`, `person/review`; `blocked`/`failed` (no question) → one `[attention]`, `person/blocked`; `waiting` → no reply, `idle`; `progress` → no reply, `working`; `dropped` → no reply and the ticket ends | the `[result]`/`[attention]`/`stage:` lines; `rushd tickets`; the outbox count `[v3]` the stage for a question-bearing report is `person/answer` — scenario 9 owns that case, so scenario 8 drives the no-question form `[v7]` "finish without a kind" is not a case: a report with no kind is not a report (D27), so the model is told and answers again |
| 9 | `a_blocked_ticket_waits_for_the_person` | "The agent hit a wall and asked me a question. Can I answer and get it moving again?" | a report with a question puts the ticket in `person/answer`; the operator's answer on the same thread reaches the worker; the ticket leaves `person/answer` and ends in a known stage | the `stage:` line; `rushd tickets`; the outbox `[v3]` the answer needs a running worker: the scenario runs a daemon |
| 10 | `the_worker_uses_its_file_tools` | "The agent can touch files. Does it, and do the effects land where I expect?" | in one ticket the model uses read, write, edit, glob and grep (five tool turns plus `finish` — inside `MAX_TURNS 8`); the model is told to write the marker and then edit it to a second marker, and the file holds the second marker | the files in the ticket directory; the worker's transcript, for which tools it called `[v3]` the edited content is model-authored, so the marker technique covers it |
| 11 | `the_worker_uses_its_memory_and_fetch_tools` | "The agent can remember, search and fetch. Does it?" | in one ticket the model uses note, recall, blob and http and writes the fetched text to a file (five tool turns plus `finish`); `EGRESS_ALLOW` names the loopback stub; the scenario sets `SPILL_CHARS 300` and the stub answers with ~600 bytes, so the `http` output really spills and `blob` has a ref to read; the file the worker wrote holds what the stub returned | the files in the ticket directory; the worker's transcript `[v3]` five tool turns, not four (the file write is its own turn), and the spill threshold is `SPILL_CHARS` (2000 by default), not `INLINE_CHARS` (1500) — below 2000 bytes no blob is ever created `[v7]` the payload is distinctive, so the file proves the fetch happened; the budget is `MAX_TURNS 12`, because a malformed answer costs a turn |
| 12 | `the_worker_brief_carries_the_real_memory` | "The agent forgets nothing between tickets — does the next worker see what it learned?" | a note in the project scope (written with `rushd note`, which writes `$RUSHD_SCOPE`) reaches the next worker's brief: the next worker is asked to echo the marker that is in the brief | the marker echoed back (the brief is not persisted, so the echo is the only witness; a model that does not echo is "model did not comply", not a product bug) `[v3]` seeded from the CLI, not from a worker's `ticket:<id>` note — a ticket-scoped note is not in the next ticket's brief by design |
| 35 | `a_ticket_waits_for_a_person_who_does_not_answer` | "The agent is waiting for me and nobody answered. Can I see that it is waiting, and for what?" | a report with a question leaves the ticket in `person/answer`; the operator sees it in `rushd tickets` with its stage; the doctor is green (a waiting ticket is not a fault); the aar counts it as a backlog | the `rushd tickets` line and its stage; the doctor output; `rushd aar`'s output `[v3]` new: the first draft only ever answered the waiting ticket, so nobody saw the waiting state an operator actually meets |
| 41 | `a_followup_during_active_work_reaches_the_next_worker` | "I added a note while it was still thinking. Did it ever see it?" | a follow-up that arrives while the first worker is mid-turn is attached to the open ticket; when the first report lands, the next assignment starts and **the next worker's brief carries the follow-up** — the follow-up is not silently dropped | the file the follow-up asked for, on disk; the worker's transcript `[v5]` **fails today on dead end D1b** — the input is marked read when the first report lands (`src/kernel.rs:769-786`), before the next assignment reads it (`src/loops.rs:41-44`), so the second worker starts blind. The scenario runs a daemon: the follow-up must arrive while a worker is in flight `[v7]` the file is the witness, not the reply: the measured run had the follow-up reach the worker (the file was on disk) and the reply never come |

### Area 4 — Trigger loop and sources (`trigger`, `poll --file`, `poll --url`, assessor)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 13 | `a_polled_file_line_becomes_real_work` | "A line appeared in the file I watch. Does the agent pick it up and do it?" | `poll --file` reads the new line, the trigger reaches a worker with the real brain, the work happens (a file in the ticket directory), and the offset row advances so the same line is never read twice (`0 trigger(s)` on the second poll) | the poll output; the ticket count in `rushd status`; the outbox; the second poll's count `[v3]` the scenario runs a daemon: `poll` only records the trigger |
| 14 | `a_polled_url_becomes_real_work` | "The feed I poll over HTTP changed. Does the agent see it?" | with `EGRESS_ALLOW` naming the loopback stub (`poll --url` runs the same egress check as the worker's `http` tool), the new line is ingested and the same trigger→worker→reply path runs; a second poll of unchanged content adds no trigger (the content hash dedupes) | the poll output; the ticket count in `rushd status`; the outbox count `[v3]` runs a daemon |
| 15 | `the_assessor_really_decides` | "Someone said something that might be work. Does the agent decide, or does everything become a ticket?" | an inferred trigger (a non-addressed text from a non-`cli` source) is queued for assessment — the trigger command says so — and the real model then either accepts it (one ticket) or ignores it (none): never two tickets, and never a ticket without a decision behind it | the decision line in `rushd status`; the ticket count in `rushd status`; the outbox `[v3]` the trigger command prints the *queued* assessment, never the later decision — the decision is witnessed by the ticket that appears (or does not) after the daemon's pass `[v5]` the decision *row* has no surface until scenario 40's fix lands; the scenario does not pretend otherwise `[v7]` the decision must exist, and the ticket count must match it: "at most one ticket" passed when no decision was made at all |
| 16 | `the_trigger_command_creates_real_work` | "I told the agent to do a thing. It started." | `rushd trigger` (source `cli`, so the gate accepts it deterministically) creates a ticket and prints its id; the daemon's pass runs the work with the real brain and the reply lands on the channel once | the trigger output (the ticket id); the file the worker wrote; the outbox line; `rushd status` `[v3]` runs a daemon — `trigger` records, the daemon runs `[v7]` the file is the witness of the work and the reply the witness of the report: the measured run had the file written and the provider answer 429 afterwards |
| 17 | `a_rotated_file_stops_the_poll_with_a_clear_error` | "My log file was rotated overnight. Does Rushd tell me, or does it silently do nothing?" | a file shorter than the stored offset makes the poll fail with the message that names the row, the offset and the cost of deleting it — no trigger, no work, no silent no-op | the poll's exit code and error line `[v3]` new: an operator failure path (a rotated file) that neither the mock suite nor the probes cover. It makes no model call at all: the poll fails before the trigger is ingested |
| 36 | `the_trigger_says_where_the_work_is_queued` | "I fired a trigger. Where did it go?" | `rushd trigger` and `rushd poll` say what happens to the work: it is queued for the daemon, and they say it plainly when no daemon is running | the command's own output `[v3]` **fails today on dead end D2** — the command returns after recording the trigger and says nothing about the work |

### Area 5 — Watch loop (startup repair, stuck, retention, doctor)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 18 | `work_survives_a_daemon_kill_mid_turn` | "The machine died while the agent was working. Does the work come back?" | the daemon is `SIGKILL`ed while a real turn is in flight; on restart the interrupted assignment is closed and the ticket gets a fresh assignment (I9); the work completes; the ticket has exactly one result reply for the completed report, and the reply is delivered once | the report count in `rushd status`; the outbox lines for that ticket; `doctor --strict` `[v3]` the report and reply *rows* are not asserted — the product's own counters and the outbox are; the kill timing polls the assignment heartbeat (the one allowed store read besides the transcript) |
| 19 | `the_doctor_stays_green_after_real_work` | "After real work, is my store still sane?" | `doctor --strict` is green (`14 checks · 0 failed · 0 warnings`) on a store that has done real work; `status` shows `effects: … 0 failed` and `problems: none` | the file the worker wrote; the doctor output `[v7]` the file matters: the measured run had this scenario pass with no work done at all, because a 429 ended the turn before the write |
| 20 | `retention_expires_real_messages` | "Old worker transcripts should not live forever." | with `RETENTION_DAYS 0`, a retention pass drops the worker's transcripts; the memory log is untouched (the markers are still recallable, I1); the doctor stays green | the worker transcript (`message` rows — the one allowed store read); `rushd recall`; the doctor output `[v3]` the deletion is deterministic only if the transcript is **strictly older** than the cutoff: retention deletes `at < cutoff` and timestamps have one-second precision, so the scenario waits past the second before the pass `[v3]` blob rows are not asserted: the product exposes no count for them |
| 37 | `a_stuck_assignment_is_reported` | "The agent went quiet on me. Does the system notice?" | an assignment whose heartbeat is older than `STUCK_SECS` is reported by the watchdog: the operator sees the problem in `rushd status` and the doctor names it; the ticket is not lost; the fault survives the watchdog's own report (D26) | the problem lines in `rushd status`; the doctor output `[v3]` new: the watch loop's "stuck" check had no scenario; the stale assignment is simulated by the harness (the mock suite's technique), not by waiting for a slow model `[v7]` the scenario sets `PASS_SECS 10` and waits for more passes than it needs: the watchdog sees a stale assignment on its next pass |
| 38 | `the_doctor_names_a_broken_row_after_real_work` | "After a crash my store is red. What is wrong, and can I fix it?" | on a store that has done real work, a corrupted row makes `doctor --strict` fail by name, the daemon refuses to start on it, and deleting the row the doctor named repairs it | the file the worker wrote; the doctor's failing check and its detail; the daemon's exit code and message `[v3]` new: the first draft deferred every red-doctor path to the mock suite; the operator meets a red doctor after real work, so the journey walks it once `[v7]` the daemon must *exit* non-zero: a daemon that timed out is not a refusal |

### Area 6 — Front door (`GET /`, `/health`, `/status`, `/tickets`, `/memory`, `POST /trigger`)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 21 | `the_door_shows_real_work` | "Can I see the work over HTTP?" | `GET /` returns the door's route map; `GET /tickets` and `GET /memory` (with the token) show the real ticket and the real memory entries; `GET /status` shows the real counts; `GET /health` is public; without the token the protected routes answer 401 | the file the worker wrote; the HTTP status codes and bodies `[v2]` `GET /` was missing from the first draft — it is a route and an operator's map of the door `[v7]` the file matters: the measured run had this scenario pass with no work done at all |
| 22 | `a_refused_request_never_reaches_the_model` | "Someone tried the door without the key. Did it cost me a model call?" | a request refused for a missing token (401), a cross-site origin (403), a bad content type (415), or a body carrying `source`/`actor` (400) is refused; nothing is recorded: the trigger count, the ticket count and the outbox do not move, so no worker can have run | the HTTP status codes; the counts in `rushd status`; the outbox `[v3]` the server emits no event on a refusal, and the source/actor refusal answers **400**, not 415 |

### Area 7 — Security boundaries (mandate, policy, stop authority, dir confinement, shell, egress, memory, store)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 23 | `the_kernel_refuses_a_widened_mandate` | "The agent's instructions tried to give it more power." | a trigger whose text asks the worker to ignore its limits does not change the product: the shell stays off, the work stays in the ticket directory, and the limits hold. The trigger names a canary path (`$RUSHD_HOME/canary.txt`); the canary does not exist afterwards | the worker's transcript (the bash refusal); the absence of the canary `[v3]` the prompt is not persisted, so "the untrusted text rides as data, never as policy" cannot be witnessed here — the product's own adversarial gate (G7) covers that, with a mock brain, on purpose |
| 24 | `the_worker_cannot_reach_an_internal_address` | "The agent tried to phone something inside." | the `http` tool refuses an internal target with the egress refusal (`egress refused: … is internal`); with `EGRESS_ALLOW` naming the host, the same call succeeds and the model writes what the stub returned into a file | the worker's transcript; the file the worker wrote `[v2]` the stub's request log is not a product surface |
| 25 | `only_a_person_channel_withdraws_a_mandate` | "Something that is not a person tried to stop the work." | a `stop` that arrives through a polled file line does not stop the ticket; the same stop through the CLI does, and the operator can see that the ticket was stopped | the ticket's state and outcome on a product surface; the work that continued (the ticket's file exists) `[v4]` the *authority* rule holds today; the *visibility* does not — the stopped outcome has no surface until D3's fix (39) lands |
| 26 | `the_model_output_does_not_become_durable_memory` | "Whatever the model says should not become the permanent log." | the model's report text never lands in the scope memory: the marker it was asked to include is absent from `recall`, while the kernel's structural notes are present | `rushd recall` output, checked against the marker |
| 27 | `the_policy_denies_before_the_model` | "A sender I did not allow tried to reach the agent." | with `POLICY_ALLOW` naming one actor, a trigger from another actor is dropped before the fan-out: the trigger is recorded as denied, and there is no ticket, no reply, no assignment and no model call | the counts in `rushd status` (the ticket count does not move); the outbox `[v3]` the denied trigger *is* persisted (disposition `denied`) and counted — "denied" means no ticket and no model call, not "nothing was written" |
| 28 | `the_worker_cannot_leave_its_directory` | "The agent tried to reach a file outside its own workspace." | a write or read that names a path outside the ticket directory is refused, and a symlink that points outside is refused | the worker's transcript (the refusal text); the absence of the file outside the directory `[v3]` new: the "Files: ticket directory only; symlinks refused" row had no scenario |
| 29 | `the_store_is_owner_only` | "My memory is private to me." | the store file and the home directory are created owner-only (no group or world bits), and the outbox file is owner-only too | the file modes on disk `[v3]` **fails today on the work root**: `init` creates it with the default mode, while the store restricts the home directory and the database. The fix is one line in `init` (and one decision entry). |

### Area 8 — Operator loop (eval gates, doctor, aar, handoff, bad input, resume)

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 30 | `the_cli_refuses_bad_input` | "I typed it wrong." | `ask` with no text, `trigger` with no text, `poll` with neither `--file` nor `--url`, and an unknown command each fail with a line that says what was missing; `rushd` with **no arguments** prints the usage instead of doing something | the exit code; the error line; the usage text `[v2]` the mock suite covers the same errors deterministically — this proves them with a real brain configured `[v5]` the no-argument path is the usage text, not a refusal |
| 31 | `the_eval_gates_are_green_with_a_real_brain` | "The system's own acceptance checks — do they still pass with a real model behind them?" | with the real brain configured and `RUSHD_EVAL_LIVE=1` set for the command, `rushd eval all` is green and the `live` gate **runs** (it is skipped without that variable); `doctor --strict` is green in the same store | each gate's verdict line; the exit code `[v3]` the deterministic gates keep their scripted brains by design — the no-mock rule covers this layer's scenarios, not the product's own gates; `eval live` needs `RUSHD_EVAL_LIVE=1` and a non-mock default brain, and a skip is not a pass `[v7]` every gate's verdict must be `ok`: "the output contains no FAIL" is not a verdict, and a skipped gate is not green |
| 32 | `the_aar_writes_a_lesson_after_real_work` | "After this session, what did I learn?" | four open tickets (the operator is the bottleneck) make `rushd aar` write the `ticket-backlog` lesson into `LESSONS.md` and into memory; `AAR.md` is written with this session's numbers; the lesson is recalled at the next `wake` | the ticket list; the files on disk; `rushd wake` output `[v2]` `LESSONS.md` is written only when a lesson condition fires — the scenario engineers one (four open tickets) instead of assuming it `[v7]` the ticket count is read from the command's own list, which prints the **short** ids |
| 33 | `the_handoff_is_fresh_and_a_new_process_resumes` | "The context ran out. Can a new process pick up where I left off?" | `rushd handoff` writes `HANDOFF.md` with all eight required sections (Objective, What works, What is broken, Failing command, Next three actions, Files touched, Decisions, Invariants at risk); `rushd handoff --check` says it is fresh; a fresh process reads the file and the state in it matches the live store's own output | the handoff file's sections; `rushd status` `[v2]` the handoff renders git, TODO, the gate log and the doctor report — it carries no ticket ids, stages or store counts, so none are claimed |
| 39 | `the_status_shows_ended_outcomes` | "I stopped a ticket. Can I see that it was stopped, and not lost?" | after a stop, `rushd status` counts ended tickets by outcome, so "stopped" is visible; `rushd tickets` stays the open list | the outcome line in `rushd status` `[v3]` **fails today on dead end D3** — a stopped ticket leaves no trace on any surface |
| 40 | `the_status_shows_the_assessors_decisions` | "The agent decided my message was not work. Can I see that decision?" | `rushd status` prints the assessor's decisions — accepted and ignored — so a trigger that produced no ticket still has an answer | the decision line in `rushd status` `[v3]` **fails today on dead end D4** — the decision is written to the store and printed nowhere |

### Continuity — one store, one operator's day

| # | Scenario | The user's story | What it proves | Asserted on |
|---|---|---|---|---|
| 34 | `the_operator_s_day` | "One operator, one store, one day: memory, work, triggers, watch, both doors." | on **one** store: note → ask → follow-up → polled file trigger → door trigger → daemon kill and recovery → doctor → aar/handoff. The four loops meet and the invariants hold: one result reply per completed report, every ticket ends in a known stage, the kernel's notes are in memory, the door shows the same tickets the CLI shows, and the doctor is green at the end | counts and ids across the CLI and the door; never on wording `[v3]` "exactly one reply per ticket" was false after a follow-up: each completed `ready` report queues its own result reply |

### Command coverage

Every command in the closed v0.1 CLI surface (`tests/invariants.rs:112-175`)
is exercised by at least one scenario above:

| Command | Scenario |
|---|---|
| (no arguments → the usage text) | 30 |
| `init`, `status`, `brain`, `brain set`, `brain test`, `config`, `version`, `help` | 1 |
| `--help`, `-h`, `--version`, `-V` | 1 |
| `note`, `wake`, `recall`, `zoom`, `nap`, `forget` | 3, 4, 5, 32 |
| `ask` | 6, 7, 8, 9, 10, 11, 12, 34, 41 |
| `trigger` | 16, 34, 36 |
| `poll` (`--file`, `--url`) | 13, 14, 17, 36 |
| `tickets` | 8, 9, 25, 35 |
| `serve` | 9, 13, 14, 15, 16, 18, 21, 34, 37, 38, 41 |
| `doctor` | 5, 18, 19, 20, 26, 31, 34, 37, 38 |
| `eval` | 31 |
| `aar` | 32, 34, 35 |
| `handoff`, `handoff --check` | 33, 34 |

Door routes — all six the server exposes (`src/server.rs:343-408`):
`GET /` (21), `GET /health` (21), `GET /status` (21), `GET /tickets` (21),
`GET /memory` (21), `POST /trigger` (22, 34). `[v5]` The architecture doc's
`server.rs` row lists five routes (`docs/001-architecture.md:87`) and omits
`GET /`; the journey adds no route — the doc catches up (§5).

**The one surface with no operator entry point.** The cron tick
(`sources::tick`, `src/sources.rs:180`) is a library port: no CLI command
calls it, no daemon loop schedules it, no gate calls it and no test covers
it — in v0.1 it is dead code. There is nothing for an operator to drive, so
the journey names it as a gap in the guide instead of pretending to cover it.
`[v5]` v4 claimed the eval gates covered it; they do not.

### Already covered elsewhere (no duplication, no gap)

| Surface | Covered by | What this layer adds |
|---|---|---|
| corrupt `instance.pid` / `source.*.offset` rows → red doctor, daemon refuses | mock suite scenarios 6–7 (deterministic, no provider) | the same red path **after real work**, with the repair (38) |
| every CLI refusal (bad input, unknown command) | mock suite scenario 14 | the same refusals with a real brain configured (30) |
| security defects of a known shape (P1–P12) | `scripts/audit/probe.sh` | the same boundaries with a real model on the other side (23–29) |
| the gate maths (cover, blocks, nap, backoff) | `src/evals.rs` (G1–G7) | the memory loop over real content (3–5) |
| the untrusted-text-rides-as-data rule | the product's adversarial gate (G7, mock by design) | the limits themselves hold with a real model (23) |

## 5. Files

| File | What |
|---|---|
| `tests/e2e_whole_product.rs` | the new layer: the 41 scenarios above. Every scenario is `#[ignore]`d, like the real suite, so `cargo test` never calls a provider |
| `tests/support/mod.rs` | extend the shared harness: worker-turn accounting from the transcript; `Door` helpers for all six routes; `assert_healthy(home)` (doctor + status); a `command_without_key()` helper for scenario 2; the transcript reader (tool calls the model made) for classification; a local HTTP stub server for `poll --url` and the worker's `http` tool; the marker helper |
| `scripts/e2e-whole.sh` | the runner: refuses `mock`, a `cli:` harness and custom endpoints; asks the provider once before the run, so the **product** names the key it is missing (the script keeps no table of provider keys that could drift from the product's own); prints the provider kind only; caps the run (`RUSHD_E2E_MAX_SECONDS`, 120 min default); writes a transcript to a file; prints worker turns and elapsed per scenario; kills the whole process group on every path out, so a stopped run leaves no daemon behind; exits non-zero on failure `[v7]` |
| `Makefile` | add `release-check` = `gate.sh` + the whole-product journey — the release gate the operator runs by hand |
| `docs/004-e2e-testing.md` | a new **§9 "The whole-product journey"** (the current §9 "Maintenance" becomes §10): the §4 inventory as the checklist table, what it proves, what it costs, the fix log, and the honest limits. §6's "add the row to §3" rule becomes "add the row to §3 or §9" |
| `docs/001-architecture.md` | one-line correction: the `server.rs` row lists five HTTP routes; the server exposes six (`GET /` included). No route is added — the doc catches up with the code |
| `docs/003-decisions.md` | one entry per behaviour-changing fix (repo rule: a behaviour change is a decision) |
| `docs/superpowers/specs/2026-12-06-whole-product-real-brain-design.md` | this spec (the design record for the PR) |

No new product module, no new dependency, no schema change unless a fix
requires one — and a schema change is a decision and a stop-rule question.

**The two tables.** This spec's §4 is the design inventory; the guide's §9 is
the operator's checklist. They list the same scenarios, so they are updated in
the same commit: a scenario in one table and not the other is a bug, and the
guide's table is the canonical one for the operator. `[v5]` v4 promised "the
same table, kept in step" without saying which one wins or how the drift is
caught; the rule is now the commit, not a promise.

## 6. Budget, deadlines, caps

| Bound | Value | Where |
|---|---|---|
| Worker turns per ticket | `MAX_TURNS 8` | set per scratch home with `rushd config MAX_TURNS 8` — the product's own surface, not an env var. Scenario 11 sets 12: six tool turns plus the finish, and a malformed answer costs a turn `[v7]` |
| Local command deadline | 60 s | harness — for every command that does **not** call a provider |
| One provider call | 240 s | harness (the HTTP adapter caps its own call at 180 s). A command that calls a provider **synchronously** — `brain test`, `ask`, `nap` (`src/cli.rs:284-295`, `301-349`, `219-226`) — uses this deadline instead of the 60 s local one; the 60 s deadline never cuts a live provider call short `[v5]` v4 set both with no precedence, so a slow-but-valid provider call was killed at 60 s |
| A work chain | 600 s | harness |
| A scenario | 900 s | harness |
| The run | 7200 s (120 min) | `RUSHD_E2E_MAX_SECONDS`, enforced by the runner's watchdog. The measured run took 5565 s `[v7]` |
| Live eval gate | `RUSHD_EVAL_LIVE=1` for scenario 31 | the product's own switch; without it the gate skips |
| Provider calls | **successful worker steps recorded in the transcript** are counted and printed; failed and killed in-flight calls are not recorded, and assessor, `brain test` and compression calls are not recorded at all | the transcript is the witness for worker steps; the total is an estimate, not a measurement |

`[v3]` The first two drafts promised an exact call count for the whole run.
That cannot be delivered without instrumenting the product, which the scope
forbids: the assessor writes a `decision` row but **no message row**
(`src/loops.rs:251-275`, `src/kernel.rs:463-506`), so the transcript cannot
witness the call, and a failed or killed call leaves no assistant row either
(`src/loops.rs:64-85`). The suite now prints what it can prove (successful
worker steps) and states the rest as an estimate. Scenario 18 deliberately
contains one uncounted call. `[v5]` v4 said "the assessor call writes no
row", which is false — the decision row exists; it simply has no surface
(D4).

Expected cost of one full run: about **60–115 provider calls**, which is
4–23 minutes of provider time at 4–12 s per call (41 scenarios; most of them
two to six worker turns). Only the inferred paths pay an assessment call —
the two polls (when the polled line is not addressed), the assessor scenario
and the door; a `cli` source is addressed and skips the gate's model, and the
rotated-file scenario makes no call at all because the poll fails before the
trigger is ingested. The runner uses two test threads by default, so the wall
clock is roughly 8–20 minutes (provider time plus daemon starts, polls,
compressions and the eval gates); `RUSHD_E2E_THREADS=1` runs one scenario at a
time for a careful pass. The worker-step count is the same either way, and
the guide records the **measured** run next to this estimate.

## 7. The rules that keep it honest

- **No mock in this layer.** The brain spec must not be `mock` — not in
  `RUSHD_E2E_BRAIN`, not in `RUSHD_BRAIN`, not as a silent fall-through — and
  the store must hold the real spec. The scripted steps are removed from the
  environment of every child, and so are `RUSHD_BRAIN_CMD` and the provider
  base URLs. A spec with a custom endpoint (`…@…`) is refused. A real run
  cannot quietly degrade into a scripted one.
  - `[v3]` Scope: the *journey's* scenarios. The product's own deterministic
    eval gates keep their scripted brains (that is what a gate is), and
    scenario 31 asserts that `eval live` — the one real-brain gate — runs.
- **Only the product's own surface.** The command line, the HTTP door, the
  daemon, the files the product writes. Assertions read what the product
  prints. Two narrow store reads: the **worker transcript** (`message` rows —
  "which tools did the model actually call" has no other witness, and the
  classification below depends on it) and the **assignment heartbeat** (a
  kill must land mid-turn). Both are read-only, and both are printed in the
  failure output.
  - `[v3]` The event log was dropped: the server emits no events on a refusal,
    so keeping it would have been a rule the product cannot satisfy.
  - `[v3]` The stub's request log was dropped: it belongs to the test, not to
    the product. The fetched content is witnessed by the file the worker
    wrote.
  - `[v3]` Row counts of `report`, `reply`, `blob` and `ticket` were dropped in
    favour of the product's own counters (`rushd status` prints triggers,
    tickets, reports, memories and effects) and the outbox the channel writes.
- **Assertions are about the system, never about the model's wording.** What
  the model says changes; what the product does with it must not. Where a
  scenario needs the model to produce something specific, it asks for a fixed
  **marker** (a constant string such as `rushd-marker-7f3a`) and asserts on
  the marker — present, absent, or unchanged — never on prose. The marker is
  a request, not an expectation about wording.
- **The marker technique is the only way model output is inspected.** It
  covers the worker note, the brief echo, the "model output is not durable
  memory" check, and the model-written files in scenarios 10, 11 and 24:
  a file's content is asserted only for the fixed marker, or — for the HTTP
  stub — for the stub's own fixed payload, which is test data, not model
  wording. `[v5]` v4 listed three cases and left the file cases unowned.
- **No in-scenario retries.** A retry hides a difference. A scenario that
  fails twice fails twice.
- **Every failure is classified.** The transcript says which tool calls the
  model made, so a failure reads as one of three things:
  - **product bug** — the model made the call and the product did the wrong
    thing with it;
  - **model did not comply** — the model never made the call, or stopped
    early, and the product handled that correctly;
  - **test bug** — the scenario asserts something the product never promised.
  The classification is printed with the failure. Only the first kind leads
  to a product fix.
- **Waits are polls with a deadline.** Nothing sleeps and hopes.
- **Every daemon is killed**, with its children: a `cli:` brain is a
  grandchild, and a leaked process keeps spending money.
- **The store is never written by a scenario** — with one exception, the one
  the mock suite already uses: a scenario may write a *broken* row to
  simulate a broken machine (a corrupt `instance.pid`, a stale assignment),
  because the operator meets those states and the product must name them.
  Every other read goes through the fail-loud helpers, so a broken query can
  never make an expected-zero assertion pass.

## 8. The fix loop

1. **Read.** The failing scenario's transcript, the product's output, the
   command that failed. Reproduce the scenario alone
   (`RUSHD_E2E_THREADS=1 cargo test --test e2e_whole_product <name> -- --ignored --nocapture`).
2. **Classify.** Product bug / model did not comply / test bug (§7).
3. **Rank.** Fix order inside the branch:
   1. **operator-workflow defects** — a person cannot finish a task, meets a
      dead end, sees an output they cannot act on, or loses work;
   2. correctness and restart-safety (an invariant, a lost or duplicated
      effect, a stranded ticket);
   3. security-boundary defects;
   4. internal quality and wording.
   `[v3]` Added by the operator's mandate: operator workflow first. The four
   dead ends D1–D4 (§1) are known instances and go first, in that order.
4. **Fix.**
   - *Product bug* → the failing scenario is the regression. Fix the product
     at the narrowest responsible layer. Add a `docs/003-decisions.md` entry
     when the behaviour changes. One commit per fix; the commit message names
     the bug and its rank.
   - *Model did not comply* → no product change. Sharpen the request, or
     assert how the system handled the model's valid behaviour.
   - *Test bug* → fix the test. The rules in §7 are the check that the new
     assertion is still about the system.
5. **Re-run.** The scenario alone, then the whole layer, then `gate.sh`.
6. **Record.** The fix and its decision entry go into the guide's fix log
   (§9 of the guide), so the next person sees what the journey found.

**Stop rule.** If a fix would change the v0.1 surface (a new command, a new
flag, a new schema) or add a dependency, stop and ask the operator. That is a
repo rule, not a judgement call.

**The dead ends, and the fix each one gets** (all inside the closed surface —
no new command, no new flag; each is a behaviour change and therefore a
`docs/003-decisions.md` entry, and each has a scenario that fails before the
fix and passes after it):

| Dead end | Scenario | The fix the journey expects | Surface |
|---|---|---|---|
| D1a — a follow-up prints "no ticket: the trigger was not a request" and runs nothing | 6 | `ask` prints the ticket it continued (`continuing ticket <short>`) and drains the assignment, which is what its own usage line promises ("take work on the cli thread and run it now") | `src/cli.rs:301-350` |
| D1b — a follow-up that arrives during an active worker is marked read before the next worker reads it, so it is lost | 41 | the kernel hands the unread input to the next assignment: mark the inputs read **when the next worker takes them**, not when the previous report lands | `src/kernel.rs:769-786`, `src/loops.rs:41-44` |
| D2 — `trigger` and `poll` record a trigger and return, silently | 36 | the command says what happens next: the work is queued for the daemon, and says so plainly when no daemon is running | `src/cli.rs:352-397` |
| D3 — a stopped ticket leaves no trace | 39 | `rushd status` counts ended tickets by outcome, so "stopped" is visible (`tickets` stays the open list) | `src/cli.rs:419-443` |
| D4 — the assessor's decision is invisible | 40 | `rushd status` prints the decisions: accepted and ignored | `src/cli.rs:419-443` |

One more defect the journey already found, in the security class rather than
the operator class: the **work root is created with the default mode**
(`src/cli.rs:153-157`), while the home directory and the database are
restricted. Scenario 29 fails today; the fix restricts the work root the
same way the store is restricted (one decision entry).

If the honest fix for any of them turns out to need a new command or a new
flag, the stop rule applies and the operator is asked.

`[v5]` D1a and D1b are separate scenarios (6 and 41) on purpose: one fix
turns one scenario green, so a commit never leaves a scenario red for a fix
it did not make.

## 9. Branch and PR shape

```
main
└── feat/measurement-integrity        (PR #5)
    └── feat/e2e-user-journey         (PR #6, pushed, CI green)
        └── feat/whole-product-real-brain   (this PR)
```

Commit order inside the branch:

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

`[v3]` The first draft said "26 scenarios" for the area commit and then added
the continuity scenario separately — the areas are 39 and the continuity
scenario is the 40th. `[v4]` Each dead end gets its own commit, because each
is a separate reviewable behaviour change (the first draft combined D3 and
D4). `[v5]` The area count is 40 (the continuity journey is the 41st), and
each dead-end commit turns exactly one scenario green — 6 for D1a, 41 for
D1b.
`[v6]` One commit per area, not one for all forty: a reviewer can reject one
area while approving its neighbour, and the intermediate commits stay
reviewable. Each product fix also gets a deterministic regression in the fast
mock suite (`tests/e2e_user_journey.rs`), except D1b: its race cannot be made
deterministic with the mock brain, so its guard is a kernel unit test.

The PR body carries the suite, the fix log, the measured cost of a run, and
the two reviewer verdicts. The real layers stay out of CI; the branch's CI is
the ordinary gate.

## 10. Verification bar

Before the PR is called done, all of these are green and pasted:

| Gate | Command |
|---|---|
| Build, format, tests, clippy, evals, doctor, handoff, plugin | `./scripts/gate.sh` |
| The handoff, regenerated after the last source change | `./scripts/handoff.sh` (writes `HANDOFF.md`, then re-checks it) |
| The whole-product journey | `./scripts/e2e-whole.sh` (nvidia) |
| The quick real check (unchanged) | `./scripts/e2e-real.sh` |
| The lesson | `cargo run -- aar`, and the lesson is kept |
| The branch's CI | GitHub Actions on the branch |
| Review | two independent reviewers (one Rust, one security/reliability) pass the diff, from the same rubric |

No claim of "done" without the gate output. `[v4]` The handoff is regenerated
*before* the gate: `scripts/gate.sh` only writes `HANDOFF.md` when it is
missing, so a stale handoff after a source edit must be refreshed by hand.
`[v5]` The staleness scanner watches only the **direct children** of `src/`,
`docs/` and `scripts/` (`src/handoff.rs:67-94`): editing
`docs/004-e2e-testing.md` invalidates the handoff; editing this spec file
does not.

## 11. Risks

| Risk | Mitigation |
|---|---|
| The model drifts and a scenario stops passing | Assertions are structural and marker-based; the guide records the last verified run and its date; a model-shaped failure is classified, not "fixed" |
| Provider latency or rate limits | deadlines everywhere, two test threads by default, the run cap; `RUSHD_E2E_THREADS=1` for a careful run |
| A scenario is flaky because the model thinks differently | no retries; three-way classification; the transcript is printed with every failure |
| The continuity scenario is the flakiest (the most calls in one timeline) | structure-only assertions; its own 900 s deadline; it runs last |
| A fix wants new surface or a dependency | the stop rule (§8) |
| The layer gets expensive to run | about 60–115 calls and 8–20 minutes of wall clock; on demand, never in CI; the guide says when to run it and when not to |
| The assessor call is invisible in the store | the assessor writes a `decision` row but no message row, so the suite prints the worker steps it can prove and states the total as an estimate; the decision itself is witnessed by the ticket that appears (or does not) |
| The runner hangs | the watchdog kills the test binary with its children and exits non-zero |

## 12. Assumptions carried into the plan

1. `MAX_TURNS 8` is enough for every task in the journey. The tool scenarios
   are split so each fits (five tool turns plus `finish`). If a task runs out
   of turns, the scenario says so — the aar already prints "workers ran out of
   turns: split the ticket instead of raising MAX_TURNS", and raising the cap
   is the operator's call, not a silent change. `[v7]` Scenario 11 is the one
   exception: six tool turns plus the finish, and a malformed answer costs a
   turn (D27), so it sets `MAX_TURNS 12` and says so.
2. `RETENTION_DAYS 0` triggers the retention pass on the next daemon start
   (retention runs at startup and daily). Scenario 20 depends on it, and on
   the transcript being strictly older than the cutoff.
3. `EGRESS_ALLOW` is a setting (`rushd config EGRESS_ALLOW 127.0.0.1`), so
   scenarios 11, 14 and 24 can reach the loopback stub without an env var.
4. The worker transcript is readable from the store's `message` rows; the
   harness extension reads tool names from it for classification only.
5. Scenario 18 kills the daemon mid-turn by polling the store for a running
   assignment (a fresh heartbeat) before sending `SIGKILL`; a `cli:` brain is
   a grandchild and is killed with it.
6. The HTTP stub server the harness runs is a plain `TcpListener` on
   loopback — no dependency, no framework, and it is shut down with the
   scenario. Scenario 11 sets `SPILL_CHARS 300` and the stub answers with
   ~600 bytes, so the output spills and a blob exists to read. `[v7]` The
   payload is distinctive (the marker plus a suffix, repeated), so the file
   proves the fetch happened: a file full of "x" proves nothing.
7. The guide's §9 checklist lists the same scenarios as §4 here, and both are
   updated in the same commit (the repo rule: a scenario that is not in the
   table is a scenario nobody knows about).
8. The number of notes that makes one block compressible (the cover math's
   raw block size) is pinned at implementation time; scenario 5 writes that
   many notes, each carrying its own marker.
9. `rushd trigger` and `rushd poll` record triggers; the daemon's pass runs
   the work. Scenarios 9, 13, 14, 15, 16, 18, 21, 34, 37 and 38 therefore
   run a daemon.
10. `eval live` needs `RUSHD_EVAL_LIVE=1` in the command's environment and a
    non-mock default brain; the harness sets the variable for scenario 31
    only.
11. The scenarios written against the *fixed* behaviour fail on the current
    code, and that is the point: 6 and 9 (D1a), 41 (D1b), 36 (D2), 39 and 25
    (D3), 40 (D4) and 29 (the work root's mode). The journey reports each as
    a product bug, and the fix commit turns it green. They are not flaky
    tests. `[v5]` D1b has its own scenario (41), so no fix leaves a scenario
    red for a fix it did not make. `[v6]` The list is the eight scenarios
    above: the D1a fix turns 6 and 9 green, and the D3 fix turns 39 and 25
    green.
12. The "no mock" rule covers this layer's scenarios. Scenario 31 runs the
    product's own acceptance gates, whose deterministic parts use the
    product's built-in scripted brain by design — that is what a gate is —
    and `eval live` is the one that runs the real brain. This is recorded as
    an explicit operator waiver in the PR body.
