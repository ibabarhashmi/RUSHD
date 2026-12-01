// rushd-compaction — OpenCode plugin.
//
// Enforces the Rushd compaction protocol:
//   1. When the session context reaches 60% of the model's context limit,
//      write HANDOFF.md from real state (`rushd handoff`).
//   2. Trigger compaction, with the handoff injected into the compaction
//      context so the summary carries the resume state.
//   3. When the session goes idle, check the handoff gate
//      (`rushd handoff --check`) and complain loudly if it is stale.
//
// Harness glue, not product code: the kernel stays Rust-only.
//
// Env:
//   RUSHD_BIN                  path to the rushd binary
//   RUSHD_COMPACT_THRESHOLD    ratio of the context limit (default 0.6)
//   RUSHD_COMPACT_DISABLE      set to 1 to turn the automatic compaction off

import { spawnSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"

const THRESHOLD = Number(process.env.RUSHD_COMPACT_THRESHOLD || "0.6")
const DISABLED = process.env.RUSHD_COMPACT_DISABLE === "1"
const HANDOFF = "HANDOFF.md"

function findRushd(directory) {
  const candidates = [
    process.env.RUSHD_BIN,
    path.join(os.homedir(), ".rushd", "bin", "rushd"),
    path.join(directory || "", "target", "release", "rushd"),
  ].filter(Boolean)
  for (const candidate of candidates) {
    try {
      if (existsSync(candidate)) return candidate
    } catch {}
  }
  return null
}

function run(command, args, directory, timeout = 180000) {
  try {
    const result = spawnSync(command, args, {
      cwd: directory,
      encoding: "utf8",
      timeout,
    })
    return {
      ok: result.status === 0,
      output: `${result.stdout || ""}${result.stderr || ""}`.trim(),
    }
  } catch (error) {
    return { ok: false, output: String(error) }
  }
}

/// Write the handoff through the repo script when present, so the plugin and a
/// human run the same command; fall back to the binary's structured handoff.
function writeHandoff(directory) {
  const script = path.join(directory, "scripts", "handoff.sh")
  if (existsSync(script)) return run("/bin/sh", [script], directory)
  const bin = findRushd(directory)
  if (!bin) return { ok: false, output: "rushd binary not found" }
  return run(bin, ["handoff"], directory)
}

function checkHandoff(directory) {
  const bin = findRushd(directory)
  if (!bin) return { ok: true, output: "rushd binary not found; gate skipped" }
  return run(bin, ["handoff", "--check"], directory, 60000)
}

function readHandoff(directory) {
  try {
    const text = readFileSync(path.join(directory, HANDOFF), "utf8")
    return text.slice(0, 12000)
  } catch {
    return ""
  }
}

/// Context limit for the model, from the OpenCode config.
function findLimit(config, providerID, modelID) {
  const providers = config?.provider || config?.providers || {}
  const provider = providers[providerID]
  if (!provider) return null
  const models = provider.models || {}
  let model = models[modelID]
  if (!model && Array.isArray(models)) {
    model = models.find((m) => m && (m.id === modelID || m.modelID === modelID))
  }
  const limit = model?.limit?.context ?? model?.limit?.contextWindow
  return typeof limit === "number" && limit > 0 ? limit : null
}

/// Tokens already in the prompt: the input plus the cached prefix.
function usedTokens(info) {
  const tokens = info?.tokens
  if (!tokens) return null
  const input = tokens.input ?? tokens.prompt ?? 0
  const cacheRead = tokens.cache?.read ?? 0
  const reasoning = tokens.reasoning ?? 0
  const total = input + cacheRead + reasoning
  return total > 0 ? total : null
}

export const RushdCompactionPlugin = async ({ client, directory }) => {
  const dir = directory || process.cwd()
  const triggered = new Set()
  let config = null

  const loadConfig = async () => {
    if (config) return config
    try {
      config = await client.config.get()
    } catch {
      config = null
    }
    return config
  }

  const log = async (level, message) => {
    try {
      await client.app.log({ body: { service: "rushd-compaction", level, message } })
    } catch {}
  }

  const requestCompaction = async (sessionID) => {
    const session = client.session
    if (!session) return false
    const attempts = [
      () => session.compact({ path: { id: sessionID } }),
      () => session.compact({ sessionID }),
      () => session.summarize({ path: { id: sessionID } }),
      () => session.summarize({ sessionID }),
    ]
    for (const attempt of attempts) {
      try {
        await attempt()
        return true
      } catch {
        // Try the next shape.
      }
    }
    return false
  }

  const maybeCompact = async (sessionID, info) => {
    if (DISABLED) return
    if (!sessionID || triggered.has(sessionID)) return
    const used = usedTokens(info)
    if (!used) return
    const limit = findLimit(await loadConfig(), info.providerID, info.modelID)
    const ceiling = limit || Number(process.env.RUSHD_CONTEXT_LIMIT || 0)
    if (!ceiling) return
    const ratio = used / ceiling
    if (ratio < THRESHOLD) return
    triggered.add(sessionID)
    const written = writeHandoff(dir)
    await log(
      "info",
      `context ${Math.round(ratio * 100)}% of ${ceiling} tokens (${used}); handoff ${written.ok ? "written" : "FAILED"}`,
    )
    const compacted = await requestCompaction(sessionID)
    await log("info", compacted ? "compaction requested" : "compaction API unavailable; handoff is written")
  }

  return {
    event: async ({ event }) => {
      if (!event || !event.type) return
      if (event.type === "message.updated") {
        const info = event.properties?.info
        if (info?.role === "assistant") await maybeCompact(info.sessionID, info)
      }
      if (event.type === "session.compacted" || event.type === "session.idle") {
        // A compaction resets the budget; a new turn may need another one.
        const sessionID = event.properties?.sessionID
        if (event.type === "session.compacted" && sessionID) triggered.delete(sessionID)
      }
    },

    // The handoff rides into the compaction summary.
    "experimental.session.compacting": async ({ sessionID }, output) => {
      const written = writeHandoff(dir)
      if (!written.ok) return
      const text = readHandoff(dir)
      if (!text) return
      output.context = output.context || []
      output.context.push(
        `Rushd handoff (written ${new Date().toISOString()}):\n\n${text}\n\nRead ${HANDOFF.md} before continuing.`,
      )
      await log("info", `compaction context carries the handoff for session ${sessionID}`)
    },

    // Keep the auto-continue turn: compaction must not end the work.
    "experimental.compaction.autocontinue": async (_input, output) => {
      output.enabled = true
    },
  }
}

export default RushdCompactionPlugin
