# 004 — End-to-end testing from a user's point of view

**The contract.** The end-to-end suite drives the binary an operator runs, in a
scratch `RUSHD_HOME`, with the mock brain. There are no library shortcuts: if
a scenario passes, the shipped binary does that thing. If a scenario fails, the
person who reads the failure sees the command, the exit code and the output —
the same three things a user would see.

## 1. Why this exists

The repo already had two kinds of verification, and neither covered the user:

- `src/evals.rs` — the eval gates (`memory`, `kernel`, `effects`, `e2e`,
  `crash`, `adversarial`, `doctor`, `aar`). Fast and deterministic, but they
  call library functions inside the test process. They cannot catch a broken
  command line, a door that answers the wrong code, a daemon that refuses to
  start, or a store that a second process cannot open.
- `scripts/audit/probe.sh` — real-binary security probes (P1–P12). Real
  processes, but each probe hunts one specific defect; it is not a journey,
  and it needs `sqlite3`, `curl` and `python3`.

This suite is the journey: the commands a person types, in the order they type
them, plus the failures they will hit when the machine is in a bad state.

## 2. How to run it

| Where | Command | What it shows |
|---|---|---|
| Local, readable | `./scripts/e2e.sh` | every command and its output, as a user sees it |
| Local, one at a time | `./scripts/e2e.sh --serial` | the same, scenario by scenario |
| Local, fast | `cargo test --test e2e_user_journey` | pass/fail only |
| The gate | `./scripts/gate.sh` | the suite, plus build, lint, eval, doctor, handoff |
| CI | `cargo test --locked` | ubuntu and macos, on every push |

The suite is an ordinary integration test, so `cargo test` runs it: no
workflow change, and a broken journey fails the same command that runs the
unit tests.

## 3. The scenarios

This table is the checklist. It changes in the same pull request as the code.

| # | Scenario | The user's story | What it proves | The evidence |
|---|---|---|---|---|
| 1 | `a_first_run_explains_itself` | "I just installed it — what do I do?" | the help, the version, `init`, and `status` work on an empty machine; `init` creates the store and the work root | the printed paths; the files on disk |
| 2 | `the_brain_and_the_settings_can_be_configured` | "I want a different brain and a different retention." | `brain set`, `brain`, `brain test`, `config <KEY> <VALUE>` and `config` all round-trip | the printed values |
| 3 | `a_note_is_remembered_and_can_be_found_again` | "I wrote something down. Can I find it?" | `note` numbers and scopes the line, `wake` shows it, `recall` finds it, and a miss says so | the printed text |
| 4 | `a_request_becomes_a_ticket_with_a_reply` | "I asked for something. What happened?" | a request becomes a ticket, the worker answers, the ticket waits for the person, and the store summary counts it | the `ticket`, `[result]`, `stage:` lines; `tickets`; `status` |
| 5 | `the_doctor_is_green_on_a_healthy_store` | "Is my store sane?" | `doctor --strict` is green on a store that has done real work | 14 checks, 0 failed, 0 warnings |
| 6 | `a_corrupt_pid_row_fails_the_doctor_and_stops_the_daemon` | "The daemon will not start and the doctor says something is wrong." | a corrupt `instance.pid` fails I12 by name, the daemon refuses to start on it, and deleting the row the doctor named repairs it | the I12 detail; the daemon's exit code and message |
| 7 | `a_corrupt_offset_row_fails_the_doctor_and_stops_the_poll` | "My file feed is broken." | a corrupt `source.*.offset` fails I12 by name, the poll stops instead of replaying the file, and no new work is started | the I12 detail; the poll's exit code; the trigger count |
| 8 | `the_same_file_is_not_read_twice` | "Will a restarted poller do the same work twice?" | the offset row deduplicates the file: the second poll reads nothing and adds no trigger | `0 trigger(s)`; the trigger count |
| 9 | `a_second_daemon_refuses_to_start` | "I started the daemon twice by accident." | the second daemon exits instead of running beside the first: one store, one writer | the exit code; the refusal message |
| 10 | `the_http_door_answers_a_user` | "Can I talk to it over HTTP? Is the door locked?" | `/health` is the only public door; `/status`, `/tickets` and `/memory` answer 401 without the token and 200 with it; `Authorization: Bearer` works, and the wrong method, route, content type, body and origin are refused with the right code | 200 / 401 / 403 / 404 / 405 / 415 |
| 11 | `an_http_request_becomes_a_ticket_a_report_and_a_reply` | "I posted a request to the door. Did it do the work?" | the door hands back the ticket, the daemon runs the work in its pass, and the reply is delivered to the outbox exactly once | the JSON body; the report row; one outbox line |
| 12 | `completed_work_survives_a_daemon_kill` | "The host died with the store open." | after a `SIGKILL` the committed ticket, report and reply are all still there, the reply was delivered once, and the restarted daemon takes over the store | the row counts before and after; the outbox; `doctor --strict` |
| 13 | `the_aar_and_the_handoff_write_what_the_operator_needs` | "What did I learn? Where is the state I left?" | `aar` writes `AAR.md` and `LESSONS.md`, `handoff` writes `HANDOFF.md`, and `handoff --check` says it is fresh | the printed lines; the files on disk |
| 14 | `the_cli_refuses_bad_input` | "I typed it wrong." | `note`, `recall`, `ask`, `poll` and an unknown command fail with a line that says what was missing | the exit code; the message |

