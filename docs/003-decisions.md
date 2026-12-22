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
`project:<name>-<root-hash>`, `ticket:<id>`. The root hash is a short key of
the canonical repository path, so two checkouts with the same basename do not
share memories.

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

## D15 — A dependency bump is recorded, not waved through

`Cargo.toml` pins `rusqlite = { version = "0.43", features = ["bundled"] }` and
`Cargo.lock` resolves `rusqlite` 0.43.0 with `libsqlite3-sys` 0.40.0. The bump
came from dependabot PR #4 (commit `e6ce4d4`, 2026-12-01, merged as `91634fd`
on 2026-12-02) with no entry here, which left the dependency record out of
date.

**What upstream changed.** 0.42.0 (2026-11-11) fixed a use-after-free in
`Session::apply`, a memory leak when registering a collation or function with
an invalid name, and a panic in a zero-argument deterministic scalar function.
0.43.0 (2026-11-15) fixed three more use-after-free paths
(`ChangesetIter::start_strm`, `Connection::column_metadata`,
`Filter::in_values`), rejected empty or comment-only SQL, and fixed a panic on
short `TEXT` timestamps.

**What it means here.** Rushd calls `Connection`, `Error`, `Transaction` and
`params`, and none of those paths changed. It calls none of the APIs the
upstream fixes touch, so the honest claim is narrow: the bump moves rusqlite's
own code forward and brings the SQL-rejection hardening. The bundled SQLite
did **not** move: `libsqlite3-sys` 0.39.1 already bundled SQLite 3.54.1, and
0.40.0 bundles the same 3.54.1. The gate ran green on the merged commit
`91634fd`: 157 tests, `eval all`, `doctor --strict`.

**Why a bump needs an entry.** D1 allows exactly two dependencies. A version
bump of an existing dependency is not a third dependency, but it still moves
the SQLite bindings underneath the store, so it gets the same treatment as a
new one: the version, what upstream changed, what this code base actually
calls, and what the gate said.

**Alternatives.** Pinning 0.41.1 to keep the old bindings (rejected: it leaves
a stale dependency record and leaves out the SQL-rejection hardening).
Vendoring SQLite (rejected: D1 and D2).

**Cost.** The bindings move from 0.41.1 to 0.43.0 while the bundled SQLite
stays at 3.54.1. Behaviour changes in the binding layer can surface as new
query errors; the gate covers the paths this code base exercises.

## D16 — Every lesson code has a verdict: check, not gated, or gauge

A lesson that nothing checks is a note. This entry is the mapping from lesson
code to the thing that would catch it. It is documentation only: no code
changes with it, because `doctor --strict` fails on any warning and the gate
runs `doctor` against the live store, so a backlog warning would turn the
gate red in normal operation.

| Code | Kind | Verdict | What enforces it |
|---|---|---|---|
| `stale-handoff` | episode | check | `rushd handoff --check`, wired into `make check` |
| `gate-red` | episode | check | `scripts/gate.sh` writes `FAIL <step>` into `target/gate.log` |
| `ticket-backlog` | episode | not gated (still counted) | nothing; an open ticket queue is normal operation |
| `todo-backlog` | episode | not gated (still counted) | nothing; an open TODO list is normal operation |
| `effect-retry` | gauge | never counted (D14) | nothing |
| `stuck-limit` | gauge | never counted (D14) | the gauge itself counts nothing; while a stuck fault is open, I11 holds the release gate red |
| `turn-budget` | gauge | never counted (D14) | nothing |

"Check" means a command today catches it. "Not gated" means nothing catches
it, and the lesson is still counted, still written to memory once, and still
listed in `LESSONS.md` (D14). "Gauge" means the number is cumulative and
never counted as a recurrence (D14). The `stuck-limit` gauge counts the
*open* stuck faults — one per ticket, cleared when the ticket is no longer
stuck — so its number is a picture of now, not a tally of the past; it stays
a gauge because counting it as a recurrence would count `rushd aar` runs
rather than faults, and the fault itself is already gated by I11.

No code carries a "loop candidate" verdict, and that is a result rather than an
omission. The promotion condition is three distinct episode codes repeating
within sixty days of counted lessons shipping, measured on 2027-01-30. Until
that measurement exists there is nothing to promote.

