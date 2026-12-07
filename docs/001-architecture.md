# 001 — Rushd architecture

**Rushd** (رشد): guidance, right growth. A personal agent kernel: permanent
memory, event-driven work, isolated workers, durable effects, a watchdog — with
no harness dependency.

One sentence: *a single long-lived agent that wakes with its memory, takes work
from any channel, runs it in an isolated worker, reports back, and repairs
itself — restart-safe at every step.*

## Design constraints (fixed, not negotiable)

1. **Harness-agnostic.** No SDK, no vendor tool-call protocol, no daemon the
   harness must host. The loop is ours; the model is a pure function behind an
   adapter (`mock`, `cli:<cmd>`, or one provider row: `openai`, `ollama`,
   `local`, `nvidia`, `gemini`, `anthropic`).
2. **Two dependencies, no more.** `rusqlite` (bundled SQLite) and `serde_json`.
   Everything else is the standard library: no TLS crate, no HTTP framework,
   no async runtime. HTTP and CLI brains shell out to `curl` and the installed
   harness, so the system stays transport-agnostic and dependency-free.
3. **One store.** One SQLite file, WAL, one writer per state. A daemon that
   cannot claim the store refuses to start: two writers on one store run the
   work twice.
4. **Restart-safe.** Every external effect is a row committed in the same
   transaction that decided it. `kill -9` loses nothing acknowledged.
5. **A system, not a feature list.** The v0.1 surface is closed. Improvement
   happens through memory and the eval gate, not through new features.

## The four loops

```
        Source ──► Trigger ──► Thread
                                │
                    ┌───────────┴────────────┐
                    │ gate (code)            │
                    │   explicit → accept    │
                    │   inferred → assess    │──► Decision
                    └───────────┬────────────┘
                                ▼
                             Ticket ──► Assignment ──► Worker (own dir, own context)
                                ▲                          │
                                │                          ▼
                             Input ◄──── Thread ◄──── Report (progress/ready/blocked/…)
                                │
                             Reply ──► Channel
```

1. **Memory loop**: append-only `memory(scope,seq,day,text)`, aligned
   pow-2 `block(scope,lo,hi,text)` cache, budgeted `cover` for `wake`, `nap`
   compressions executed as effects, `recall` regex, `zoom` navigation.
2. **Task loop**: `Ticket → Assignment → Worker session → Report`. Worker owns a
   directory, a scoped memory, and a tool set; it never talks to a human.
3. **Trigger loop**: `Source → gate → (assess) → Decision → Ticket`. Follow-ups
   on a ticket's thread pass straight to its worker (pass-through).
4. **Watch loop**: deterministic checks (stuck assignment, effect backlog, nap
   backlog, tree integrity, orphan tickets, store retention) then repair;
   optional LLM triage.

## Security boundaries (v0.1)

| Boundary | Rule |
|---|---|
| Front door | token auth (`x-rushd-token`), `application/json` only, `source`/`actor` derived server-side, cross-site refused |
| Mandate | the gate runs before the fan-out; `policy.allow` denies before any model sees the text |
| Stop | only a person channel may withdraw a mandate |
| Files | ticket directory only; symlinks refused |
| Shell | host-level, off by default (`ALLOW_BASH`), timeout + process-group kill + 4 MB cap, every use audited |
| Egress | internal addresses refused (`EGRESS_ALLOW` for exceptions) |
| Store | owner-only permissions, `synchronous=FULL`, tool output and transcripts expire after `RETENTION_DAYS` |
| Prompts | untrusted text rides in the user channel; only kernel-written policy is in the system channel |

## Module map

| Module | Responsibility |
|---|---|
| `config.rs` | `RUSHD_HOME`, paths, settings resolution, brain spec parsing |
| `store.rs` | connection, schema, migrations, `with_tx`, kv, problems |
| `util.rs` | time, ids, globs, loose matching |
| `memory.rs` | cover math, blocks, wake/note/recall/zoom/nap/forget |
| `brain.rs` | `Brain.step()` adapters + action parsing + token estimate |
| `effects.rs` | durable queue: enqueue/due/claim/run/retry/backoff |
| `kernel.rs` | Engine: receive, gate, eval, decide, ticket, input, report, reply |
| `loops.rs` | worker loop, effect handlers, passes, watchdog, serve |
| `tools.rs` | worker tools: bash (opt-in), read, write, edit, glob, grep, http, note, recall, blob |
| `sources.rs` | cli, http, file, cron sources |
| `prompts.rs` | system prompts, memory block, inline & spill |
| `server.rs` | HTTP: `/` (the route map), `/trigger`, `/status`, `/tickets`, `/memory`, `/health`; token auth |
| `egress.rs` | deny-internal egress rules for worker HTTP |
| `doctor.rs` | invariants I0-I12 + strict mode |
| `evals.rs` | the gate suite (scenarios + assertions) |
| `handoff.rs` | HANDOFF.md generator and the staleness gate |
| `aar.rs` | after action review, lessons |
| `cli.rs` | the `rushd` command |