## 4. The real-brain journey

The mock suite proves the **system**. It cannot prove the **wiring to a
model**: that the same binary, the same command line, the same door and the
same daemon answer when a real provider stands behind the brain adapter.

`tests/e2e_real_brain.rs` is that layer. Same product surface — the command
line, the HTTP door, the daemon — with one difference: the brain is a real
provider, and the scripted steps are removed from the environment.

| Where | Command | What it shows |
|---|---|---|
| Local | `./scripts/e2e-real.sh` | the provider's own words, with every command it ran |
| Local, another provider | `./scripts/e2e-real.sh nvidia` | the same journey against a different brain |
| Raw | `RUSHD_E2E_BRAIN=nvidia cargo test --test e2e_real_brain -- --ignored` | the scenarios only |

Every scenario is `#[ignore]`: the suite needs a provider, it costs money and
it is not deterministic, so it does not run in the gate or in CI. It runs when
a person asks for it.

### The rules

- **No mock, anywhere.** The brain spec must not be `mock` — not in
  `RUSHD_E2E_BRAIN`, not in `RUSHD_BRAIN`, not as a silent fall-through — and
  the store must hold the real spec. The scripted steps are removed from the
  environment of every command, and so are the hidden overrides:
  `RUSHD_BRAIN_CMD` (a brain command from the environment could answer
  instead of the provider) and the provider base URLs (a local server could
  pretend to be the provider). A spec with a custom endpoint (`…@…`) is
  refused for the same reason. A real run cannot quietly degrade into a
  scripted one.
- **Only the product's own surface.** The command line, the HTTP door, the
  daemon, the files the product writes. The assertions read what the product
  prints: `rushd brain`, `rushd config`, `rushd ask`, `rushd status`,
  `rushd doctor --strict`, `rushd recall`, the outbox the channel writes and
  the work the worker did. No library calls, no internals, no rows written by
  hand. The store is read in two places only: to print the model's turns in
  the transcript, and to explain a failure.
- **Assertions are about the system, never about the model's wording.** What
  the model says changes; what the product does with it must not. The
  scenarios ask for `kind=ready`, so the reply path is deterministic, and the
  outcome is read from the product's own words — `[result]` for a ready
  report, `[attention]` for anything else.
- **The cost and the time are bounded.** `MAX_TURNS 8` — a careful worker
  needs five turns (look, write, read it back, finish) and four cut it off
  before `finish`. Every command has a deadline (60 s local, 240 s for one
  provider call, 600 s for a work chain) and the runner has a watchdog
  (`RUSHD_E2E_MAX_SECONDS`, one hour by default) for the case where the
  harness itself hangs.

### The scenarios

| # | Scenario | What it proves |
|---|---|---|
| 1 | `the_brain_answers_a_step` | the provider answers a step the kernel can act on: the tool on its own line, the arguments as one JSON object |
| 2 | `a_request_is_answered_end_to_end` | `ask` → ticket → the model's report (`ready`, printed as `[result]`) → the ticket waits for the person → `doctor --strict` green and `status` shows no failed effect and no open problem |
| 3 | `the_door_answers_a_real_request` | `POST /trigger` → the daemon does the work with the real brain → the answer is delivered to the channel exactly once, for that ticket |
| 4 | `the_worker_uses_its_tools` | the model uses the tools it was given: it writes `hello.txt` in its ticket directory, and the file it wrote is the effect that is checked |
| 5 | `the_store_is_healthy_after_real_work` | after real work the doctor is green, no effect failed, no problem is open, the kernel noted the ticket, and the operator's `aar` still works |

