# TODO

The v0.1 surface is closed. Items here are gates, defects and known limits, not
features. A capability is only "done" when `make check` proves it.

## Done

- [x] Architecture, invariants I1–I12, acceptance gates G1–G10: `docs/001-architecture.md`
- [x] Memory: append-only log, aligned pow-2 blocks, budgeted cover, wake/recall/zoom/nap/forget
- [x] Kernel: receive, gate, eval, decide, accept, ticket, input, report, reply
- [x] Effects: durable queue, coalescing, backoff, crash requeue
- [x] Worker: isolated directory, bounded tool loop, one report per turn
- [x] Tools: bash, read, write, edit, glob, grep, http, note, recall, blob, finish
- [x] Brain adapters: mock, cli:*, openai:*, ollama, local, nvidia, gemini, anthropic (one provider table)
- [x] Sources: file tail, HTTP poll, cron tick
- [x] Server: `/health`, `/status`, `/tickets`, `/memory`, `/trigger`
- [x] CLI: init, wake, note, recall, zoom, nap, forget, config, brain, ask, trigger, poll, serve, status, tickets, doctor, eval, aar, handoff
- [x] Doctor: invariants I0–I12 with strict mode
- [x] Evals: memory, kernel, effects, e2e, crash, adversarial, live
- [x] Handoff generator in Rust; `rushd handoff --check` hard gate; `make check` wires it
- [x] Compaction protocol at 60% context: the harness plugin writes the handoff and triggers compaction
- [x] Open-source preparation: license, contributing, security, templates, CI, roadmap

## Open

- [ ] Lesson stop rule: if fewer than 3 distinct lesson codes repeat within 60 days of counted lessons shipping, stop at counting rather than building the attempt/verdict loop. Measure on 2027-01-30.
- [ ] Read the handoff after every compaction: `./scripts/context.sh`, then `HANDOFF.md`
- [ ] Windows support: the crate uses Unix process groups and Unix permission bits
- [ ] `memory::pending` scans expected slots with `Vec::contains`; use a set so a large log stays linear
- [ ] `kernel.rs` reads two kv rows leniently: a malformed or unreadable `stopped.*` row counts as
  "not stopped", and a malformed or unreadable `thread_scope.*` row falls back to the default scope.
  Both fail open. `config.rs` reads the `brain` spec leniently too: a malformed spec falls back to
  the default brain, which is a different provider.
  `tests/measurement_integrity.rs` pins the set and the key each read may touch, so it cannot grow;
  fix the fail-open pair when the scope is right.

## Known limits (accepted, not defects to fix now)

- `memory::append` allocates `seq` with `MAX(seq)+1` inside one statement. Under
  concurrent writers on one scope SQLite serialises the writes, so the ids stay
  unique; a `SQLITE_BUSY` is retried by the busy timeout.
- The eval gates set process-wide environment variables (`RUSHD_HOME`,
  `RUSHD_BRAIN`, `RUSHD_MOCK_STEPS`) and serialise against each other with a
  mutex, but other test threads can still observe them. The gates are
  self-contained; the risk is a flaky unit test, not a wrong gate result.
- The worker heartbeat is refreshed around the brain call and after each tool
  call, not during a long tool call: a tool that runs longer than `stuck_secs`
  can still look stale to the watchdog.
- The lenient kv reads that remain are deliberate: an absent **or malformed** setting falls
  back to the default, an unreadable `settings.POLICY_ALLOW` stops nobody (fails closed),
  and an unreadable `schema` row falls back to the `meta` table. The set is
  pinned in `tests/measurement_integrity.rs` by file and by the key each read may touch
  (the scan covers `src/` production code only); a new one fails the build.
- The two kv rows that own the daemon are read strictly, so a corrupt row stops the run
  instead of resetting it (`docs/003-decisions.md`, D17). `doctor` reports them as
  I12; the operator makes sure no other instance is running, then deletes the named pid
  row from the `kv` table. The retention stamp is repaired by the watchdog instead.
  A corrupt file offset stops the poll, not the daemon: the poll reads the offset.
- A strict read may handle its error on purpose only with the marker
  `strict-read: handled:` and a reason next to it, in a comment. One marker covers one
  read (the nearest one on its line, or the next one below it, never a read in another
  function), and the markers are counted per file, so a new escape hatch is a decision
  somebody makes on the record. The guard in `tests/measurement_integrity.rs` refuses
  every other shape, including an inspected error (`.is_ok()`, `.is_err()`, `.err()`) and
  a `?` that only leaves a closure. One false positive stands on purpose: a closure
  that collects the result and propagates it to the caller takes the marker, because
  the scanner cannot see the collection.
- A pass that keeps failing writes one problem row per distinct fault — the identity
  is the code and the reference, and the text is the latest wording, so a message that
  changes refreshes one row instead of writing a new one every attempt. The check and
  the write are one transaction. A pass that works clears the rows it wrote, and the
  clear reads first, so an idle daemon pays no durable write per pass. Both daemons
  record the outcome through `loops::pass_and_record`, so the count does not depend on
  which daemon is running.
