// Isolated proof of the compaction plugin: fake client, fake event, real files.
//
//   bun harness/opencode/proof.mjs
//
// Proves three things without a live harness session:
//   1. at the threshold the plugin writes HANDOFF.md,
//   2. it asks the harness to compact,
//   3. the handoff rides into the compaction context.

import { mkdtempSync, existsSync, readFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"

const here = path.dirname(fileURLToPath(import.meta.url))
const pluginPath = path.join(here, "rushd-compaction.js")
const { RushdCompactionPlugin } = await import(pluginPath)

const repo = path.resolve(here, "..", "..")
process.env.RUSHD_BIN = process.env.RUSHD_BIN || path.join(repo, "target", "release", "rushd")

const dir = mkdtempSync(path.join(tmpdir(), "rushd-plugin-test-"))
const logs = []
let compacted = false

const client = {
  config: {
    get: async () => ({
      provider: { fake: { models: { m1: { limit: { context: 1000 } } } } },
    }),
  },
  app: {
    log: async ({ body }) => {
      logs.push(body.message)
    },
  },
  session: {
    compact: async () => {
      compacted = true
    },
  },
}

const plugin = await RushdCompactionPlugin({ client, directory: dir })

await plugin.event({
  event: {
    type: "message.updated",
    properties: {
      info: {
        role: "assistant",
        sessionID: "ses_test",
        providerID: "fake",
        modelID: "m1",
        tokens: { input: 700, output: 10, reasoning: 0, cache: { read: 0, write: 0 } },
      },
    },
  },
})

await new Promise((resolve) => setTimeout(resolve, 300))

const handoffPath = path.join(dir, "HANDOFF.md")
const checks = [
  ["handoff written", existsSync(handoffPath)],
  [
    "handoff has the objective section",
    existsSync(handoffPath) && readFileSync(handoffPath, "utf8").includes("## Objective"),
  ],
  ["compaction requested", compacted],
]

const output = { context: [] }
await plugin["experimental.session.compacting"]({ sessionID: "ses_test" }, output)
checks.push(["compaction context carries the handoff", output.context.join("\n").includes("HANDOFF.md")])

let failed = 0
for (const [name, ok] of checks) {
  if (!ok) failed += 1
  console.log(`${ok ? "ok  " : "FAIL"} ${name}`)
}
console.log(`plugin logs: ${JSON.stringify(logs)}`)

if (failed > 0) {
  console.error(`plugin proof: ${failed} check(s) failed`)
  process.exit(1)
}
console.log("plugin proof: green")