**The next step, recorded here so it is not lost.** When the doctor prints
these verdicts, the decision to surface or withhold a lesson must be one
closed Rust enum with a single recording site, so a new path that surfaces a
lesson cannot ship without declaring its verdict. The doctor must also report
the share of decisions taken without the information the verdict needs; that
share is expected to be zero, and a doctor invariant can hold it there.

**Why.** Every row names either the command that catches the lesson or states
plainly that nothing does. The empty loop-candidate column is evidence for the
stop rule, not a gap in the table.

**Alternatives.** Doctor warnings for the backlog codes (rejected: they make
the daily gate red). A `lesson` eval gate (deferred: it needs the same
measurement as the doctor output).

## D17 — A corrupt kv row fails loudly, and the store says so

`store::kv_get` folds "the key is absent", "the row is not valid JSON" and
"the row holds the wrong type" into one answer. For a row that owns state,
that means a corrupt row reads as absent and resets the state. Two rows own
state: the file-tail offset (`source.<path>.offset`) and the instance pid
(`instance.pid`). A third row, the retention stamp (`retention.last`), is a
schedule hint.

**The rule.** A strict read (`kv_get_strict`, `kv_get_i64_strict`,
`kv_get_u64_strict`) tells those three answers apart and names the key in the
error. The three rows above are read strictly. Every lenient read that
remains is written down in `tests/measurement_integrity.rs` with its reason
and the key it reads, and that test fails if a new lenient read appears, if a
lenient read touches a new key, or if a strict read drops its error. A key
built with `format!` is pinned by its format string, so a reader that changes
the row it reads changes the list; a read whose key is not a literal at all is
pinned as `<computed>`.

**The guard reads the shape, and one marker is the escape hatch.** A scanner
cannot prove what a piece of code means, so the guard accepts the shapes it
can verify — the error is propagated with `?`, or handed back by a `match`,
`if let` or `let … else` arm — and refuses everything else. A `?` that only
leaves a closure, a result bound to `_`, an `Err` arm that returns a default,
an inspected error (`.is_ok()`, `.is_err()`, `.err()`) and a panic are all
refused: an inspected error is a boolean, and a boolean can be used as the
default the strict read was meant to prevent. The arm must *be* the return —
`return Err(e)` or `Err(e)` at the start of the arm body — because an error
returned in one branch of an arm and dropped in the others is dropped. The
one legitimate swallow, the retention repair below, carries the marker
`strict-read: handled:` with its reason next to it: an explicit, greppable
decision that a reviewer can see, rather than a loophole the scanner cannot
judge.

**The rules, in full.** The guard finds its subjects by shape, so a new name
cannot slip past a list of names:

- A *strict site* is any call whose name ends in `_strict`. A wrapper around a
  strict read must carry the same suffix, so its call sites are checked too:
  a wrapper that folds the error at its call site is the same hole as folding
  it at the read.
- A function that *hands the value it read to its caller* — the read is the
  tail expression, or the value is returned unchanged — is a violation. The
  caller would hold a value beside an error, and could keep the value and drop
  the error, which is the silent reset this decision removes. A function that
  *uses* the value (`.is_some()`, a parse, a comparison) returns something
  else, and its caller cannot keep a row it never got.
- A `?` that only leaves a closure, or an async block, is refused: it leaves
  that block, and the caller of the block never sees the error.
- The folding methods include `or`, `or_else`, `map_or` and `map_or_else`:
  `reader(…).or(Ok(0))?` propagates a value the reader never produced.
- The `Err` arm must be the match's *own* top-level arm. An `Err` pattern
  nested in another arm's body belongs to that body's match, so picking the
  first `Err` in the block would read a nested match as if it were this
  match's arm.
- A lenient read is pinned by its **second argument** — the key — and the key
  must name itself: a literal, or a `format!` whose format string is a
  literal. A key built from anything else is `<computed>`, and a computed key
  may not be allowlisted: the allowlist has to name the row, and a key that
  comes from somewhere else names no row at all.
- The SQL scan reads the SQL text: raw strings count, quotes and
  qualifications are normalised (`"kv"`, `main.kv`, `main . kv` are the same
  table), an expression over the value column counts (`length(v)`,
  `json_extract(v, …)`), and a table assembled at run time counts, because the
  value column may be the one that is read. The only query the scan allows is
  the query inside the four canonical readers in `store.rs`; a wrapper that
  reads the value column behind them is still caught.

