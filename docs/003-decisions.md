# 003 — Decisions

Each decision names the alternatives it beat. A decision changes only by adding
a new entry here.

## D1 — Rust, with exactly two dependencies

**Decision.** One crate. `rusqlite` (bundled SQLite) and `serde_json`. No TLS
crate, no HTTP framework, no async runtime.

**Why.** The kernel must survive harness and vendor churn. A small dependency
surface means the build stays reproducible and the security surface stays
inspectable. `rusqlite` gives durable, transactional state; `serde_json` is the
wire format for every brain and every HTTP route.

**Alternatives.** Python (the original plan: rejected by the user — product
logic must be Rust). `reqwest`/`tokio` (async runtime for one HTTP client:
rejected — `curl` is already on every machine and keeps the crate pure
std). `git2` (VCS access: rejected — shelling out to `git` is enough and keeps
the dependency count at two).

## D2 — One SQLite store, one writer per state

**Decision.** One file, WAL mode, explicit transactions. Each state has one
writer; every external effect is a row committed in the transaction that
decided it.

**Why.** Restart-safety is the product. If the decision and the effect live in
one commit, `kill -9` cannot lose acknowledged work. Splitting state across
files would mean a second failure mode with no payoff at v0.1.

**Alternatives.** One file per concern (easier to inspect, impossible to
commit atomically). An event-sourced log only (readable, but every query
replays; SQLite already is a log with indexes).

## D3 — Memory is an aligned summary tree with scopes

**Decision.** Append-only `memory(scope, seq, day, text)`, aligned power-of-two
`block(scope, lo, hi, text)` summaries, and a budgeted `cover(T, budget)` that
tiles `[0,T)` exactly. Identity is per-scope `seq`. Scopes: `global`,
`project:<name>`, `ticket:<id>`.

**Why.** The summary tree gives a bounded context that keeps the recent past
verbatim and the distant past compressed. Scopes keep unrelated work apart
without a second store.

