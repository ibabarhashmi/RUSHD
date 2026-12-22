# Changelog

All notable changes to Rushd are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the project does not
use semantic versioning yet, because the v0.1 surface is closed and new
capability arrives through the eval gate, not through version bumps.

## Unreleased

### Fixed
- Non-Unix builds fail at compile time with an explicit platform error instead
  of weakening Unix permission and process-group guarantees (D32).
- Egress checks reject URL userinfo, cover extra internal/reserved/multicast
  ranges, and still pin allowlisted hostnames; curl runs with `-q`, no
  `CURL_HOME`, and a response-size cap.
- The store validates `meta.schema` on open, refuses a nonempty store without
  `meta`, skips repeated DDL/meta writes on an existing store, and fails when
  owner-only permissions cannot be applied.
- The CLI brain runs in its own process group, bounds output, propagates pipe
  read/write errors, and does not wait for descendants holding pipes; tool
  `edit` preserves file permissions and removes temp files on failure.
- A deferred effect is not marked done by its old owner, new payloads reset
  the retry budget, and a full worker pool no longer loses launch work.
- Loop claims are immediate transactions; interrupted assignments for ended
  tickets are not revived; a cancelled worker closes its assignment.
- Worker briefs budget and clip memory per scope, dedupe duplicate scopes, and
  use the thread's scope for assessment.
- Project scopes hash the git root, not the launch subdirectory; CLI `--scope`
  is validated; `nap` accepts block/text and positional scope; `ask` shows
  tickets and replies after assessment.
- Handoff freshness compares full-precision mtimes; AAR writes files only
  after its transaction commits; `wake` exits non-zero when compression is
  missing.
- Corrupt `thread_scope.*`, `stopped.*` and `brain` rows fail loudly instead
  of falling back to defaults; the lenient-read allowlist is down to settings
  and the schema row.
- Egress checks fail closed on DNS failure and pin the checked address for
  curl, closing the DNS-rebinding gap.
- The HTTP door validates the exact local Origin authority, writes the token
  atomically with mode 0600, and returns 500 when `/tickets` fails.
- Handoff freshness tracks nested source files recursively.
- `note` commits its memory row and compress effect in one transaction.
- `memory::pending` uses a hash set; `ENTRY_CHARS`, `PART_CHARS`,
  `PART_LINES` and `NAP_BATCH` are wired to their readers.
- `forget`/`nap` rebuilds the tree in one command again.
- `parse_opts` rejects unknown options and missing values.
- Project scopes include a hash of the canonical root, so equal basenames do
  not collide.
- Malformed timestamps are rejected instead of parsed loosely.
- Worker retries classify transient errors by error code and provider status.
- CI runs gates on `v0.2` as well as `main`.

## v0.2 — 2026-12-09

The whole-product release: real brains end to end, measured, with the guards
that make them safe.

### Added
- Whole-product e2e suites: `tests/e2e_whole_product.rs`,
  `tests/e2e_real_brain.rs`, `tests/e2e_user_journey.rs`, with their runners
  (`scripts/e2e-whole.sh`, `scripts/e2e-real.sh`, `scripts/e2e.sh`) and the
  guide `docs/004-e2e-testing.md`.
- Measurement integrity: a corrupt state row fails loudly. Strict and lenient
  kv reads are pinned by a build-time scanner (`tests/measurement_integrity.rs`).
- Two new doctor invariants (I6, I6b): one running assignment per ticket, each
  showing a sign of life.
- Decision record for the real-brain work: `docs/003-decisions.md`.

### Fixed
- The watchdog's fault survives its own report.
- A malformed model answer is an observation, not a silent finish.
- A count that cannot be read is an error; one count helper everywhere.
- A provider that answers "come back later" is asked again.
- The whole-product runner stops the daemons it started.
- `serde_json` moved to 1.0.157, past three RUSTSEC advisories
  (RUSTSEC-2026-0659, RUSTSEC-2026-0649, RUSTSEC-2026-0650).

## v0.1 — 2026-12-01

The first open-source release: the kernel, complete and gated.

### Added
- Memory: append-only log, aligned power-of-two blocks, budgeted cover,
  wake / recall / zoom / nap / forget.
- Kernel: receive, gate, eval, decide, accept, ticket, input, report, reply.
- Effects: durable queue, coalescing, backoff, crash requeue.
- Worker: isolated directory, bounded tool loop, one report per turn.
- Tools: bash, read, write, edit, glob, grep, http, note, recall, blob, finish.
- Brain adapters: mock, `cli:*`, `openai:*`, ollama, local, nvidia, gemini,
  anthropic — one provider table.
- Sources: file tail, HTTP poll, cron tick.
- Server: `/health`, `/status`, `/tickets`, `/memory`, `/trigger`.
- CLI: init, wake, note, recall, zoom, nap, forget, config, brain, ask,
  trigger, poll, serve, status, tickets, doctor, eval, aar, handoff.
- Doctor: invariants I0–I10 with strict mode.
- Evals: memory, kernel, effects, e2e, crash, adversarial, live.
- Handoff generator in Rust; `rushd handoff --check` hard gate; `make check`
  wires it.
