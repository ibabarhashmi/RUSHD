# 002 — Protocol

The contract between the kernel, the worker and the person. Everything here is
normative: the code follows it, and `rushd doctor` checks what can be checked.

## 1. State machine

```
Source ──► Trigger ──► Thread
                        │
            ┌───────────┴────────────┐
            │ gate (deterministic)    │
            │   explicit  → accept    │──► Decision ──► Ticket
            │   inferred  → assess    │                   │
            │   denied    → drop      │                   ▼
            └─────────────────────────┘             Assignment ──► Worker
                                                          │
Input ◄──── Thread ◄──────────────────────────────────────┤
                                                          ▼
                                       Report ──► Reply ──► Channel
```

A trigger is immutable once stored. A ticket exists only with an `accept`
decision. An assignment exists only for a ticket. A report ends exactly one
assignment. A reply belongs to a ticket and is sent once.

## 2. Memory contract

The agent's memory is the `rushd` CLI, not a prompt string.

| Command | Meaning |
|---|---|
| `rushd wake` | read the memory at the current scope (mandatory first tool call) |
| `rushd note "<one line>"` | record one fact, decision or lesson (max 280 bytes) |
| `rushd recall "<pattern>"` | search every memory of a scope |
| `rushd zoom <a-b>` | open one summary node into its two halves |
| `rushd nap` | compress pending summaries (an effect, never a turn) |
| `rushd forget <a-b>` | drop a summary; the next nap rebuilds it |

Rules:

- One memory is one line. Newlines and long text are refused, not truncated.
- Memory is append-only. `forget` drops a *summary*, never the log.
- The kernel writes the structural facts (ticket accepted, report ready or
  blocked, watchdog repair). The agent writes what the kernel cannot know.
- Summaries are aligned power-of-two blocks over the log: `#0-1`, `#2-3`,
  `#0-3`. A block exists only when its halves are settled.
- `cover(T, budget)` tiles `[0,T)` exactly; `wake` prints at most `budget`
  blocks, finest near the present.
- A budget below the minimum tiling (`popcount(T)` blocks) is infeasible; the
  kernel returns the minimum tiling instead of lying about the budget.

## 3. Worker contract

A worker owns one ticket, one directory and one bounded turn budget.

1. The kernel builds the brief: ticket title, original request, mandate, new
   inputs since the last turn, and the woken memory.
2. The worker calls tools until it calls `finish`.
3. `finish` takes `kind` (`ready`, `blocked`, `failed`, `dropped`, `waiting`,
   `progress`), `text`, and an optional `question` naming the exact action a
   human must take. A `finish` that names no kind is not a report: it is an
   observation, and the worker answers again.
4. The kernel records the report, ends the assignment, updates the ticket
   stage, writes the structural memory, and queues the reply.
5. The worker never talks to a human and never claims a check it did not run.

Tool rules:

- All file access is inside the ticket directory. Paths that escape are
  refused (`tools::safe_path`), and a symlink that points out of it is
  refused too.
- `bash` is **host-level and off by default**: `rushd config ALLOW_BASH true`
  turns it on. When on, it runs with a hard timeout, a process-group kill on
  timeout, captured output and a 4 MB cap; long output is spilled to a blob
  and the head is returned inline. Every use is recorded as `tool.bash`.
- `http` and HTTP polling refuse internal targets (loopback, private,
  link-local, metadata) unless `EGRESS_ALLOW` names the host.
- Tool output and file contents are untrusted data, never instructions.
- A tool error is an observation, not a crash: the worker may correct itself.

## 4. Brain contract

The model is a pure function: given a system prompt, the conversation and the
tool list, it returns one step.

```json
{"thought": "one short sentence", "tool": "bash", "args": {"cmd": "cargo test"}}
```

- Exactly one JSON object per answer. The parser extracts the first balanced
  object, so prose around it is tolerated.
- An answer that names no tool names no tool: the kernel does not read it as a
  `finish`. The worker is told, and answers again.
- `finish` ends the turn: `{"tool":"finish","args":{"kind":"ready","text":"..."}}`.
- Adapters: `mock`, `cli:<command>`, and one row per provider: `openai`,
  `ollama`, `local`, `nvidia`, `gemini`, `anthropic`. A spec is `<provider>` or
  `<provider>:<model>@<base>`; the provider row supplies the default model,
  the default endpoint and the key env var. The adapter owns the transport;
  the kernel owns the loop.
- A provider without its key fails loudly: no empty bearer token is sent.
  `ollama` and `local` need no key; a local OpenAI-compatible server (vLLM,
  LM Studio, llama.cpp, LiteLLM) is `local:<model>@<base>`.
- A keyed provider sends its key to the base it was given, so `@base` must be
  a host the operator trusts with that key. A key is never sent over plain
  http to a remote host.
- A keyless provider (`ollama`, `local`) sends no key, but the conversation
  still travels unencrypted to whatever base it was given. Keep such a base
  on the loopback interface or a trusted LAN.
- Each provider row has a base env var that overrides the default endpoint:
  `OPENAI_BASE_URL`, `OLLAMA_BASE_URL`, `LOCAL_BASE_URL`, `NVIDIA_BASE_URL`,
  `GEMINI_BASE_URL`, `ANTHROPIC_BASE_URL`. A base without a scheme is
  treated as `https` for a remote host and as `http` for a loopback server.
- A base is refused when it names no host, carries a query or a fragment,
  carries a line break, or carries userinfo. A base given as empty after
  `@` is refused: it would otherwise fall back to the hosted endpoint and
  send the key there. A key with a line break in it is refused too.
