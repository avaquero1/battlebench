# The neutral Claude lane: Claude models in the Battle Bench harness

`api-key/neutral-claude` runs a Claude model in **bbn**, the Battle Bench neutral harness (`lanes/lib/neutral/`), instead of
in Claude Code. The harness is the variable the lane changes: the box, the proxy, the ledger, the limits and the runner are
the ones of `api-key/claude`. The key (`ANTHROPIC_API_KEY`, given when the match starts) goes to the lane's proxy only; the
box has no network and gets no login.

## What bbn is

One Node program (`lanes/lib/neutral/bbn.js`) that runs in the box. It keeps the conversation, asks the model through the
bridge to the proxy, runs the model's tool calls as plain processes in `/work`, and repeats until the turn ends.

| | |
|---|---|
| Tools | `shell`, `read_file`, `write_file`, `edit_file`, `end_turn` (`lib/neutral/texts.js`: one text for every provider) |
| System prompt | five lines, the same for every model (`texts.js`). The task is the user's message, word for word |
| Request | `thinking: {type: "adaptive"}` and `output_config: {effort}` as Claude Code sends them (the effort is the level `lane.json` `effort_map` gives for the side's level, per model; a level not in the map fails the lane with 75, and no level at all fails it too); `max_tokens` 64,000; no sampling settings; cache points on the system prompt and the last message |
| A turn ends | when the model calls `end_turn`; after two replies in a row with no tool call (the first gets a fixed nudge); at the time or money limit; at the runner's SIGINT; when the provider fails 6 times in a row (2, 4, 8, 16, 32 s apart: the turn is void, exit 75) |
| Commands | `bash -c` in `/work`, 120 s by default, 600 s at most; output in a file, so `cmd > f 2>&1 &` returns at once; past the time: SIGTERM, then SIGKILL 5 s later, to the whole process group; jobs left running are stopped with the turn |
| Results | at most 30,000 characters each; past that the middle is cut and the cut is marked |
| Context | the whole conversation is sent every time, and never summarised. When a request's context (input + cache read + cache write, from the provider's own usage) passed 160,000 tokens, the next request is sent after the **trim**: the bodies of the oldest tool results become `[output removed to save room: N characters]` until the estimate is under 120,000. The 10 newest results, every user text and every reply of the model are never touched (`lib/neutral/trim.js`; the numbers are `CAPS.trimAbove`, `trimTo`, `keepResults`). Each trim is a `trim` ledger line. The windows of the lane's models are in `lanes/context-windows.json` |

## Where bbn differs from Claude Code (this is the variable the neutral track changes)

(Measured on Claude Code 2.1.300. The lanes pin 2.1.354 since 2026-12-21: its request for Opus 5.5 is the same but for the beta `prompt-caching-scope-2026-01-05`, which it no longer sends; the bytes below were not measured again.)

