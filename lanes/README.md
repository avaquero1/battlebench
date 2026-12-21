# Lanes: how a model is run

A lane runs one model family's CLI for one side's turn (the build, a break, a load-check retry). The runner
(`src/runner.rs`) never loads a lane's code: it runs the lane's `launch` command (from `lane.json`) with these
variables, and reads only the ledger and the lane's output.

| Variable | What |
|---|---|
| `BB_LANE`, `BB_LANE_DIR` | The lane (`KIND/NAME`) and its folder |
| `BB_MODEL`, `BB_EFFORT` | The model and the effort level |
| `BB_SIDE`, `BB_BOX_EXE` | The side's folder; run the model with `"$BB_BOX_EXE" box "$BB_SIDE" [--ro-at SRC DEST]... [--env K=V]... -- CMD` |
| `BB_PROMPT` | The message for this turn (a file): TASK.md for the build, the break message, the check message |
| `BB_RESUME` | `1`: resume the side's session (kept in `BB_STATE`) |
| `BB_PHASE`, `BB_TURN` | `build`, `break-k`; `main` or `retry` |
| `BB_LEDGER`, `BB_LIMIT_USD`, `BB_PRICES` | The phase's ledger (JSON lines the lane appends), its money limit, the price file |
| `BB_STATE`, `BB_LOG`, `BB_CONFIG`, `BB_ROOT` | The lane's own folder for the match, its log, the settings, the code |

The contract: the lane ends the model's turn on SIGINT (the runner kills its process group 60 s later); it exits when
the model's turn ends, with 75 when our side failed. Ledger lines: `request` (model, effort, tokens), `retry`,
`upstream-error`, `limit`, `infra` (our side failed: the turn is void and resumed), `refused`, `blocked` (below), `host-refused` (below: the side broke the lane's write into its home/), `plan-limit` (a plan's
usage window: the runner pauses the turn and resumes it; with `"hold": true` the window is empty, and the runner holds
the whole match instead, both clocks stopped, until the hook says the window has room), `meter` (a plan's meter read
before and after a turn: `used_pct`, `left_pct`, `window_end`), `trim` (the neutral harness cut old tool results to keep its context under the line: `before`, `after`, `reached`, `results`, `chars`; `result.json` counts them per phase), `off-model` (the proxy refused a request for a model
other than the side's: every Claude Code lane runs one model per side, the CLI's model settings and the proxy's rule both set by `oneModel`
in `claude-turn.js`). Each `request` line also has the model the response reports (`modelReported`), the
`max_tokens` sent and, when the provider counts them apart, the `thinking` tokens. A `request` line with no token counts
(a stream cut before its usage came, a failed stream) has `"usage": "missing"`: its cost is unknown, so the runner
counts these (`no_usage`) and flags the side's cost as a lower bound in `result.json`. A stream cut short (`partial`:
the client left, the upstream broke, the proxy was stopped), or one with no usage that streamed output, also has
`estimate`: the proxy's guess at its tokens (`lanes/lib/prices.js` `estimate`: the prompt it counted, else the phase's
last counted prompt, else the body's bytes / 4; the output the larger of the counted one and the streamed text / 4,
hidden reasoning not included). The money limit (proxy and runner) counts the counted cost plus what the estimates add;
`result.json` gives a side's `estimate_usd` beside its counted `usd`, with a flag. Requests sent together reserve money
while in flight (their estimated prompt and 8,000 output tokens, or their own smaller cap): while the spent money and
the others' reservations reach the limit, the proxy holds a new request unanswered, then forwards or refuses it once
they end (`proxy.log` has `held` and `unheld`). At SIGTERM, SIGINT or SIGHUP the proxy writes the line of every request
still in flight before it exits. An error inside a 200 stream
(`response.failed`, an SSE `error`) is the provider failing, an `upstream-error` line with status 200 after the request
line, unless it is the request's own (its context too long, its prompt refused); a 401 or 403 is the upstream refusing
the benchmark's login, an `infra` line. A body the proxy can't read (over 32 MB, or 64 MB once decompressed, not JSON,
or a shape its checks don't expect) gets a 400 or 413 and no ledger line: nothing the box sends stops the proxy. A lane's `secret_env` names the
variables only it gets. A plan lane's `window_weight` (per model) splits a window two of its sides share: each side's
real charge is its share of the window (`result.json` sides' `window`).

**The side's folders are the model's.** `work/` and `home/` of a side are read-write in its box, so the model can leave a
symbolic link, a FIFO or a device where the host expects a plain file. The host never follows one (`src/hostfile.rs`,
`lanes/lib/hostfile.js`): a lane that writes into `$BB_SIDE/home` or `work` follows the same rule. Each lane writes its
CLI's own file into `home/` before each launch (Claude Code's `.claude/settings.json`, Codex's `.codex/config.toml`, the
neutral harness's `.bbn/session.json` on a resume). When what the side left there refuses that write (a link, a FIFO, a
file it made read-only), the lane writes a `host-refused` line, no `infra`, and exits 1 without starting the CLI
(`homeWriteFailed`): the side's own failure, like refused records below, so the side is labelled `records-refused`, plays
the later rounds with no script and the match stays rated (met on a relaunch in the build, it fails the build like a
missing tank.js: `no-script`, unrated). Every resume would meet the same link, so a void here would let
a model void a match it is losing. A write that fails for the host's reason (a full disk) is still `infra` and 75. The
runner takes `work/tank.js` only as a plain file (a link there fails the side like a missing tank.js: the match is unrated and the other side completed, with the reason in `check.txt` and the
flags), and refuses to write a round's records or script into a link. A refused write (a link, a file the side made
read-only, a folder where a file goes) is that side's failure: it plays the later rounds with no script and has no more
breaks, the rounds already played keep their score, and the match stays rated; the side is labelled `records-refused`
(failed), so it leaves the means. A write that fails for the host's own
reason (a full disk) stops the match as void, with the rounds played so far and their score in `result.json`.