**What the guard cannot see.** It reads the source, not the program: a
closure that collects the result and propagates it to the caller
(`closure-collect-propagate`) is handled by the code but not by the scanner,
so it takes the marker, with a reason. A macro that builds the call at
expansion time is not a shape the scanner can read. A marker with a real
reason is still a human decision: the guard checks that the marker exists,
covers one read and names a reason — it cannot check that the reason is
true. The guard is a floor, not a proof: what it proves is that the *named*
shapes are refused and that every new lenient read, new key or new escape
hatch has to be written down.

**The marker rules, in full.** The marker must live in a comment — a marker
inside a string literal is text, not a decision. The reason is the rest of
that comment's line, so the comment terminator (`*/`) can never be mistaken
for a reason and a marker with no reason does not work. A marker covers
exactly one read — the nearest one on its line, or the next one below it, but
never a read in another function — so it cannot bless a second, unhandled
read in the same statement. The markers are counted per file and pinned in
`HANDLED`, so a new escape hatch is a decision somebody makes on the record;
the pin is a count and not an identity, because a marker moves when the code
around it moves, and a pin that breaks on a moved line trains people to
delete the pin instead of the read.

**A row that reads but cannot be right stops the daemon.** A strict read
tells "absent", "malformed" and "wrong type" apart, but a row that *is* the
right type can still hold a value that cannot be true. Two rows do:

- `instance.pid` holds a process id. A pid that is not positive is not a
  process id: the row is corrupt. The claim refuses it instead of overwriting
  it, because overwriting it would make the corruption disappear and let a
  second instance claim the store. The doctor calls it unreadable, so
  `doctor --strict` and `rushd serve` agree.
- `source.<path>.offset` holds a byte offset. An offset past the end of the
  file means the file was rotated or truncated, or the row is wrong — and the
  store keeps no state that tells those apart. The poll stops and names the
  row: a reset re-reads the file from the start and starts work that already
  ran, which is the replay this decision removes.

**One store, one writer, enforced.** A daemon that cannot claim the store
refuses to start instead of running passes beside the instance that owns it:
two writers on one store run the work twice. The HTTP daemon claims the store
before its pass thread starts, so a corrupt pid stops it before it can run
anything. The refusal is an error, not a warning: a daemon that keeps running
without the claim is the double-execution hazard the claim exists to prevent.

**The three rows fail differently, on purpose.**

- `instance.pid` and `source.<path>.offset` are *state*. An unreadable pid
  could let a second instance claim the store and requeue a live instance's
  running effects, so the run fails and the daemon refuses to start. An
  unreadable offset could re-ingest a whole file and start work that already
  ran, so the poll fails.
- `retention.last` is a *schedule hint*. "When did retention last run" is not
  state that must not be lost: an unreadable stamp means "we do not know", so
  retention runs now, the stamp is rewritten, and a
  `watchdog.retention.repaired` event records the repair. Failing the pass
  instead would leave the store growing without bound and write a new problem
  row every pass. The stamp is rewritten *before* the work below it, so a
  failure in the retention pass cannot make the repair repeat for ever, and
  the repair and its record are written in one transaction, so a crash between
  them cannot lose the record. Each corruption episode is recorded once per
  instance.

**Why the doctor knows, and why it does not know everything.** A store that
holds a corrupt state row must not report itself healthy: `rushd serve` would
refuse to start while `doctor --strict` said everything was fine, and the
release gate would stay green. Invariant I12 reads the same two rows strictly
and fails, naming the key, so the gate sees what the daemon refuses to start
on. It also fails when the rows cannot be listed at all: a row that cannot be
read is not a healthy row, and skipping it would hide the fault. The
retention stamp is deliberately *not* in I12: the daemon repairs it in-band,
so gating on it would hold the release gate red for a row the system fixes by
itself. The check names the rows it covers, because a check called "the rows
that own state" would invite the belief that it covers every state row, and
`stopped.*` and `thread_scope.*` are read leniently on purpose (see
`TODO.md`).

**The repair is one deliberate step, and the instruction differs per row.** A
repair that guesses (delete the row, reset the counter) can destroy the state
the row was protecting. The doctor names the row and says what to do about
that row: deleting a live `instance.pid` restores exactly the double-execution
hazard this decision removes, so the instruction says to make sure no other
instance is running first, and it does not offer to set a value by hand,
because a hand-set pid is a guess about which instance is running. Deleting an
offset row re-reads the file from the start, which is deduped by byte offset
but can replay work on a rotated file, so the instruction says to set a valid
offset when the operator knows it.

