# TODO

The v0.1 surface is closed. Items here are gates, defects and known limits, not
features. A capability is only "done" when `make check` proves it.

## Done

- [x] Architecture, invariants I1–I10, acceptance gates G1–G9: `docs/001-architecture.md`
- [x] Memory: append-only log, aligned pow-2 blocks, budgeted cover, wake/recall/zoom/nap/forget
- [x] Kernel: receive, gate, eval, decide, accept, ticket, input, report, reply
- [x] Effects: durable queue, coalescing, backoff, crash requeue
- [x] Worker: isolated directory, bounded tool loop, one report per turn
- [x] Tools: bash, read, write, edit, glob, grep, http, note, recall, blob, finish
- [x] Brain adapters: mock, cli:*, openai:*, ollama, local, nvidia, gemini, anthropic (one provider table)
- [x] Sources: file tail, HTTP poll, cron tick
- [x] Server: `/health`, `/status`, `/tickets`, `/memory`, `/trigger`
- [x] CLI: init, wake, note, recall, zoom, nap, forget, config, brain, ask, trigger, poll, serve, status, tickets, doctor, eval, aar, handoff
- [x] Doctor: invariants I0–I10 with strict mode
- [x] Evals: memory, kernel, effects, e2e, crash, adversarial, live
- [x] Handoff generator in Rust; `rushd handoff --check` hard gate; `make check` wires it
- [x] Compaction protocol at 60% context: the harness plugin writes the handoff and triggers compaction
- [x] Open-source preparation: license, contributing, security, templates, CI, roadmap

## Open

- [ ] Lesson stop rule: if fewer than 3 distinct lesson codes repeat within 60 days of counted lessons shipping, stop at counting rather than building the attempt/verdict loop
- [ ] Read the handoff after every compaction: `./scripts/context.sh`, then `HANDOFF.md`
- [ ] Windows support: the crate uses Unix process groups and Unix permission bits
- [ ] `memory::pending` scans expected slots with `Vec::contains`; use a set so a large log stays linear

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