**Alternatives.** Vector retrieval (needs embeddings, a second dependency, and
loses the "one line, one fact" discipline). Plain logs with a rolling window
(loses the distant past entirely). Inline compression (rejected: it spends
the agent's turn; here compression is an effect off the turn).

## D4 — The kernel writes the structural memory

**Decision.** Ticket accepted, report ready/blocked/failed, watchdog repair and
eval outcome are written by the kernel. The agent only adds what the kernel
cannot know.

**Why.** The agent is the least reliable narrator of its own state. Structural
facts must exist even if the model dies mid-turn. Keeping them out of the
model's hands also keeps the model's turns short.

## D5 — Compression is an effect, not a turn

**Decision.** `note` enqueues a `compress` effect; the worker never compresses
inline.

**Why.** Compression costs model calls. Doing it inside the agent's turn burns
the turn budget and mixes housekeeping with work. As an effect it is durable,
retried, and observable.

**Alternatives.** Inline compression (simpler, but the agent can fail before
the summary exists and the log stays uncompressed). A separate
compressor process (more moving parts, no benefit at v0.1).

## D6 — Deterministic gate, model only for inferred input

**Decision.** Explicit requests are accepted by code. Only ambiguous or
proactive input reaches an assessment model. `policy.allow` denies before any
model call.

**Why.** Most requests are explicit. Paying a model call to decide "yes, do
what was asked" adds latency, cost and a failure mode to the common path. The
gate is also the security boundary: the deny check happens before untrusted
text can reach a model.

## D7 — The model is a pure function behind an adapter

**Decision.** `Brain::step(system, messages, tools) -> Step`. Adapters: mock,
CLI, OpenAI-compatible, Ollama, Anthropic. The kernel owns the loop.

**Why.** Harness-agnostic means the harness cannot leak into the design. A
one-step contract works with a local `opencode run`, a hosted API, or a mock in
a test, with no change to the kernel.

**Alternatives.** Vendor tool-calling protocols (fast, but every vendor change
becomes a kernel change). A full agent SDK (heavy, and it would own the loop
that must stay ours).

## D8 — Tools are explicit, local and bounded

**Decision.** A fixed tool list: bash, read, write, edit, glob, grep, http,
note, recall, blob, finish. File paths are confined to the ticket directory and
symlinks are refused, so a path cannot leave it. Shell output is captured to
files with a hard timeout, a process-group kill and a 4 MB cap; long output is
spilled to a blob with an inline head.

**Why.** The worker is the only component that touches the machine, so its
blast radius must be explicit. Confined paths, bounded time and capped output
turn "the agent might do something wild" into "the agent can only touch its own
ticket directory".

**Alternatives.** A general-purpose shell with no confinement (rejected). A
sandbox per worker (right eventually, heavy now; the ticket directory plus a
timeout is the v0.1 boundary).

## D8a — The shell is host-level and opt-in

**Decision.** `bash` runs host commands, not commands confined to the ticket
directory: a shell can reach anything the user can reach. It is therefore
**off by default** and enabled only by `rushd config ALLOW_BASH true`. Every
use is recorded as an event (`tool.bash`). The file tools remain confined to
the ticket directory regardless.

**Why.** The ticket directory is a boundary for *file* access, not for
*process* access. Claiming otherwise in the docs would be a lie that a user
acts on. An explicit switch keeps the capability available without making it
the default.

**Alternatives.** A container or seccomp sandbox per worker (right eventually,
heavy now; no dependency budget for it at v0.1). Removing `bash` entirely
(rejected: it is the tool workers actually need; the operator decides).

## D8b — Egress is denied to internal targets

**Decision.** Worker HTTP requests and HTTP polling refuse loopback, private,
link-local, CGNAT and cloud-metadata addresses, and refuse redirects and
schemes outside http(s). `EGRESS_ALLOW` adds explicit host exceptions.

**Why.** The kernel's own secrets — the token, the store, the outbox — live on
the loopback interface and in the provider's metadata service. A worker that
can fetch `http://169.254.169.254/` is a worker that can exfiltrate the
credentials that run it.

**Alternatives.** Allowing all egress and trusting the model (rejected: the
model reads untrusted text). A proxy that owns egress (right later, heavier
now).

## D9 — The compaction protocol is mechanical

**Decision.** At 60% of the model's context limit, a harness plugin writes
`HANDOFF.md` from real state, injects it into the compaction context and asks
OpenCode to compact. `rushd handoff --check` fails when the handoff is
missing, incomplete or stale; `make check` runs it.

**Why.** "Write a handoff before compacting" is a rule an agent can forget at
exactly the moment it matters. Measuring the context, writing the handoff and
compacting are mechanical steps, so they live in code and in a gate.

**Alternatives.** Relying on the agent's judgement (advisory; forgotten under
pressure). Manual handoff before compaction (works, but needs a human). A
handoff written by the model (hallucinates state; the Rust generator reads git,
TODO, the gate log and the store).

## D10 — Harness glue is allowed to be JavaScript; the product is not

**Decision.** The plugin under `harness/opencode/` is JavaScript because it
runs inside the OpenCode server. Everything under `src/` is Rust, and no
product logic lives in the plugin: it measures tokens, runs `rushd handoff`,
and calls OpenCode's compaction API.

**Why.** The Rust-only rule protects the product path from dependency drift
and from two implementations of the same rule. The plugin is a thin adapter to
a harness we do not control; it owns no state and makes no decisions.

## D11 — v0.1 surface is closed

**Decision.** The command list, the HTTP routes, the tool set and the
invariants are fixed for v0.1. Improvement goes through memory and the eval
gates, not new features.

**Why.** The system must work as a system first. Every added surface is a new
place for a restart-safety bug, and a kernel that grows features has not
proven its loop.

## D12 — The HTTP door is authenticated and derives the caller

**Decision.** The server binds `127.0.0.1` by default and requires a shared
secret on every route except `GET /health`: the `x-rushd-token` header (or
`Authorization: Bearer`), compared against `RUSHD_TOKEN` or the owner-only
file `RUSHD_HOME/token`. A trigger must be `application/json`, must not carry
`source` or `actor` (the server derives both: `http` / `person`), and a
cross-site request (`Origin` that is not local, or a `Sec-Fetch-Site` that is
not same-origin) is refused even when the token is present.