**What the operator sees, and what stays local.** The key of an offset row
carries the path the operator chose to tail, so the error, the doctor detail
and the generated handoff carry that path. The store is owner-only, no HTTP
route exposes the doctor output, and the value of a row never appears in an
error — only its key and the kind of fault.

**A repeated fault is one row, and a fault that is over is cleared.** A pass
that keeps failing now writes one problem row per distinct fault instead of
one row per pass: the old shape filled the table at the pass rate (~43k rows
a day at the default cadence), and the open-problem count measured the clock
rather than the fault. The identity of a fault is the code and the reference
— the thing that failed — and the text is its *latest wording*, so a fault
whose message changes (a provider answer, a path) refreshes one row instead
of writing a new one every attempt; two effects that fail the same way are
two faults, because their references differ. A *pass* fault uses the constant
reference `runtime`, so a pass whose message varies every attempt still
writes one row; the row then carries the latest wording of the last failure.
The check and the write are one
transaction, so two writers cannot both see an empty table and both write the
row. A pass that works clears the rows it wrote: a fault that is over must not
hold the release gate red, and a fault that comes back writes a fresh row with
a fresh time, so the operator can see that it returned. The clear reads
first and writes only when a row is there, because an idle daemon must not
pay for a durable write on every pass.

Both daemons record the pass outcome through the same `loops::pass_and_record`
path, so the worker loop and the HTTP serve loop cannot disagree about what
a pass means: one of them writing a problem row and the other not would make
the open-problem count depend on which daemon is running. The clear is by
code, not by instance: `instance.pid` is the single-writer claim on the
store (one daemon owns it), so a row another instance wrote cannot be open
under this store, and clearing by code cannot reach across instances.

**A fault names one thing, and only that thing clears it.** The `stuck`
family is one row per ticket: a ticket that stalls again refreshes the row
it already has, so the table cannot grow at the incident rate. When the
assignment is no longer running it cannot be stuck, so that ticket's row is
cleared — and only that ticket's row, because the fault names its reference.
The `effect` family is one row per effect identity (kind and key), and a
recovered effect clears its own row when it completes. A fault that is over
must not hold the release gate red, and a fault that comes back writes a
fresh row with a fresh time, so the operator can see that it returned.

**Alternatives.** Keeping the lenient reads (rejected: the silent reset is
the bug this removes). Repairing the rows on read (rejected: a guess that
destroys state). A `rushd repair` command (deferred: new CLI surface, and
v0.1 is closed; the doctor names the row and `sqlite3` can delete it).
Repairing the file offset in-band like the retention stamp (rejected: the
offset is state — it says how far the file was read — and a rotated file can
replay work, so the failure stays loud; the doctor tells the operator what a
deleted offset costs).

**Cost.** A store with a corrupt `instance.pid` no longer starts until an
operator repairs the row; a store with a corrupt file offset no longer polls
(it is the poll that reads the offset, not the daemon); a second daemon on the
same store now refuses to start instead of running beside the first. The
error names the key, the doctor names the key and the precondition, and the
event log records the retention repair. One asymmetry is deliberate: the
retention stamp is rewritten *before* retention runs, so a failure in the
retention pass leaves the stamp valid and the next pass waits for the daily
window instead of retrying at once. The failure is still recorded as a
problem row, and the window is bounded, but a store whose retention keeps
failing will retry retention once a day rather than once a pass.

**The guard is a floor, and it costs lines.** The scanner is a source
reader, so it is the largest file in the repository: about 2,300 lines of a
test, against roughly 900 lines of product code in the change. That is the
honest cost of a rule that refuses to guess, and it is paid in the test
suite, not in the shipped binary. If the guard ever grows past the point
where a reviewer can hold it in their head, the cheaper answer is a smaller
guard with a named false positive, not a bigger one.

## D18 — A follow-up continues its ticket, and says so

**Decision.** A message that reaches an open ticket on the same thread
continues that ticket: `rushd ask` prints `continuing ticket <short>` and runs
the work, instead of saying "no ticket: the trigger was not a request".

**Why.** The person is in the middle of a task. A command that drops the
follow-up leaves the task running without the detail that was added, and the
operator cannot tell a dropped message from a finished one.