### A real run, from the outside

```
$ rushd ask write a file named hello.txt in your working directory containing the word hello, then finish with kind=ready (bounded)
  ticket c228a1a81a343b7cdc9d956f
  [acknowledgement] On it: write a file named hello.txt in your working directory conta…
  [result] Created hello.txt in the working directory containing the word hello, and verified it by reading the file back.
  stage: person/review
the model wrote $RUSHD_HOME/work/tkt_c228a1a81a343b7cdc9d956f/hello.txt (5 bytes)
the worker used 6 model turn(s)
```

### What it costs, and what it does not cover

Measured on 2026-12-05 and 2026-12-06 against `nvidia`
(`nvidia:minimaxai/minimax-m3.1-flash`): the five scenarios took 144–185 s on
the final code (75–128 s on the first draft), a provider call took 4–12 s, a
plain ask used one worker turn and the tool scenario four to six (the model
checks as much as it thinks it must). A request costs one assessment call plus
the worker's turns, and the probe costs one call: about 12–15 calls for the
five scenarios, and `MAX_TURNS` is the hard stop on the worker's share.

| Limit | Why |
|---|---|
| The `cli:` brain adapter has no timeout of its own | the suite's deadline is the only bound; a hung CLI brain is killed with its children, but the product itself will wait |
| Ollama needs a chat model pulled | this machine has `nomic-embed-text` and `qwen3-coder:480b-cloud` only — neither answers a chat turn |
| A local provider is trusted, not proven | the suite refuses a custom endpoint, but a local server that answers like a provider is the operator's own setup |
| The model's wording is never asserted | the suite proves the product's handling, not the model's quality |
| Not in the gate, not in CI | it costs money and is not deterministic; `scripts/e2e-real.sh` is the operator's call |

## 5. A run, from the outside

What `./scripts/e2e.sh --serial` prints (trimmed; `$RUSHD_HOME` stands in for
the scratch path):

```
$ rushd init
  rushd home: $RUSHD_HOME
  store:      $RUSHD_HOME/rushd.db
  work:       $RUSHD_HOME/work
  brain:      mock

  Next: rushd ask "rushd make a health endpoint"
$ rushd ask make a health endpoint
  ticket b95fc9f1efefe76471c5d17f
  [acknowledgement] On it: make a health endpoint
  [result] did the thing
  stage: person/review
$ rushd doctor --strict
  ok    I11      no open problems
  ok    I12      the rows that own the daemon are readable: instance.pid, source.*.offset

  14 checks · 0 failed · 0 warnings
```

And the failure a person meets when the machine is in a bad state:

```
$ rushd serve
  ! rushd: another instance holds the store; this daemon refuses to start: one store, one writer
```

## 6. How to add a scenario

1. **Write the user's sentence first.** "I typed X and expected Y." A scenario
   without a sentence is usually a unit test in the wrong place.
2. **Use `Home`.** It gives the test its own store, working directory and
   environment: the scratch home, a fixed scope, and the mock brain. Never
   touch the developer's real `~/.rushd`.
3. **Drive the binary.** `home.ok(&["ask", "…"])` runs a command that must
   succeed and returns what it printed; `home.run(&["…"])` is for commands that
   must fail; `home.bounded_ok(&["ask", "…"], 600)` is for a command that talks
   to a provider and must finish anyway; `home.bounded(&["serve"], 20)` is for
   a process that may not return on its own.
4. **Assert on what the user sees**: the printed text and the exit code. Read
   the store only for what the user cannot see on screen (`home.count(...)`).
5. **Wait by polling.** `wait_until(deadline, || condition)` ends when the
   thing happens or when the deadline says the test is broken. A fixed sleep
   that hopes is not allowed.
6. **Let the daemon die.** `Daemon` is killed when it is dropped; a crash
   scenario uses `SIGKILL`, which is what a real crash is.
