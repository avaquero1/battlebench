# The Codex lanes: how Codex runs in the box, and where its harness differs from Claude Code's

OpenAI's models play through Codex CLI (`codex exec`), pinned to 0.178.0 (sha256 of `bin/codex` in `lane.json`), as
Claude's models play through Claude Code. The box has no network and never holds a login. `lib/codex-turn.js` writes
`/home/model/.codex/config.toml` before each turn: a custom provider `bb` whose `base_url` is the bridge to the lane's
proxy and whose bearer is a placeholder. The proxy (`lib/proxy.js --protocol responses`) drops that bearer, puts the real
login on the request (a key here; a ChatGPT sign-in in `plan/codex`), forwards `POST /responses` under the upstream's own
path, refuses any model but the side's (`off-model`), any provider-side tool, any tool off `lane.json`'s list, and counts
each response's tokens into the ledger. Resume is `codex exec resume <thread id>`, the id kept in the lane's state.

`api-key/codex` is the same lane with `OPENAI_API_KEY` at run time and upstream `https://api.openai.com/v1`.

## Where Codex's harness differs from Claude Code's (this is part of what the benchmark measures)

Measured with the real 0.178.0 binary against the fake upstream (`lib/test/fake-responses.js`), model `gpt-6.3-astra`.

| | Claude Code (Claude lane) | Codex 0.178.0 (this lane) |
|---|---|---|
| Tools the model sees | Bash, Read, Write, Edit, Glob, Grep (`--tools`) | One **`exec`** tool (a freeform tool that runs JavaScript in a V8 isolate: "code mode"; the catalog's `tool_mode` for the model is `code_mode_only`). Inside it, `tools.exec_command` (a shell command in a PTY, `yield_time_ms` default 10 s, `write_stdin` for a running one), `tools.apply_patch` (a patch text, not exact-string replace), `list_mcp_resources`/`read_mcp_resource` (empty), `clock__curr_time`. Beside it: `wait`, `request_user_input_async`, `send_message_to_user_async` (nobody answers). No Read, Glob or Grep: it reads and searches with the shell (`cat`, `rg`) |
| Editing files | Write (whole file), Edit (exact old string -> new string; fails when the string is not unique) | `apply_patch` (add/update/delete with context lines), or any shell redirect |
| Running commands | Bash tool, one call, 2-minute default timeout | `exec_command` inside `exec`; a model can run several commands and loops in one `exec` call; long ones yield and are polled |
| Sandbox | The box (bwrap, no network) | The same box. Codex's own sandbox is off (`sandbox_mode = "danger-full-access"`, `approval_policy = "never"`, `--dangerously-bypass-approvals-and-sandbox`): it would need user namespaces inside the box. Its prompt then says "Network access is enabled", which is untrue in the box (TASK.md says there is no internet) |
| Instructions | Claude Code's system prompt | Codex's: a long "You are Codex, an agent based on GPT-6" developer message (personality, commentary every ~60 s, writing style), the permissions text, the environment context (cwd, shell, date, timezone). About 21 KB before the task. Skills text is turned off (`skills.include_instructions = false`) |
| Transport | HTTPS streaming | HTTPS streaming (SSE): `supports_websockets = false`. The built-in OpenAI provider prefers WebSocket; a custom provider uses plain HTTP |
| Turn output | stream-json | `--json` events; the lane adds one `tool_use` line per command and file change for the tool log, when it is done, with `s` and `t` (when it started and ended). Codex starts a command while the reply that asked for it is still streaming, so the break story times a call from its own start and end |
| Long sessions | Compaction, its `compact_boundary` line in the output | Compaction on the client: past its line (against the fake, a reply that reported 301k tokens set it off for `gpt-6.3-astra`, 471k for `gpt-6.2-sol`; the exact line was not measured) Codex sends one more request, the history and its compaction prompt, and goes on from the summary. `--json` prints **no event** for it; the rollout file in `home/.codex/sessions` has a `compacted` line, but that home is the model's. The proxy marks the request (`"compaction": true` in its ledger line, `lib/responses.js` `isCompaction`), and the phase row and the sheet count those |
| Effort | `--effort` | `model_reasoning_effort` from `lane.json` `effort_map` (low, medium, high, xhigh, max map to themselves); each request's `reasoning.effort` is in the ledger |
| Reported model | response body | the `openai-model` response header (Codex reads that one); a reroute shows as `modelReported` != `model` |

Turned off, as the design asks (4.2: shell and file edits only; no web, no MCP, no subagents, no skills, no memory):
`web_search = "disabled"`, `[agents] enabled = false`, `[features]` apps, plugins, goals, image_generation, view_image,
computer_use, browser_use, hooks, tool_suggest, memories, sleep_tool; analytics and feedback off. **Left on, because the
model's catalog entry needs them:** code mode (`code_mode_host`; turning it off makes Codex fail closed) and the two
async-messaging tools. Without a catalog entry (an unknown model slug) Codex falls back to plain `exec_command`,
`write_stdin` and no `apply_patch`; all the lane's models are in the bundled catalog.

Token counts: a response's `input_tokens` includes the cached tokens, so the ledger's `input` is input less cached, and
`cacheRead` the cached; `output` includes reasoning tokens (also `thinking`).