## D19 — A report marks only the inputs its worker took

**Decision.** `kernel::report` takes the ids of the inputs the worker read
and marks only those read. An input that arrived while the worker was running
stays unread, and the next assignment starts with it in the brief. The next
assignment is started for **any** outcome that leaves the ticket open, not
only `ready`.

**Why.** The brief is the only place the worker's instructions live. An input
marked read before a worker has seen it is an instruction that was delivered
and dropped: the ticket finishes without it and nothing says so. The same rule
covers a blocked report: the ticket stays open (I9), and the person's answer
must not sit unread with no worker to take it.

## D20 — A trigger says where the work went

**Decision.** `rushd trigger` and `rushd poll` print one line about the work
they queued: the daemon that will run it, or that no daemon is running and the
work is waiting for one. The daemon's pid row is read strictly (D17): a
corrupt row fails loudly instead of being reported as "no daemon".

**Why.** A trigger that records a row and returns in silence is a work item
nobody owns. The operator has to know whether the work is running, waiting, or
lost.

## D21 — The status shows the outcomes of the ended tickets

**Decision.** `rushd status` prints the ended tickets by outcome, so a ticket
that was stopped reads as "stopped" and not as "gone".

**Why.** "The ticket is not in the list" and "the ticket was stopped" are
different facts, and only the second one tells the operator what happened.

## D22 — The status shows the assessor's decisions

**Decision.** `rushd status` prints the decisions by outcome (`accept`,
`ignore`), so a message the assessor refused still has an answer on the
screen.

**Why.** A trigger that produced no ticket looks like a lost trigger. The
decision is the answer; it was stored and printed nowhere.

## D23 — The work root is owner-only

**Decision.** `rushd init` restricts the work root to the owner, like the
store and the home directory.

**Why.** The work root holds what the worker writes: tool output and the files
the model produced. The store was private; the directory beside it was not.

## D24 — Data at rest is owner-only, and a deleted row is erased

**Decision.** `rushd init` restricts the work root; the store opens with
`secure_delete` and an in-memory temp store; the handoff, the AAR and the
lessons are written owner-only; a child process never inherits the door token
or the brain-command override, and curl never inherits a provider key.

**Why.** The store holds the model's prompts and the tools' output, and the
work root holds the files the worker wrote. `DELETE` alone leaves those bytes
readable in the database's free pages, and SQLite's default temp store writes
query spills to `/tmp`. A `cli:` harness or a helper process has no business
seeing the door's shared secret either.

## D25 — A closed set is an enum, not a string

**Decision.** The wire format a provider speaks (`Dialect`) and the outcome a
worker reports (`ReportKind`) are enums. The code holds the enum; the store
and the wire keep the name.

**Why.** A report kind was a bare string at every call site, so the compiler
could not tell `ReportKind::Ready` from a typo, and an unknown kind was
caught at runtime, after the worker had already finished its turn. The enum
makes the illegal states unrepresentable: the kind is checked where it is
parsed, not where it is used.

## D26 — A fault lasts until the work is over, not until the row is gone

**Decision.** The watchdog's `stuck` fault stays until the ticket ended or a
new worker shows a sign of life, and the watch runs first in a daemon pass.

**Why.** The watchdog reports a quiet worker and ends its assignment. The next
pass then saw "no running assignment" and cleared the fault, so the operator
saw a stuck worker for one pass only — and the release gate stayed green while
the work was stuck. The fault is about the *ticket*, not about the assignment
the watchdog happened to end. The watch also ran after the effects, and an
effect that asks the provider (a compression) could hold the pass for the
provider's whole deadline: the operator heard about a quiet worker minutes
late, or not at all. The watch is cheap, so it goes first.

## D27 — A malformed answer is an observation, not a silent finish

**Decision.** An answer that names no tool, and a report that names no kind,
are observations: the worker is told what was wrong and gets another turn. The
policy half of the prompt names the kind in its `finish` example.

**Why.** The whole-product run found a worker that answered `finish` with no
kind. The kernel read the missing kind as "waiting" and ended the work: the
ticket went idle, the operator saw a quiet ticket, and work that was never
done looked like work that was handed back. Two things made it easy to get
wrong. The parser turned any answer that named no tool into a `finish`, so a
malformed answer could not be told apart from a real report; and the prompt's
`finish` example showed no kind, so a model that copied the example produced
exactly the answer the kernel could not read. A missing kind now says what is
missing and the worker still has turns to answer again. A worker that never
answers ends as a visible failure ("turn budget exhausted"), never as a silent
"waiting".