**Why.** v0.1 is a personal kernel on one machine, but "localhost" is not a
boundary: any page the operator visits can POST to it, and a token in the
body is not a secret. The door must prove the caller knows the secret, and the
caller must not be able to choose its own identity — otherwise any client can
claim to be the CLI and skip assessment.

**Alternatives.** No auth (rejected: it was a CSRF hole and an identity hole).
HTTP Basic auth (works, but the token is not reusable by scripts). A reverse
proxy in front (still the right deployment beyond localhost, but the door must
not be open by default).

## D13 — Providers are rows in one table, not branches in the kernel

**Decision.** The brain provider surface is a table in `src/config.rs`: one
row per provider with `kind`, `dialect`, `default_model`, `default_base`,
`key_env` and `base_env`. The HTTP brain carries the dialect and the key env
var from that row; there is no per-provider branch outside the table. A spec
is `<provider>` or `<provider>:<model>@<base>`; the row supplies defaults.
Dialect `openai` means `/chat/completions`, dialect `anthropic` means
`/messages`. Rows now: `openai`, `ollama` (local, no key), `local` (any local
OpenAI-compatible server, no key), `nvidia` (NVIDIA NIM), `gemini`,
`anthropic`.

**Why.** The kernel must stay model-agnostic: the loop belongs to Rushd and
the model is a pure function behind an adapter. A branch per provider in the
brain made the provider surface grow in two files at once and made every new
provider a small refactor instead of a row. A table keeps the surface
declarative, and the row is the one place where a provider's dialect,
default model, endpoint and key live.

**Alternatives.** A branch per provider (rejected: growth in two files).
A generic `openai-compat:<model>@<base>` with one shared key env (rejected:
no named defaults, and a wrong key would be sent to the wrong host). One
provider table plus a `kind -> key` map in the brain (rejected: the same
facts in two places).

**Consequences.** A provider with a missing key fails loudly instead of
sending an empty bearer token, and the error names `local:<model>@<base>`
for the keyless case. A local provider (`ollama`, `local`) sends no auth
header at all. `default_brain()` picks the first provider with a non-empty
key env: `OPENAI_API_KEY`, then `NVIDIA_API_KEY`, then `GEMINI_API_KEY`,
then `ANTHROPIC_API_KEY`, then a harness on `PATH`, then `mock`; the order
lives in `default_brain`, the models come from the table. The row order of
`PROVIDERS` is load-bearing: it is the provider preference order, so a new
keyed row is picked up without an edit.

A default model can be retired. The table carries a current model, and the row
is one line to fix when a provider retires it. The brain reads the HTTP status,
so a retired model is a failed turn with the provider's reason in the error,
not a silent empty step. The `nvidia` row defaults to
`minimaxai/minimax-m3.1-flash`.

`@base` redirects the provider's key to that host, so a custom base must be
a host the operator trusts with the key. A key is never sent over plain http
to a remote host; loopback is allowed, because that is the local-NIM and
local-server case. The base is parsed the way curl reads it (case-insensitive
scheme, no userinfo, bracketed IPv6), and a base without a scheme becomes
`https` for a remote host and `http` for a loopback server, because curl
would guess http. The parser is stricter than curl: it refuses userinfo, a
URL without a scheme, and the numeric host forms curl would read as an
address. The rule is stricter on purpose, and one parser
(`egress::authority_of`) backs both the egress check and the key rule, so
the two can never disagree about the host of a URL.

Each row has a base env var that overrides the default endpoint:
`OPENAI_BASE_URL`, `OLLAMA_BASE_URL`, `LOCAL_BASE_URL`, `NVIDIA_BASE_URL`,
`GEMINI_BASE_URL`, `ANTHROPIC_BASE_URL`.