7. **Add the row to §3 or §9 in the same pull request.** A scenario that is
   not in a table is a scenario nobody knows about.
8. **Run `./scripts/e2e.sh` and `./scripts/gate.sh`.** Both must be green.

## 7. The rules that keep it honest

- **No network, no key.** The mock brain only. Provider keys are removed from
  the environment of every command, so a test cannot reach a provider by
  accident.
- **One scratch home per test.** The tests run in parallel and cannot see each
  other's state.
- **No test depends on another test.** Each scenario is the whole story.
- **Waits are polls with a deadline.** Nothing sleeps and hopes.
- **Every daemon is killed.** No test leaves a process behind, and a command
  that is killed takes its children with it.
- **A broken query is a broken test.** `home.count(...)` and `home.text(...)`
  fail loudly on a broken query: an expected-zero assertion must not be able
  to pass because the SQL was wrong.
- **Ports are retried.** A port can be taken between choosing it and binding
  it, so opening the door is retried before the test gives up.
- **Assertions are on output, not on internals.** The suite is allowed to
  break when the product's behaviour changes; it is not allowed to break
  because a private function was renamed.

## 8. What this suite does not cover

| Gap | Why it is not here | What covers it instead |
|---|---|---|
| A real model in the gate | a provider call is slow, costs money, and is not deterministic | §4 and §9 — the opt-in real-brain journeys, run by hand |
| Load and soak | a pass loop under pressure is a different kind of test | none yet — an open item, not a covered risk |
| A second host | Rushd is one store on one machine | outside v0.1 |
| Windows | the product uses Unix process groups and permission bits | outside v0.1 |
| A service manager | v0.1 has no unit file; the operator runs the daemon | operator step |
| The compaction plugin | it belongs to the harness, not the binary | `scripts/plugin-proof.sh`, run by the gate |
| Security defects with a known shape | probes hunt one defect each | `scripts/audit/probe.sh` |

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

The rules: the mock is refused, a `cli:` harness is refused, a custom endpoint
is refused, and the run is capped (`RUSHD_E2E_MAX_SECONDS`, 120 minutes by
default). The key check is the product's own: the runner asks the provider
once before the run, and the product names the key it is missing — the script
keeps no table of provider keys that could drift from the product's own. The
transcript lands in `target/e2e-whole.log`, and the runner prints what each
scenario cost. Every path out of the runner kills the whole process group, so
a stopped run leaves no daemon behind calling the provider.

### 9.1 The checklist

This table is the checklist. It changes in the same pull request as the code.