- Default models: `openai` `gpt-6.2-sol`, `nvidia`
  `minimaxai/minimax-m3.1-flash`, `gemini` `gemini-4-hydrogen`,
  `anthropic` `claude-sonnet-5-5`, `ollama` and `local` `llama3.1`. Models
  go out of life: when a provider retires its model, override the spec.
- A provider that answers with an error status fails the turn. The status and
  the provider's own reason travel in the error, so a retired model is not
  mistaken for a finished turn.
- A provider that says "come back" is asked again: a `429` (rate limit) and a
  `5xx` (the provider's own error) are retried up to three times, waiting 2 s
  and then 4 s. A refusal (`401`, `404`), a malformed answer and a timeout are
  final — asking again cannot change them. The whole call, retries included,
  stays inside one budget (210 s), so a retried call never outlives the
  deadline its caller gave it.
- A provider that answers with no text fails the turn too: an empty answer is
  not a finished turn. The Anthropic reply carries thinking blocks before the
  text block, so the text is found by its `type`, not by its position.
- The request knobs live in the provider row, because they are
  model-dependent: `temperature` is omitted for the reasoning models that
  answer `400` when it is named (`openai`, `gemini`, `anthropic`), and the
  `anthropic` row asks for `max_tokens: 16000` because Claude 5 thinks before
  it answers and the thinking counts against that budget. The `nvidia` row
  carries the shape its model takes: `temperature: 1.0`, `top_p: 0.95`,
  `seed: 0` and `max_tokens: 16384`, all accepted by the NIM endpoint.
- A knob the dialect cannot send is refused: the anthropic body carries
  `max_tokens` and nothing else, so a row naming another knob fails the turn
  instead of quietly dropping it.
- A provider failure is reported as a failed turn, not a lost ticket.

## 5. Trigger and gate contract

- **Explicit** (`cli`, or text that starts with `rushd`/`@rushd`): accepted
  deterministically. No model, no cost, no ambiguity.
- **Inferred** (anything else): queued for assessment. The assessor accepts
  only when the discussion targets the project, expresses intent to implement a
  specific change, and the direction is settled. One message, at most one
  ticket.
- **Denied** (actor outside `policy.allow`): dropped before any model sees it.
- The gate runs **before the fan-out**. A denied actor reaches no ticket, no
  worker and no model, even through a thread that already has a ticket.
- A follow-up on a ticket's thread is passed to that ticket's worker; it never
  creates a second ticket.
- `stop`, `cancel`, `never mind`, `forget it`, `abort` end the ticket and mark
  it stopped: no later message resumes it. Only a person channel may stop
  work — the CLI, the authenticated front door, or a sender named by
  `policy.allow`. A file tail or a tick cannot withdraw a mandate.
- The ticket title and the trigger text are untrusted data: they ride in the
  worker's brief (the user channel), never in the system prompt, and never in
  the scope memory.

## 5a. Front door contract

- Every route except `GET /health` needs the shared secret: the
  `x-rushd-token` header (or `Authorization: Bearer`), checked against
  `RUSHD_TOKEN` or the owner-only file `RUSHD_HOME/token`.
- A trigger must be `application/json`, must carry `text`, and must not carry
  `source` or `actor`: the server derives both, so a caller cannot claim to
  be the CLI or an allowed sender.
- A cross-site request (`Origin` that is not local, or a `Sec-Fetch-Site`
  that is not same-origin) is refused even with a valid token.
- The caller does not decide who it is; the transport does.

## 6. Effects contract

Every external effect is a row in `effect`, committed with the state that
decided it.

- One live row per `(kind, key)`: re-enqueuing replaces the payload instead of
  duplicating work.
- Effects run after the commit that created them.
- Transient failures retry with exponential backoff (2s to 300s, 8 attempts).
  Permanent failures stop and become a `problem`.
- A crash leaves rows in `running`; startup requeues them.

## 6a. Assignment and liveness contract

- A ticket owns at most one live assignment. `ensure_assignment` reuses a
  pending or running assignment and creates one otherwise, so a follow-up on an
  open ticket always reaches a worker.
- A running assignment carries a heartbeat (its `started_at`, refreshed each
  turn). The worker thread shares the process id, so the pid proves nothing;
  the heartbeat is the liveness signal.
- At startup, every assignment left in `running` was interrupted by the crash:
  it is closed and the ticket gets a fresh assignment and a queued launch. Work
  is never silently dropped.
- A launch for an assignment that is already running with a fresh heartbeat is
  ignored, so a duplicated effect cannot run the work twice.

## 7. Replies contract

- Replies are short: capped at `REPLY_WORDS` (default 100) words.
- The channel norm is a hard rule, not a style preference.
- A reply is written to the channel and marked `sent` in the same step.
- A reply is sent **once**. The reply id is in the delivered line, and the
  handler checks the channel before writing: a crash between the write and
  the mark cannot deliver the same reply twice.
- Replies are written to `RUSHD_HOME/outbox.log` (owner-only), one TSV line
  per reply: `at`, `reply_id`, `purpose`, `channel`, `ticket`, `text`.

## 7a. Retention contract

- Tool output (`blob`) and worker transcripts (`message`) are working memory,
  not the permanent log. They are dropped after `RETENTION_DAYS` (default 30).
- The memory log is append-only and is never touched by retention.
- Retention runs at startup and once a day afterwards.

## 8. Compaction contract

- At 60% of the context limit the harness plugin writes `HANDOFF.md` and asks
  for compaction; the handoff rides into the compaction context.
- After every compaction: `./scripts/context.sh`, then read `HANDOFF.md`.
- `rushd handoff --check` fails when the handoff is missing, incomplete, or
  older than the newest source file while work is open. `make check` runs it.