**The box's caps** (src/boxes.rs). They sit far above any real match (a side used at most 2.3 MB of
`home/` and 13 MB of `work/`). The box's memory is capped in a systemd user scope (settings `box.memory_max`, default 6G;
past it the kernel kills the box's biggest program and the box goes on), its `/tmp` has a size (`box.tmp_bytes`, 2 GiB),
`/dev/shm` and `/run` are small, and `/` and `/dev` are read-only. Each side has a disk cap, `box.disk_bytes` (2 GiB;
a setting of the host's, not the deal's, so the deal's hash and the season's experiments stay as they were): no file can
be bigger, and the runner checks what `home/` and `work/` hold together twice a second while a turn runs. Past it is the side's own failure, never a void: the turn is cut, the side's files of 16 MiB or more are
removed (so the host's disk is free again), and the side is handled as a refused write above (in the build: `no-script`,
unrated; in a break: labelled `disk-cap`, no script after it, rated). A full disk that the lane or the runner meets while
the side is over its cap is the side's failure too. A burst of files between two checks can still fill the host's disk
for a moment: the host-safe fix is the matches on their own size-capped filesystem.

**A tool the proxy refuses is the model's side.** The proxy refuses a request that carries a
provider-side tool, an MCP server, a container or a tool off `lane.json`'s list: a 400 to the CLI and a `blocked` line
(`why`), no `infra`. The CLI ends the turn on the 400, the turn is not void, and `result.json` flags the side per phase
(`break-1: the proxy refused N requests for a tool the lane doesn't give (…)`). Why not a void: the pinned CLI with the
lane's flags sends exactly the lane's tools, and what makes it send another comes from the model's own folders. Claude Code
2.1.354 turns tool search on by itself (its first requests carry `DeferredToolPlaceholder`; the proxy refused them and
would have flagged every side), so `lanes/lib/claude-turn.js` sets `ENABLE_TOOL_SEARCH=false` in the box's environment
(2.1.300 had it off). With Claude Code 2.1.354 and 2.1.300, `env: {"ENABLE_TOOL_SEARCH": "true"}` in `work/.claude/settings.json`, `settings.local.json` or the
CLI's own `home/.claude/.claude.json` adds `DeferredToolPlaceholder`, and `advisorModel` with
`CLAUDE_CODE_ENABLE_EXPERIMENTAL_ADVISOR_TOOL` added the provider-side `advisor_20260301` on 2.1.300 (2.1.354 sends no
advisor tool for it: probe 2026-12-21); the tool-search setting also works when the model
writes it in the middle of a turn (the CLI reloads its settings). With Codex 0.178.0, a tool added to the session's
rollout (`home/.codex/sessions/…`, its `additional_tools` item) is sent again on resume. A void would let a model void its
own bad turns, and since the setting stays, every resume, and then the match. `tools/settings-probe.js` plants
these and every other setting found in a side's folders and runs one real turn of each CLI against a fake upstream: run
it again whenever a lane's pinned CLI changes (`node tools/settings-probe.js claude|codex`). The neutral
harness's tools are fixed in its code and its session is kept on the host, so it has no such route.

## The harness