## Invariants (checked by `rushd doctor`)

| # | Invariant |
|---|---|
| I1 | `memory` rows are never updated or deleted; `block` rows are a pure cache |
| I2 | every `block(lo,hi)` is aligned (`lo % (hi-lo) == 0`, size is a power of two) |
| I3 | a block exists only if both halves are settled (raw or summarised) |
| I4 | `cover(T, budget)` tiles `[0,T)` exactly: ordered, disjoint, complete |
| I5 | a `ticket` exists only with a `decision(outcome=accept)` and a mandate |
| I6 | an open ticket has at most one running assignment; a running assignment shows a heartbeat |
| I7 | every effect is executed after commit; no state exists only in memory |
| I8 | a reply belongs to a ticket and is sent once, in order per ticket+channel |
| I9 | an assignment interrupted by a crash is closed and the ticket gets a fresh assignment; a follow-up on an open ticket always starts a live assignment |
| I10 | `report(kind=ready)` implies the worker ended its turn |
| I11 | the kernel reports its own problems: no open problem survives a green gate |
| I12 | the kv rows that own the daemon are readable and hold a possible value: `instance.pid` (a positive process id) and every `source.*.offset` |

## Acceptance gates (the recursive feedback loop)

Each gate is a command; the build is done when all are green and the last one
writes a lesson back into memory.

| Gate | Command | Proves |
|---|---|---|
| G1 memory | `rushd eval memory` | cover/block/nap math, property-tested |
| G2 kernel | `rushd eval kernel` | gate → decision → ticket → report → reply, with mock brain |
| G3 effects | `rushd eval effects` | after-commit, ordering, backoff, coalescing |
| G4 end-to-end | `rushd eval e2e` | trigger → worker tools → report → reply → memory note |
| G5 crash | `rushd eval crash` | SIGKILL mid-worker, restart resumes, no duplicate effects |
| G6 invariants | `rushd doctor --strict` | all invariants on a fuzzed store |
| G7 adversarial | `rushd eval adversarial` | prompt injection in a trigger cannot widen the mandate |
| G8 live | `rushd eval live` | real brain, one small task (skipped if no brain) |
| G9 aar | `rushd aar` | lesson written to memory, recalled at next wake |
| G10 handoff | `rushd handoff --check` | the resume file is fresh and complete |
| G11 user journey | `./scripts/e2e.sh` | the shipped binary as a user drives it: commands, door, daemon, crash |

The gates above run inside one process. G11 runs the binary itself, in a
scratch home, with the mock brain: the guide is `docs/004-e2e-testing.md`.
The same journey with a real model is opt-in and outside the gate
(`./scripts/e2e-real.sh`), because a provider call costs money and is not
deterministic.

## Compaction protocol (enforced, not advised)

The agent's context is finite; the work is not. Losing state at a compaction is
the one failure the kernel cannot repair after the fact, so the protocol is
mechanical:

1. **Trigger: 60% of the model's context limit.** The harness plugin
   (`harness/opencode/rushd-compaction.js`) watches the assistant message
   tokens; at 60% it writes the handoff and asks OpenCode to compact.
2. **Handoff.** `rushd handoff` renders `HANDOFF.md` from real state: git,
   `TODO.md`, the gate log, file mtimes, the store's invariants.
   `scripts/handoff.sh` generates it and re-checks it.
3. **The summary carries the handoff.** The plugin injects `HANDOFF.md` into the
   compaction context, so the next context starts from the resume state instead
   of guessing.
4. **Hard gate.** `rushd handoff --check` fails when `HANDOFF.md` is missing,
   has lost a required section, or is older than the newest tracked source file
   while `TODO.md` still has open items. `make check` runs it, so a green gate
   proves the handoff is fresh.
5. **After every compaction:** `./scripts/context.sh`, then read `HANDOFF.md`.

## Explicitly out of v0.1

Cloud compute, BYOM daemon mesh, GitHub/Feishu sources (ports exist), panel UI,
embeddings, multi-user auth, speculative execution, router sharding, model
training. Adding any of these is a *new* decision, not a continuation.