The request knobs are part of the row, because they are model-dependent
facts, not adapter facts. `temperature` is omitted for the reasoning models
that answer `400` when it is named (the Gemini 4 and Claude 5 families think by
default), and the `anthropic` row asks for
`max_tokens: 16000`, because Claude 5 thinks before it answers and the
thinking counts against the same budget. A knob that belongs in the body
would otherwise be a per-model branch in the adapter, which is the thing the
table exists to prevent.

The knobs are a group (`temperature`, `top_p`, `seed`, `max_tokens`) because
a model takes them together: the NIM row carries a fixed sampler,
`temperature: 1.0`, `top_p: 0.95`, `seed: 0` and `max_tokens: 16384`, and a
live probe of `minimaxai/minimax-m3.1-flash` accepted every one of them.

A knob the dialect cannot send is refused rather than dropped. The anthropic
body carries `max_tokens` and nothing else, so a row naming another knob
would change the request without saying so; the turn fails with the knob
named instead.

An answer with no text is a failed turn, not a finished one. A 2xx body
without an answer parses as an empty step, which would report work the model
never did; the brain fails the turn instead. The Anthropic reply carries
thinking blocks before the text block, so the text is found by its `type`,
not by its position.

The base is checked before the key is read, and the check is the same one
that builds the URL curl receives: the two cannot disagree about the host a
key would reach. A base is refused when it names no host, carries a query or
a fragment (the endpoint would be appended after the query), carries a line
break (curl would reject the URL and the failure would read as a network
error), or carries userinfo. A base given as empty after `@` is refused: it
would fall back to the hosted endpoint and send the key to a host the
operator never named. A key with a line break in it is refused too, because
the key is written into a curl config file and a newline there would either
break the file or smuggle another directive into it.

## D14 — AAR lessons are counted by rising edge; gauges are not counted

**Decision.** `rushd aar` gives every lesson a closed code and a stable
identity, and counts it in the `kv` table under
`lesson.<scope-length>:<scope>.<code>.<hash>`. A lesson is counted when it
*appears*, not when it is observed: present and not yet active increments the
count and marks it active; present and already active changes nothing; absent
clears the active flag and keeps the count. Codes split in two.
`stale-handoff`, `gate-red`, `ticket-backlog` and `todo-backlog` are episodes,
because a condition can clear and return. `effect-retry`, `stuck-limit` and
`turn-budget` are gauges, because they are cumulative counters that never
clear; counting them would count `rushd aar` invocations, not recurrences.
`gate-red` is keyed by the failing step, not by the failing line, because the
detail changes every time and the step does not.

A lesson that is no longer present is still reported, with its count and the
day it was last seen. The durable memory line gets one entry on the first
sighting, carrying the code so `rushd recall <code>` finds it. `LESSONS.md`
gets one bullet per lesson, keyed by a stable marker and written only when
that marker is not already in the file, so a lost file is rebuilt and a retry
does not duplicate it.

The scope follows the root the command was pointed at, not the directory it
was launched from, and the scope length is part of the key so `project:a` can
never reach the rows of `project:a.b`.

**Why.** The point of the review is to notice what keeps coming back. Appending
the same sentence every run produces a file nobody reads and a number that
measures how often the command was run. A rising edge is the only observable
that means "this happened again", and it needs one bit of state per lesson,
which the existing `kv` table already holds.

**Ordering.** The sample of the world, the counter update and the two file
writes share one `BEGIN IMMEDIATE` transaction: the files are written before
the commit, so a failed write rolls the count back and the next run retries;
the marker check makes the write idempotent, so a crash between the write and
the commit cannot lose a bullet and cannot duplicate one. The transaction also
serialises the file writes, so two concurrent runs cannot append the same
bullet twice.

**Alternatives.** Append every lesson and dedupe by text at read time
(rejected: the duplicate is the bug, and dedupe loses the count). A `lesson`
table with attempts and verdicts (deferred: it needs a schema version, a
doctor invariant and an exposure unit, none of which exist yet). Counting
gauge codes (rejected: the number would equal the number of `aar` runs).

**Cost.** The scope length in the key is a bit ugly in `kv`. A corrupt counter
row fails the run instead of silently resetting to one. A lesson renamed in
the code table starts a new counter; there is no migration path, because there
are no counters in the wild yet.