The harness is the program that runs the model's turn (Claude Code, Codex, the neutral Battle Bench harness `bbn`, a
stand-in). It is a variable of every result, like the model and its effort, so every lane names it in `lane.json`:

```json
"harness": { "name": "claude-code", "version": "2.1.354" }
"harness": { "name": "codex", "version": "0.178.0" }
"harness": { "name": "bbn", "version": "1", "key": "bbn-1", "sha256": "<hash of bbn.js, its adapters and its fixed texts>" }
```

`name` and `version` are required (the runner refuses a lane without them). A native lane's version is its pinned CLI's
(`cli.version`; a test checks they agree). `key` is the part of the cell that splits players, and defaults to `name`:
Claude Code 2.1.300 and 2.1.354 are one player with a recorded version, and `bbn` sets `bbn-1` so that bbn 2 is a new one
(`src/harness.rs`). A lane that wraps another CLI writes the version it really ran as `version` in `lane-info.json`; the runner records it
as `seen`, shows it instead of the declared one, and flags a difference (`harness: the lane declares X and ran Y`).

Where it goes: `match.json` and `result.json` (each side's `spec.harness`: name, version, key, label, and `seen` in
`result.json`), `summary.md` ("claude-opus-5-5 · medium · Claude Code 2.1.354 (api-key/claude)"), the replay's side card, the
stat sheet's Harness row (and the context, compactions and trims of each phase), the season page's Harness column and the
report. A cell is `harness:model:effort`; the lane (the login route: API key or plan) is a column, so the same harness
through two lanes is one player and two harnesses are two. A folder from before the field reads as the lane meant
(`*/claude` and `plan/minimax` are Claude Code, `*/codex` is Codex, `test/*` is the stand-in; marked "worked out from the
lane"), with the version `match.json` kept of the lane's CLI. A ratings file written with the old `lane:model:effort`
keys still rates its cell when exactly one of the cell's old keys is in it.

## The tool log

The season report's Grounded column (design 5.7) reads each turn's lane output (`phases/<phase>/lane.out`, the lane's
stdout) as JSON lines. A Claude lane's is Claude Code's stream-json; any other lane prints one line per tool call (the
neutral lane prints it when the call is done): `{"type":"tool_use","name":"Bash","input":{"command":"…"}}` (an edit tool: `"name":"Edit"` and
`"input":{"file_path":"…"}`; add `"is_error":true` for a call that failed). Other lines are ignored. The stand-in
(`test/standin`) writes this plain form. A line may add `"t"` (the ISO time the call ended) and `"r"` (the number of the
request that asked for it; the calls of one reply share it): the neutral harness does, and the break story then times
its calls as it does for Claude Code. Or `"s"` (the ISO time the call started) and `"t"`: the Codex lanes do, because
Codex starts a command while the reply that asked for it still streams; the break story then times each call from its
own start to its end, and the gaps between calls are thinking. A line with none of them is counted but not timed.

A request line the proxy marks `"compaction": true` is Codex's own compaction (`lib/responses.js` `isCompaction`:
`codex exec --json` prints no event for one); `result.json`'s phase row and the sheet add these to Claude Code's
`compact_boundary` lines as the phase's `compactions`.

## Kinds

- **`api-key/`** (public): the CLI unmodified, on the user's own key from the environment (`ANTHROPIC_API_KEY`). The
  key goes to the lane's proxy alone; the box gets a placeholder.
- **`api-key/neutral-claude`** (public): Claude models in the Battle Bench neutral harness (`lib/neutral/`, bbn) instead
  of Claude Code: the same loop, system prompt and five tools for every model, so the harness is not the thing that
  differs between players. It runs in the same box and reaches the model only through the same proxy. How: `api-key/neutral-claude/README.md`.
- **`api-key/neutral-openai`** (public): OpenAI models in the same harness, through the Responses adapter (`store: false`,
  encrypted reasoning kept and sent back), on the user's own OpenAI API key. How: `api-key/neutral-openai/README.md`.
- **`api-key/codex`** (public): OpenAI's Codex CLI, unmodified, on the user's own key (`OPENAI_API_KEY`), through the
  same proxy speaking the Responses API (`lib/proxy.js --protocol responses`, `lib/responses.js`). The box has no network
  and gets a placeholder bearer; `lib/codex-turn.js` runs the turn. How Codex's harness differs from Claude Code's:
  `api-key/codex/README.md`.
- **`plan/`** (private, not in this copy): lanes that run on a subscription plan.
- **`test/`**: `standin`, a scripted stand-in for the runner's tests, `standin-b`, the same stand-in with a second
  harness field (it declares version 2 and runs 2.0.1, for the tests of the harness in the reports), and `metered`, the same stand-in as a lane the
  hook's meter watches (`"metered": true`). They play only on a test deal.