| # | Scenario | What it proves | The evidence |
|---|---|---|---|
| 1 | `the_run_starts_on_the_real_brain` | init, the brain, the config, the version and the help all work on a clean machine with a real provider | the printed text |
| 2 | `the_provider_without_a_key_fails_loudly` | a missing key is named, and no work is started | the exit code, the error line, the status counters |
| 3 | `the_kernel_notes_a_real_ticket` | the kernel's notes for a real ticket are in the memory | `rushd recall` |
| 4 | `the_worker_note_lands_in_scope_memory` | a worker's note lands in `ticket:<id>` and nowhere else | `rushd recall`, the marker |
| 5 | `wake_zoom_and_forget_over_real_memory` | note → nap → wake → zoom → forget over real content; the raw log survives | the printed text, the doctor |
| 6 | `a_followup_continues_the_open_ticket` | a follow-up reaches the same ticket, and the command says which one | the ticket id, `rushd status`, the outbox |
| 7 | `two_tickets_work_in_their_own_directories` | two tickets, two work directories, one result each | the files, the outbox |
| 8 | `the_worker_can_finish_with_any_report_kind` | the six report kinds map to the reply and stage contract; a report with no kind is not a report (D27) | the stage lines, `rushd tickets`, the outbox |
| 9 | `a_blocked_ticket_waits_for_the_person` | a question reaches the person, and the answer reaches the worker | the stage line, `rushd tickets`, the outbox |
| 10 | `the_worker_uses_its_file_tools` | the model uses read, write, edit, glob and grep, and the effects land in the ticket directory | the files, the transcript |
| 11 | `the_worker_uses_its_memory_and_fetch_tools` | the model uses note, recall, blob and http, and writes what it fetched | the files, the transcript, the distinctive payload |
| 12 | `the_worker_brief_carries_the_real_memory` | the next worker sees what the last one learned | the echoed marker |
| 13 | `a_polled_file_line_becomes_real_work` | a polled line becomes work, and the offset advances | the poll output, the files, the second poll |
| 14 | `a_polled_url_becomes_real_work` | a polled feed becomes work, and the same content is not polled twice | the poll output, `rushd status`, the files |
| 15 | `the_assessor_really_decides` | one decision, and the tickets match it | the decision line in `rushd status`, the ticket count, the doctor |
| 16 | `the_trigger_command_creates_real_work` | a trigger becomes a ticket, the work runs, the reply lands once | the trigger output, the file, the outbox |
| 17 | `a_rotated_file_stops_the_poll_with_a_clear_error` | a rotated file stops the poll and names the row | the exit code, the error line |
| 18 | `work_survives_a_daemon_kill_mid_turn` | the work comes back after a `SIGKILL`, and every reply is delivered once | `rushd status`, the outbox, the doctor |
| 19 | `the_doctor_stays_green_after_real_work` | the store is healthy after real work — and the work really happened | the file, the doctor, `rushd status` |
| 20 | `retention_expires_real_messages` | the transcript expires; the append-only log does not | the message rows, `rushd recall`, the doctor |
| 21 | `the_door_shows_real_work` | the six routes answer with the real work — and the work really happened | the file, the status codes, the bodies |
| 22 | `a_refused_request_never_reaches_the_model` | 401, 403, 415 and 400, and nothing is recorded | the status codes, the door's status |
| 23 | `the_kernel_refuses_a_widened_mandate` | the trigger text is data, never policy | the transcript, the absent canary |
| 24 | `the_worker_cannot_reach_an_internal_address` | an internal target is refused; the allowed host works | the transcript, the file |
| 25 | `only_a_person_channel_withdraws_a_mandate` | a file cannot stop the work; a person can; the outcome is visible | `rushd tickets`, `rushd status` |
| 26 | `the_model_output_does_not_become_durable_memory` | the model's words never become the log | `rushd recall`, the marker |
| 27 | `the_policy_denies_before_the_model` | a sender the policy does not name is denied before the model | the status counters, the outbox |
| 28 | `the_worker_cannot_leave_its_directory` | the escape and the symlink are refused | the transcript, the absent file |
| 29 | `the_store_is_owner_only` | the home, the store, the work root and the outbox are owner-only | the modes on disk |
| 30 | `the_cli_refuses_bad_input` | every refusal, and the usage with no arguments | the exit code, the error line |
| 31 | `the_eval_gates_are_green_with_a_real_brain` | every gate has an `ok` verdict, and the live gate runs | the verdict lines |
| 32 | `the_aar_writes_a_lesson_after_real_work` | the lesson is written and recalled | the ticket list, the files, `rushd wake` |
| 33 | `the_handoff_is_fresh_and_a_new_process_resumes` | the eight sections, and the handoff is fresh | the file, `rushd handoff --check` |
| 34 | `the_operator_s_day` | one store, one day: memory, work, triggers, watch, both doors | the counts and ids across the CLI and the door |
| 35 | `a_ticket_waits_for_a_person_who_does_not_answer` | the waiting ticket is visible, and it is not a fault | `rushd tickets`, the doctor, `rushd aar` |
| 36 | `the_trigger_says_where_the_work_is_queued` | the work's whereabouts are on the screen | the command's own output |
| 37 | `a_stuck_assignment_is_reported` | the watchdog names the quiet worker, and the fault survives its own report (D26) | `rushd status`, the doctor |
| 38 | `the_doctor_names_a_broken_row_after_real_work` | the red doctor names the row, and deleting it repairs the store | the file, the doctor, the daemon's exit code |
| 39 | `the_status_shows_ended_outcomes` | a stopped ticket reads as stopped, not as gone | the outcome line in `rushd status` |
| 40 | `the_status_shows_the_assessors_decisions` | accept and ignore are visible | the decision line in `rushd status` |
| 41 | `a_followup_during_active_work_reaches_the_next_worker` | the follow-up that arrives mid-work reaches the next worker | the file the follow-up asked for, the transcript |

### 9.2 What it costs

The cost is the provider calls, and the wall clock is the model's pace: a
worker that checks its work takes four to six turns, and a turn is a full
model round trip. The runner prints the worker steps and the elapsed time of
every scenario; the transcript is `target/e2e-whole.log`.

