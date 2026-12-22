# Rushd

**Rushd** (رشد, "right growth") is a personal agent kernel written in Rust:
permanent memory, event-driven work, isolated workers, durable effects and a
watchdog, with no harness dependency.

> A single long-lived agent that wakes with its memory, takes work from any
> channel, runs it in an isolated worker, reports back, and repairs itself —
> restart-safe at every step.

Rushd is not a chat UI and not a framework. It is the part underneath one: the
loop belongs to Rushd, and the model is a pure function behind a small adapter.
That means a model change is a configuration change, not a rewrite, and a crash
does not lose work that was already acknowledged.

## Contents

- [Design principles](#design-principles)
- [Architecture](#architecture)
- [Features](#features)
- [Requirements](#requirements)
- [Install](#install)
- [Quick start](#quick-start)
- [Rollback and backup](#rollback-and-backup)
- [Brains](#brains)
- [HTTP API](#http-api)
- [Configuration](#configuration)
- [Security model](#security-model)
- [Development](#development)
- [Project layout](#project-layout)
- [Contributing](#contributing)
- [License](#license)

## Design principles

1. **Harness-agnostic.** No SDK, no vendor tool-call protocol, no daemon the
   harness must host. The kernel loop is ours.
2. **Two dependencies.** `rusqlite` (bundled SQLite) and `serde_json`.
   HTTP brains and CLI brains shell out to `curl` and the installed harness, so
   the crate stays small and transport-agnostic.
3. **One store.** One SQLite file, WAL, one writer per state. Every external
   effect is a row committed in the transaction that decided it.
4. **Restart-safe.** `kill -9` loses nothing that was acknowledged.
5. **A system, not a feature list.** The v0.1 surface is closed; improvement
   happens through memory and the eval gate.

## Architecture

```
                    ┌──────────────────────────────────────────────┐
                    │                 SQLite store                 │
                    │ meta · event · thread · trigger · eval       │
                    │ decision · ticket · subscription · input     │
                    │ assignment · report · reply · effect         │
                    │ session · message · memory · block · blob    │
                    │ kv · problem                                 │
                    └──────────────▲───────────────────────────────┘
                                   │ one writer per state
  Source ──► Trigger ──► Thread ──► gate
  file/http/cron          explicit ─────► Ticket ──► Assignment ──► Worker
                          inferred ──► assess ──► Decision            │
                          denied   ──► drop                           │
                                                                       ▼
  Memory loop ◄── note / recall / zoom ◄────────────────────── Report ──► Reply
  (append-only log + summary tree)                                        │
                                                                          ▼
  Effects drainer ◄── durable rows (nap, reply, assess, repair)       Channel
  Watchdog ──► stuck assignment · effect backlog · tree integrity
```

Four loops share one store:

- **Memory loop.** An append-only log plus an aligned power-of-two summary
  tree, read through a budgeted cover. Recent memories stay verbatim, distant
  ones collapse into one-line summaries. The log is the only truth.
- **Task loop.** `Ticket → Assignment → Worker → Report`. A worker owns a
  directory, a scoped memory and a tool set; it never talks to a human.
- **Trigger loop.** A deterministic gate accepts explicit requests, sends
  inferred input to an assessment model, and drops denied input before any
  model sees it.
- **Watch loop.** Deterministic checks repair stuck assignments, effect
  backlogs, tree holes and orphan tickets.

Architecture, invariants (I1–I11) and acceptance gates (G1–G10) are specified in
[`docs/001-architecture.md`](docs/001-architecture.md). The state machine and
memory contract are in [`docs/002-protocol.md`](docs/002-protocol.md). Every
choice and the alternatives it beat are in
[`docs/003-decisions.md`](docs/003-decisions.md).

## Features

- **Permanent memory** — append-only log, aligned summary tree, budgeted wake,
  regex recall, node zoom, effect-driven compression.
- **Event-driven work** — file tail, HTTP poll and cron sources feed one
  durable trigger path.
- **Isolated workers** — a fresh context and a ticket directory per assignment,
  with a bounded tool loop and exactly one report.
- **Durable effects** — enqueue inside the deciding transaction; execute after
  commit; retry with backoff; requeue on crash.
- **Deterministic gate** — explicit requests skip the model; only ambiguous or
  proactive input is assessed.
- **Watchdog** — detects stuck assignments, effect backlogs and memory holes,
  then repairs them as auditable effects.
- **One provider table** — `mock`, `cli:*`, `openai`, `ollama`, `local`,
  `nvidia`, `gemini`, `anthropic`. A new provider is one row.
- **Invariant doctor and evals** — `doctor --strict` and eight eval scenarios
  (memory, kernel, effects, e2e, crash, adversarial, doctor, live) prove the
  kernel on every run.
- **HTTP front door** — token-authenticated, JSON-only, closed by default.

## Requirements

- A current stable Rust toolchain (edition 2021).
- macOS or Linux. The sandbox uses Unix process groups and permission bits; non-Unix builds fail at compile time.
- `curl` on `PATH` for HTTP brains and the `http` tool.
- An API key only if you use a keyed provider. Local providers need none.

## Install

```sh
cargo build --release
```

Put the binary somewhere on `PATH`:

```sh
make install          # copies target/release/rushd to ~/.rushd/bin/rushd
```

State lives in `~/.rushd` by default. Override it with `RUSHD_HOME` (useful for
tests and scratch instances).

## Quick start

```sh
rushd init                    # create the store and work directory
rushd wake                    # read the memory
rushd note "the store lives in ~/.rushd/rushd.db"
rushd brain set mock          # deterministic brain, no key needed
rushd ask "summarise what you remember"
rushd status
rushd doctor --strict
```

Run the kernel loop (and optionally the HTTP door):

```sh
rushd serve                   # kernel loop only
rushd serve --http 127.0.0.1:8787
```

Take work from a file or a URL:

```sh
rushd poll --file ./inbox.log
rushd poll --url https://example.com/feed --thread feed
```

## Rollback and backup

The store is one SQLite file with WAL sidecars, under `$RUSHD_HOME` (default
`~/.rushd`). Nothing in v0.1 changes the schema, so an upgrade needs no
migration: the new binary opens the old store as it is.

**Before an upgrade** — stop the daemon, then copy the store:

```sh
rushd status                         # is a daemon running?
cp -a ~/.rushd/rushd.db ~/.rushd/rushd.db.backup-$(date +%F)
cp -a ~/.rushd/rushd.db-wal ~/.rushd/rushd.db.backup-$(date +%F)-wal 2>/dev/null || true
cp -a ~/.rushd/rushd.db-shm ~/.rushd/rushd.db.backup-$(date +%F)-shm 2>/dev/null || true
```

**To roll back** — put the previous binary back and start it again:

```sh
make install                         # from the previous tag or commit
rushd doctor --strict                # the store is still the right shape
rushd serve
```

**If the store is the problem, not the binary** — stop the daemon, put the
backup back over `rushd.db`, and run `rushd doctor --strict` before starting
anything. The doctor names the row it objects to (see the I12 detail), and
`docs/003-decisions.md` (D17) says what repairing that row costs: a deleted
`instance.pid` row lets a second instance claim the store, and a deleted file
offset re-reads the file from the start.

## Brains

A brain spec is `<provider>[:<model>[@<base>]]`. The provider table fixes the
dialect, default model, endpoint and request knobs; a model or base in the spec
overrides the default.

| Provider | Dialect | Default model | Key |
|---|---|---|---|
| `mock` | deterministic | — | none |
| `cli:<cmd>` | harness command | installed harness | none |
| `openai` | OpenAI chat | `gpt-6.2-sol` | `OPENAI_API_KEY` |
| `ollama` | OpenAI chat | `llama3.1` | none |
| `local` | OpenAI chat | `llama3.1` @ `127.0.0.1:8000` | none |
| `nvidia` | OpenAI chat | `minimaxai/minimax-m3.1-flash` | `NVIDIA_API_KEY` |
| `gemini` | OpenAI chat | `gemini-4-hydrogen` | `GEMINI_API_KEY` |
| `anthropic` | Anthropic messages | `claude-sonnet-5-5` | `ANTHROPIC_API_KEY` |

```sh
rushd brain set local:qwen2.5@http://127.0.0.1:8000/v1
rushd brain set anthropic:claude-sonnet-5-5
rushd brain test
```

`RUSHD_BRAIN` sets the default without touching the store. If no brain is
configured, Rushd picks the first provider whose key is present; otherwise it
uses a local harness if one is on `PATH`.

## HTTP API

The door binds to `127.0.0.1:8787` by default. Every route except `/health`
requires the shared token, read from `RUSHD_TOKEN` or `$RUSHD_HOME/token`.

| Method | Route | Purpose |
|---|---|---|
| `GET` | `/health` | liveness and version, no token |
| `GET` | `/status` | ticket, eval, trigger, memory and effect counts |
| `GET` | `/tickets` | open tickets |
| `GET` | `/memory` | wake or recall (`?scope=`, `?pattern=`) |
| `POST` | `/trigger` | submit work as JSON |
| `GET` | `/` | route index |

```sh
curl -s localhost:8787/health
curl -s -X POST localhost:8787/trigger \
  -H "x-rushd-token: $RUSHD_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"text":"write the weekly summary","thread":"cli"}'
```

The server derives `source` and `actor`; a request cannot claim to be the CLI or
an allowed sender. Non-JSON bodies are refused with `415`.

## Configuration

```sh
rushd config                       # show every setting
rushd config MAX_TURNS 12          # set one
```

| Key | Default | Meaning |
|---|---|---|
| `WAKE_LINES` | 96 | lines returned by `wake` |
| `ENTRY_CHARS` | 280 | maximum length of one memory |
| `PART_CHARS` / `PART_LINES` | 20000 / 500 | paging for `wake` |
| `NAP_BATCH` | 8 | compressions per drain |
| `MAX_WORKERS` | 2 | concurrent assignments |
| `MAX_TURNS` | 24 | tool turns per worker |
| `STUCK_SECS` | 900 | watchdog threshold |
| `SHELL_TIMEOUT` | 120 | shell tool timeout |
| `INLINE_CHARS` / `SPILL_CHARS` | 1500 / 2000 | inline vs. spilled tool output |
| `PASS_SECS` | 2 | pass interval |
| `MODE` | `auto` | gate mode |
| `REPLY_WORDS` | 100 | reply length cap |
| `ALLOW_BASH` | `false` | enable the shell tool |
| `EGRESS_ALLOW` | `[]` | egress exceptions |
| `POLICY_ALLOW` | `[]` | actors allowed to open tickets |
| `RETENTION_DAYS` | 30 | tool output and transcript retention |

## Security model

Rushd assumes the operator owns the machine, model output is untrusted, and any
fetched text may contain prompt injection.

- The shell tool is **off by default**. When enabled it runs with a cleared
  environment, a scratch directory, a timeout, a process-group kill and an
  output cap.
- Egress is **deny-by-default for internal addresses**: loopback, private,
  link-local, CGNAT, unique-local IPv6 and cloud metadata hosts are refused,
  including numeric and userinfo URL forms that `curl` would read differently.
- The HTTP door is closed by default; the token is compared in constant time and
  the source/actor are derived server-side.
- Files are confined to the ticket directory; symlinks are refused; reads,
  writes and shell output are capped.
- Secrets are read from the environment at call time and never written into a
  prompt or the transcript.
- The store, token and work directories are created owner-only.

Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## Development

```sh
cargo fmt --check
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo run --release -- eval all
cargo run --release -- doctor --strict
```

`make check` runs the full local gate, including the handoff freshness check and
the harness plugin proof. Tests isolate state with `RUSHD_HOME`; they never touch
`~/.rushd`.

The end-to-end suite drives the real binary the way an operator does — the
commands, the output, the failures. Run it with `./scripts/e2e.sh`; the guide
is [docs/004-e2e-testing.md](docs/004-e2e-testing.md).

The same journey against a real model — no mock anywhere — is opt-in, because
it needs a provider and costs money: run it with `./scripts/e2e-real.sh`.

## Project layout

```
src/config.rs    paths, settings, provider table
src/store.rs     schema, transactions, permissions
src/memory.rs    log, summary tree, cover, recall
src/kernel.rs    trigger → decision → ticket → report
src/effects.rs   durable queue and retries
src/loops.rs     worker, passes, watchdog, serve
src/tools.rs     worker tools
src/brain.rs     provider adapters
src/sources.rs   file, HTTP and cron sources
src/server.rs    HTTP front door
src/prompts.rs   system prompts and context assembly
src/egress.rs    deny-internal URL rules
src/doctor.rs    invariant checks
src/evals.rs     acceptance gates
src/handoff.rs   resume-file generator and staleness gate
src/aar.rs       after action review
src/cli.rs       the rushd command
```

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). In short: Rust only, keep the
dependency count at two, add a decision entry for a structural change, and paste
the gate output with the pull request. This project follows the
[Code of Conduct](CODE_OF_CONDUCT.md).

## License

MIT. See [LICENSE](LICENSE). Dependency licenses and attribution are listed in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
