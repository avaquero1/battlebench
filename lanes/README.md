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
`upstream-error`, `limit`, `infra` (our side failed: the turn is void and resumed), `refused`, `plan-limit` (a plan's
usage window: the runner pauses the turn and resumes it). A lane's `secret_env` names the variables only it gets.

## Kinds

- **`api-key/`** (public): the CLI unmodified, on the user's own key from the environment (`ANTHROPIC_API_KEY`). The
  key goes to the lane's proxy alone; the box gets a placeholder.
- **`plan/`** (private): a subscription. The token proxy's login scheme (`plan/claude/auth.js`), the token's making
  (`claude setup-token`) and the plan's usage window live here. Its hook (`plan/hook/`, set as the runner's `hook`)
  keeps the night window, the nightly cap and a quiet machine.
- **`test/`**: `standin`, a scripted stand-in for the runner's tests, and `metered`, the same stand-in as a lane the
  hook's meter watches (`"metered": true`). They play only on a test deal.
- **`lib/`**: shared by the lanes: `proxy.js` (counts tokens, refuses provider-side tools and requests past the money
  limit; the login is the lane's `auth.js`), `prices.js`, `claude-turn.js` (one Claude Code turn in the box), `box/`.

## The hook

Host-only rules (a plan's usage window, a nightly cap, a quiet machine, rows for a usage ledger) stay out of the runner:
it calls one optional program, the hook (`hook` in the settings, or `BB_HOOK`), as `HOOK EVENT` with one JSON object on
stdin, and reads one JSON object from stdout. Its environment is the runner's without any lane's secret, plus
`BB_CONFIG` and `BB_ROOT`. No hook (or no answer) means go on.

| Event | When | Input | Answer |
|---|---|---|---|
| `precheck` | Before anything starts, and again every `retry_s` while it says wait (with `--wait`) | `match`, `sides` (each with `metered`), `deal` | `{"refuse": why}`: no match. `{"wait": why, "retry_s": n}`: not now (without `--wait` the runner stops). Anything else: go |
| `meter` | Every `meter_every_s` of the deal while a metered side (a `plan/` lane, or a test lane with `"metered": true`) has a turn | `match`, `paused`, `paused_since_unix`, `reset_unix` (a plan 429's reset time, when its proxy saw one) | `{"cap": why}`: cut the metered turns (a limit hit, design 5.6). `{"pause": why}`: pause them. `{"ok": true}`: go on, or resume a pause. Every answer goes to the match folder's `meter.jsonl` |
| `event` | A turn ended (`phase-end`, with its row), the match ended (`match-end`, with `result.json`) | `event`, `match`, and the row or the result | ignored |

A pause stops both sides' clocks (design 4.2): every running turn of the phase is paused, and all resume together
with `prompts/resume-pause.txt` when each is ready (a plan-limit pause at its reset time, or when the hook says `ok`).
Past the deal's `max_pauses`, a pause is a `window-out` cut. Tests: `tests/hook.rs` (a scripted hook,
`tests/scripted-hook.js`).