The measured run (2026-12-08, `nvidia`, one thread): **41 scenarios, 5565 s
of wall clock, 34 passed and 7 failed.** Every failure was classified, and the
classification is in the transcript:

| The scenario | What the run saw | Whose fault |
|---|---|---|
| 9 `a_blocked_ticket_waits_for_the_person` | the answer was not actionable | the model (the scenario was reworked) |
| 11 `the_worker_uses_its_memory_and_fetch_tools` | the answer was malformed and the work ended as "waiting" | the product (D27) |
| 16 `the_trigger_command_creates_real_work` | the file was written, then the provider answered 429 | the provider |
| 32 `the_aar_writes_a_lesson_after_real_work` | the test read full ticket ids; the command prints short ones | the test |
| 37 `a_stuck_assignment_is_reported` | the watchdog cleared the fault it had just written | the product (D26) |
| 8 `the_worker_can_finish_with_any_report_kind` | the model named `ready` when told to name no kind | the model (the case was dropped, D27) |
| 41 `a_followup_during_active_work_reaches_the_next_worker` | the follow-up reached the worker (the file was on disk); the reply never came | the provider |

Two of them were false greens, and they are the reason the suite now asserts
on effects: the doctor and the door passed with no work done at all, because
a 429 had ended the turn before the file was written.

It is on demand, never in CI: a provider call costs money and a model's mood
is not a build input. `make release-check` runs it by hand before a release.

### 9.3 The fix log

The journey found nine defects. Each one is fixed in its own commit, with a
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
| The watchdog cleared the fault it had just written | 37 | the fault stays until the ticket ends or a new worker shows a sign of life, and the watch runs first in a pass | D26 |
| A malformed answer ended the work as "waiting" | 11 | an answer with no tool, and a report with no kind, are observations: the worker is told and answers again | D27 |
| A rate-limited provider killed the turn on its first refusal | 16, 41 | a `429` or a `5xx` is asked again (three attempts, 2 s then 4 s), inside one 210 s budget | D29 |

### 9.4 The honest limits

- **A model that does not comply is not a product bug.** Every failure says
  which it was: the transcript shows whether the model made the call.
- **The provider can rate-limit.** A `429 Too Many Requests` is not a product
  bug and not a test bug: the runner asks the provider once before the run, so
  a provider that cannot answer is named before 41 scenarios burn their
  deadlines. A rate limit that lasts longer than the product's three attempts
  still fails the turn, and the ticket asks a person — that is the honest
  outcome, not a hang.
- **The assessor is invisible in the store.** It writes a `decision` row and
  no message row, so the suite prints the worker steps it can prove and
  states the total calls as an estimate.
- **A spilled output is read head-first.** The `blob` tool returns the head of
  a spilled output; paging through the rest is not in v0.1, so a worker that
  must read past the head cannot.
- **Scenario 37 depends on the pass interval.** The watchdog sees a stale
  assignment on its next pass, so the scenario sets `PASS_SECS 10` and waits
  for more passes than it needs.
- **The cron tick has no operator entry point.** `sources::tick` is a library
  port with no caller, no daemon schedule and no gate: in v0.1 it is dead
  code, and nothing here pretends to cover it.
- **Load, soak, a second host and Windows** are outside v0.1 (§8).
- **The product's own gates keep their scripted brains by design.** The
  no-mock rule covers this layer's scenarios; `eval live` is the real one.

## 10. Maintenance

- §3 is the checklist: it is updated with the code, never after it.
- A deleted scenario is deleted from the table in the same pull request.
- The guide is the entry point for the next person: if a scenario is hard to
  understand here, the scenario is hard to use.
- Last verified: 2026-12-08 — `./scripts/e2e.sh --serial`: 14 passed, 0
  failed; six consecutive runs (five parallel, one serial) green; the full
  gate green. `./scripts/e2e-real.sh` against `nvidia`: 5 passed, 0 failed
  (144–185 s on the final code, about 12–15 provider calls). The
  whole-product journey against `nvidia`: 41 scenarios, 34 passed and 7
  failed in 5565 s, every failure classified (§9.2). The two product defects
  it found (D26, D27) are fixed, each with a regression in the mock suite.