- **`lib/`**: shared by the lanes: `proxy.js` (counts tokens, refuses provider-side tools (a `blocked` line, the model's side) and requests past the money
  limit, and with `--model` any model but the side's; forwards under the upstream's own path; the login is the lane's
  `auth.js`, which may also say which errors are a plan's window and how to read its meter, `proxy.js --meter`), `prices.js`, `claude-turn.js` (one Claude Code turn in the box), `sock.js`
  (where a lane's unix socket goes: a socket path must fit in 107 bytes, so a deep match folder's socket goes in a short
  temp folder for the turn; a proxy that can't listen ends the turn at once, as our side's, with the reason), `box/`, `neutral-turn.js` and `neutral/` (one turn of a neutral lane, and the harness it runs in the box).

## The box needs node

Every lane that is not a `test/` lane starts node inside the model's box: the bridge to the proxy, and for a neutral lane
the harness. The box's system is the workbench image (`workbench/build.sh`), or the host's `/usr` when no image is set.
The box binds nothing of `/home`, so a node installed by a version manager in a user's folder is on the host's PATH and
not in the box, and `/usr/bin/node` linked into such a folder doesn't count either.

A box without node is the operator's setup, never the model's play. The runner checks it before it creates anything: a
match with a lane on a side is refused with the reason, nothing is asked of a model, and nothing is rated or labelled. The
tests that play a model lane in the host's `/usr` say they are skipped when it has no node. To give the box one, install node into
`/usr` (a system package) or build the workbench image and set `"workbench"`.

## The hook

Host-only rules (a plan's usage window, a nightly cap, a quiet machine, rows for a usage ledger) stay out of the runner:
it calls one optional program, the hook (`hook` in the settings, or `BB_HOOK`), as `HOOK EVENT` with one JSON object on
stdin, and reads one JSON object from stdout. Its environment is the runner's without any lane's secret, plus
`BB_CONFIG` and `BB_ROOT`. No hook (or no answer) means go on.

| Event | When | Input | Answer |
|---|---|---|---|
| `precheck` | Before anything starts, and again every `retry_s` while it says wait (with `--wait`) | `match`, `sides` (each with `metered`), `deal` | `{"refuse": why}`: no match. `{"wait": why, "retry_s": n}`: not now (without `--wait` the runner stops). Anything else: go |
| `meter` | When a phase with a metered side (a `plan/` lane, or a test lane with `"metered": true`) starts, then every `meter_every_s` of the deal while that side has a turn | `match`, `paused`, `paused_since_unix`, `reset_unix` (a plan 429's reset time, when its proxy saw one) | `{"hold": why}`: hold the whole match (below; `cap` is an old name for it). `{"pause": why}`: pause the metered turns. `{"ok": true}`: go on, or resume a pause. Every answer goes to the match folder's `meter.jsonl` |
| `hold` | While the match is held, once every lane has stopped, then every `retry_s` it answers | `match`, `phase`, `why`, `held_since_unix`, `left_s` (the longest the match can still run), `lane` (true: a lane's proxy saw the plan's window empty), `until_unix` (then: with no hook answer, the hold lasts until this time, the provider's reset or 5 minutes) | `{"wait": why, "retry_s": n}`: stay held. Anything else: go on |
| `event` | A turn ended (`phase-end`, with its row), the match ended (`match-end`, with `result.json`) | `event`, `match`, and the row or the result | ignored |

A pause stops both sides' clocks (design 4.2): every running turn of the phase is paused, and all resume together
with `prompts/resume-pause.txt` when each is ready (a plan-limit pause at its reset time, or when the hook says `ok`).
Past the deal's `max_pauses`, a pause is a `window-out` cut.

A hold is for the host's own caps (a plan's night window, its nightly share of the week). They are our limits, not the
model's (design 5.6, rule 3), so a hold cuts no side and is not a pause of `max_pauses`. Every turn of the phase stops
(a running one gets SIGINT; one not yet started waits), both clocks stop, and the runner asks `hold` until the hook lets
the match go on, maybe the next night. Then every turn resumes together with `prompts/resume-pause.txt` (a turn held
before its first launch gets its own message). The match folder flags it: `result.json` `holds` (phase, why, from, to,
seconds), each side's flag `PHASE: held … by our cap (why)`, the phase rows' `held_s`, and a line in `summary.md`. A
hold longer than the deal's `hold_max_s` (default a week) makes the match void. Tests: `tests/hook.rs` (a scripted hook,
`tests/scripted-hook.js`).
