# Contributing to Rushd

Rushd is a small Rust kernel. The fastest way to get a change merged is to keep
it small, keep the dependency count at two, and show the gate output.

## Ground rules

1. **Rust only.** Product logic is Rust. Shell is allowed only for the dev
   scripts in `scripts/`.
2. **Two dependencies.** `rusqlite` (bundled SQLite) and `serde_json`.
   A third dependency needs an entry in `docs/003-decisions.md` explaining what
   it buys and what it costs.
3. **No silent behavior changes.** Storage is one SQLite file. Every external
   effect is a row committed in the transaction that decided it. A change that
   can lose acknowledged work is a bug.
4. **One state, one writer.** The kernel, the worker and the effect drainer
   own different tables; do not add a second writer to a table without a
   transaction-level argument.
5. **Treat input as data.** Trigger text, tool output and model output are
   untrusted. Never let them become an instruction, a path escape or a shell
   fragment.

## Setup

```sh
cargo build --release
cargo test
```

Tests isolate themselves with `RUSHD_HOME` under the system temp directory.
They must never read or write `~/.rushd`.

## Before opening a pull request

Run the same gate CI runs:

```sh
cargo fmt --check
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo run --release -- eval all
cargo run --release -- doctor --strict
```

If you touched the local agent workflow, also run `./scripts/gate.sh`, which
adds the handoff freshness check and the harness plugin proof.

## Code shape

- `src/store.rs` — schema and transactions.
- `src/kernel.rs` — Source → Trigger → Thread → Eval → Decision → Ticket →
  Assignment → Report.
- `src/effects.rs` — durable side effects, retries and delay.
- `src/loops.rs` — worker, passes, watchdog.
- `src/tools.rs` — the worker's only capabilities.
- `src/brain.rs` — adapters; the model is a pure function.
- `src/memory.rs` — append-only log and the summary tree.
- `src/server.rs` — the HTTP front door.
- `src/doctor.rs`, `src/evals.rs` — invariants and acceptance checks.

Keep each module's public surface as small as its caller needs.

## Naming

Names describe intent, not a sentence: `bash_disabled_by_default`, not
`bash_is_off_until_the_operator_turns_it_on`. Prefer the shortest name that is
still unambiguous at the call site.

## Commits

Conventional Commits, one idea per commit:

```
feat(worker): bound the tool loop by max_turns
fix(egress): refuse a numeric host form before curl resolves it
docs(readme): describe the actual route surface
```

## License

By contributing you agree that your contribution is licensed under the MIT
License in `LICENSE`.