## D28 — A count that cannot be read is an error, everywhere

**Decision.** The aar, the CLI status and the door's status read their
counters through `store::count` and propagate the error. The door answers
`500` when it cannot count; the CLI and the aar fail. No counter is a silent
zero.

**Why.** `store::count` was introduced so that one place reads a count and a
count that cannot be read is an error — but the aar kept a closure of its
own that folded a broken query into zero, and the two status surfaces did the
same. A store that could not be counted therefore showed "0 tickets" and "0
reports" instead of saying it was broken. These are the screens an operator
reads when something has gone wrong: a zero they invented is worse than a
failure, because it says "nothing happened" when the truth is "I could not
look".

## D29 — A provider that says "come back" is asked again

**Decision.** The HTTP brain retries a call the provider answered with `429`
or `5xx`: up to three attempts, waiting 2 s and then 4 s. A refusal (`401`,
`404`), a malformed answer, a local disk failure and a timeout are final.
Every attempt together stay inside one budget (210 s), and one attempt may
not outlive what is left of it.

**Why.** The whole-product run hit `429 Too Many Requests` twice in one
afternoon, and each time the turn died on the first refusal: the worker
reported a brain error, the ticket went to a person, and the work stopped for
a reason the provider itself had called temporary. The kernel already retries
a durable effect with backoff, and it already knows the difference between a
transient fault and a domain bug — but the model call, the one call that
touches the outside world on every turn, had no such notion. Asking again is
what the provider asked for, and the budget keeps the retry from becoming a
new way to hang: a call that keeps failing still fails, and it says how many
attempts it took. A refusal is not retried on purpose — a wrong key or a
retired model will answer the same way every time, and a turn's budget is
not there to spend on a certainty.

## D30 — The egress rule pins the address it checked

**Decision.** An egress check resolves a public hostname once and returns a
`curl --resolve` pin. The HTTP tool and the HTTP source pass that pin to
curl, so the connection goes to the exact address that passed the internal
target rule. A hostname that does not resolve is refused.

**Why.** Resolving before checking and then letting curl resolve again leaves
a time-of-check/time-of-use window: DNS can answer with a public address for
the check and an internal one for curl. Failing closed on a resolver error
also stops a broken resolver from turning into an unchecked connection.

**Alternatives.** Checking only after connecting (the connection has already
reached the internal service). A proxy that owns the resolution (right later,
heavier now).

## D31 — Scope, stop and brain rows fail loudly

**Decision.** `thread_scope.*`, `stopped.*` and `brain` are read strictly.
An absent row keeps its default; a malformed or wrong-typed row is an error.

**Why.** These rows decide which memory a worker sees, whether a stopped
ticket may resume, and which provider is called. Folding a corrupt row into
"absent" silently switched provider or resumed work a person had withdrawn.
The only remaining lenient reads are settings (documented default on a bad
value) and the schema row that already makes doctor complain.

**Alternatives.** Refusing to start on any bad row (a single corrupt row should
not take down unrelated work; the command that touches it fails instead).

## D32 — Rushd supports Unix platforms only

**Decision.** A non-Unix build fails at compile time with an explicit error
instead of silently weakening permissions and process-group handling.

**Why.** The store, token, work root and curl config rely on owner-only Unix
permissions; the shell tool relies on `sh` and process groups. A silent
non-Unix fallback would advertise a security boundary it does not enforce.

## D33 — The store refuses an unknown schema

**Decision.** A store is initialized only when the file is new or empty.
Any existing nonempty store without `meta` is refused. Opening an existing
store reads `meta.schema` and fails when it is missing, malformed, or different
from this binary's schema. A fresh store runs the DDL once; an existing store
re-applies only connection-local pragmas.

**Why.** Running DDL on every open hid version skew and wrote to the meta row
on every connection. A binary must not guess at a store shape it does not
know.

## D34 — A reply is identified by its report, not just its text

**Decision.** The reply identity includes the assignment or trigger that
caused it (plus purpose, channel and text). Retrying one report keeps the
same id; two reports with identical text get two replies.

**Why.** Content addressing alone collapsed a second identical report into an
already-sent row, so the operator never saw the second answer.