Measured by the dry run (`tests/neutral_dry.rs`, `a_dry_match_between_claude_code_and_the_neutral_harness`): the real Claude Code
2.1.300 in the box and bbn on the same model, `claude-opus-5-5` at `medium`, each against its own fake upstream
(`lib/test/fake-anthropic.js`, request bodies logged). Both got the same `TASK.md`. Numbers are the first main request,
in bytes of its compact JSON body (a model's token counts will differ).

| | Claude Code 2.1.300 (`api-key/claude`) | bbn 1 (`api-key/neutral-claude`) |
|---|---|---|
| Tools the model sees | Bash, Read, Write, Edit, Glob, Grep: 10,385 bytes of schema | `shell`, `read_file`, `write_file`, `edit_file`, `end_turn`: 2,144 bytes. No Glob or Grep (`rg` and `find` in the shell); an explicit `end_turn` |
| System prompt | Three blocks: a billing-header line, "You are a Claude agent, built on Anthropic's Claude Agent SDK.", and 3.4 KB of the CLI's own rules (a security policy, how its tools and permissions work, a code-style line, a pronoun rule, how to report outcomes, a context-management paragraph) | One block of 359 characters of text (five lines: where the files are, that nobody answers, no network, call `end_turn`) |
| Added to the conversation | A system-role message of 1.4 KB after the task: working folder, platform, shell, **the host's kernel version**, a note on untrusted downloads, **"You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5. Assistant knowledge cutoff is June 2026."**, a paragraph on the Bash tool, **today's date**, and a token budget. After every tool result it adds `<total_tokens>N tokens left</total_tokens>`, counted down from 15,000,000: a budget that is not the deal's $15 | Nothing but the task, word for word. No model name, no date, no budget |
| First request | 18,826 bytes | 5,528 bytes (of which `TASK.md` is 2.7 KB in both) |
| Reply cap | `max_tokens` 128,000 | 64,000 |
| Thinking | `adaptive` with `display: "updates"`, and `context_management` that keeps all thinking | `adaptive` |
| Effort | `output_config.effort` (`medium` here) | The same field and level |
| Headers | `anthropic-beta` with nine flags, `x-app`, `x-claude-code-session-id`, the SDK's `x-stainless-*`, a `metadata.user_id` | `anthropic-beta` with three flags (`interleaved-thinking`, `effort`, `thinking-token-count`) and nothing else of its own |
| Cache points | On the system blocks and the last message | On the system block and the last message |
| When the turn ends | When a reply has no tool call (Claude Code: "done") | `end_turn`; two replies with no call in a row (the first gets a fixed nudge) |
| Long sessions | The CLI compacts on its own with a model-written summary (counted in the sheet's Compactions) | No summary: the trim cuts old tool results to a stub past 160,000 tokens (counted as Trims) |
| Resume across breaks | `--resume <session id>`; the transcript is in the box (`home/.claude`), where the model can write | The conversation is kept outside the box and put back before each break; a change the model made to its copy is flagged and undone |
| Tool log | Claude Code's stream-json (times from its timestamps) | One `tool_use` line a call, with `t` and `r`, so the break story times the calls the same way |

What the dry run showed on both sides: the same 19 requests for the same scripted calls, the same costs at the fake's flat
prices (so the harness itself adds no requests), rated matches, no flag, and a break story that names the same kinds of
work for both (practice battles, self-play, edits, reading the record). The table above is the reason the two are two
players: Claude Code tells the model its name and a token budget, and sends a first request 3.4 times the size of bbn's.

## What the lane keeps

- `lane/session/messages.jsonl`: the conversation, one line per message (`{"i": N, "message": {...}}`; line N sets message
  N). bbn prints each message; the lane writes it. This is the copy that counts.
- Before a resume (`BB_RESUME=1`) the lane writes the session to `home/.bbn/session.json` (through `hostfile.js`, which
  follows no link). bbn reads it once, at its start. After the turn the lane compares that file with what it wrote: a
  change or a removal by the model is flagged (a `session-tampered` ledger line and a note in `lane.log`) and the file is
  written again from the host's copy.
- `lane/lane-info.json`: the harness's name, version and hash, the tools, the upstream, where the login came from.
- `lane/session/context.json`: the last request's context in tokens and the conversation's size in characters then. On a
  resume the lane gives it to bbn (`BB_BBN_CONTEXT`), so a break's first request is trimmed when the turn before ended past
  the line.
- `phases/<phase>/lane.out`: the tool log (`tool_use` lines, one per call, written when the call is done, with `is_error`
  for a call that failed) and bbn's events (`start`, `request` with its context, `trim`, `retry`, `note`, `turn-end`).
- The ledger's `trim` line (`before` and `after` in tokens, the second an estimate: tokens per character of the last
  request times the characters cut; `reached`: the estimate is under 120,000; `results` and `chars` cut). `result.json`
  has each phase's `ledger.context` (`first`, `last`, `largest`, `requests`) and `ledger.trims` (`count`, `results`, `chars`).

## The harness is pinned

`lane.json` `harness.sha256` is the hash of every file in `lanes/lib/neutral/` (`node lanes/lib/neutral/version.js`), the same in every neutral lane. The
lane refuses to start with another harness, and a test fails when the pin is stale. After a change that a model can't
notice (a crash fix, a log line): `node lanes/lib/neutral/version.js --pin lanes/api-key/neutral-claude/lane.json lanes/api-key/neutral-openai/lane.json lanes/plan/neutral-minimax/lane.json` (leave out the lanes a public copy lacks). After
any change a model could notice (a text, a tool, a cap): also raise `VERSION` in `version.js` and the lane's
`harness.version`. A new version is a new cell in the ratings.

## The other neutral lanes

The same harness, the same pin: `api-key/neutral-openai` (the Responses adapter, `lib/neutral/responses.js`) and
`plan/neutral-minimax` (private, not in this copy). One
`node lanes/lib/neutral/version.js --pin` call pins them all.

## Tests

`lanes/lib/test/neutral.test.js` (the tools, the loop, how a turn ends, a resume, a cut, a failing provider), run by
`tests/neutral_lane.rs`, which also plays a whole match on this lane against the fake upstream.
