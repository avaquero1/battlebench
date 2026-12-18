# The neutral OpenAI lane: OpenAI models in the Battle Bench harness

`api-key/neutral-openai` runs an OpenAI model in **bbn** (`lanes/lib/neutral/`) instead of Codex. It is the lane of
`api-key/neutral-claude` with the Responses adapter (`lib/neutral/responses.js`) in place of the Messages adapter: the
loop, the system prompt, the five tools and their texts, the caps and the fixed texts are the same code and the same
words. The OpenAI API key (`OPENAI_API_KEY`, given when the match starts) goes to the lane's proxy only, with
`api-key/codex`'s login module (`Authorization: Bearer`); the box has no network and no login. Neutral OpenAI needs an
API key: a ChatGPT plan sign-in is for Codex (the lead's answer, 2026-12-17).

## What the Responses adapter sends

| | |
|---|---|
| Endpoint | `POST /responses` through the proxy (`--protocol responses`), streamed, upstream `https://api.openai.com/v1` |
| Stored at OpenAI | Nothing: `store: false`. The harness keeps the conversation and sends all of it every time |
| Reasoning back | `include: ["reasoning.encrypted_content"]`. The reply's reasoning items are kept as sent (id, summary, encrypted content) and go back unchanged in the next request, and in a resume. A reasoning item a reply ends with (the output cap cut the reply) is dropped: the API refuses one with nothing after it |
| Effort | `reasoning: {effort, summary: "auto"}`: the level `lane.json` `effort_map` gives for the side's level, per model (the identity: low, medium, high, xhigh, max, as the Codex lane). A level not in the map fails the lane (exit 75, an `infra` line) and is never changed |
| System prompt | `instructions`: the same five lines as the Messages adapter |
| Tools | five `function` tools (`strict: false`) with the names, descriptions and schemas of `texts.js`: the same text as on the Messages protocol |
| Tool results | `function_call_output` with the same text. The Responses API has no error flag, so `is_error` is not sent (the text says what failed) |
| Output cap | `max_output_tokens: 64000`, reasoning included (the ledger's `maxTokens`) |
| Cache key | `prompt_cache_key`: one random id per side per match (a UUID the lane makes at the side's first turn and keeps in its state, outside the box), the same in the build, every break and every retry. Nothing in it names the user, the machine or the match, and the model's shell doesn't see it (`lane-info.json` records it as `promptCacheKey`). Codex sends its thread id the same way; the Messages adapter marks its cache with `cache_control` instead. Added 12-18 before any live bbn run (the lead's call), so bbn stays version 1 with a new hash |
| Not sent | temperature, top-p, `previous_response_id`, any provider tool |
| A turn ends | as on the Messages protocol: `end_turn`; two replies in a row with no call; a reply cut by the output cap (the continue text); a message that is a refusal; the limits; SIGINT. A failed response (`server_error`, a 429, a 5xx, a stream that stops) is a retry; the request's own errors (`context_length_exceeded`, `invalid_prompt`) end the turn |

Tokens, cost and the reported model are counted by the proxy as for Codex (`lib/responses.js`): `input` less cached,
`cacheRead`, `output` with the reasoning tokens (`thinking`); the reported model is the `openai-model` header.

## Where bbn differs from Codex

Both sides are measured in one match: `tests/neutral_dry.rs`, `a_dry_match_between_codex_and_the_neutral_harness` (12-18),
the real Codex 0.178.0 (`api-key/codex`) against bbn (`api-key/neutral-openai`), both `gpt-6.3-astra` at `medium`, each on
its own `lib/test/fake-responses.js` playing the same scripted turns (every reply starts with a reasoning item). Codex's
tools and prompt are also in `api-key/codex/README.md`.

| Request size (compact JSON body; bbn measured before its cache key, which adds 58 bytes to each request) | Codex 0.178.0 | bbn 1 |
|---|---|---|
| First request of the build | 38,354 bytes (prompt and tools 36,864) | 5,674 bytes (6.8 times less) |
| Last request (break 2, request 19) | 55,891 bytes | 19,129 bytes |
| Requests for the same 19 scripted replies | 19, every one a model turn: no request of its own (no model list, no compaction at this size) | 19 |

| | Codex 0.178.0 (`api-key/codex`) | bbn 1 (`api-key/neutral-openai`) |
|---|---|---|
| Tools the model sees | One freeform `exec` tool (code mode: a V8 isolate, with `exec_command`, `apply_patch` and the like inside it), plus `wait` and two messaging tools nobody answers | Five `function` tools: `shell`, `read_file`, `write_file`, `edit_file`, `end_turn` (2,299 bytes of schema) |
| Editing files | `apply_patch` (a patch text) or a shell redirect | `edit_file` (one exact old text to a new one; fails when it is not unique) or `write_file` |
| Instructions | A long "You are Codex, an agent based on GPT-6" message (about 21 KB before the task) with a personality, a commentary rule and a writing style | `instructions` of 359 characters, the same five lines as on the Messages protocol |
| Sandbox | Its own turned off (the box is the sandbox); its prompt says "Network access is enabled", which the box contradicts | The box only; the prompt says there is no network |
| Transport | Streamed HTTP (`supports_websockets = false`) | Streamed HTTP |
| Request | `store: false`, `include: ["reasoning.encrypted_content"]`, `reasoning: {effort, context: "all_turns"}`, `text: {verbosity: "low"}`, `parallel_tool_calls: false`, `tool_choice: "auto"`, **`prompt_cache_key`** (its thread id, the same in every break), `client_metadata` (thread, turn and installation ids, the sandbox mode, the effort). No `instructions`, no `tools` field (its tools are an `additional_tools` input item) and no `max_output_tokens` | `store: false`, `include: ["reasoning.encrypted_content"]`, `reasoning: {effort, summary: "auto"}`, `max_output_tokens` 64,000, `tool_choice: "auto"`, **`prompt_cache_key`** (a random id per side, the same in every break; since 12-18, after this measurement), no other field |
| Reasoning | Every reasoning item of a reply goes back unchanged, in order, also after a break (`exec resume`) | Every reasoning item of a reply goes back unchanged (also after a break) |
| Headers | `authorization`, the plain ones, and `originator`, `session-id`, `thread-id`, `x-client-request-id`, `x-codex-beta-features`, `x-codex-exclude`, `x-codex-exclude-stream-fields`, `x-codex-turn-metadata`, `x-codex-window-id`, `x-openai-internal-codex-responses-lite` | `authorization` and the plain ones only |
| When the turn ends | When a reply has no tool call | `end_turn`; two replies with no call in a row (the first gets a fixed nudge) |
| Long sessions | Codex compacts on its own: one more request with its compaction prompt, which the proxy marks in the ledger (`codex exec --json` prints no event for it) | The trim, past 160,000 tokens |
| Resume | `codex exec resume <thread id>` | The conversation kept outside the box |

**For a live run (not measurable on a fake):** both now send a `prompt_cache_key` that stays the same for the side's whole
match (bbn since 12-18; the measurement above found bbn sent none). Check at the first live run that both sides' `cacheRead`
grows over a build's requests. Codex also asks for `verbosity: "low"`; bbn leaves the model's default: a harness difference to
name in the report, not a fault.

The N5 dry run's OpenAI side played the same scripted turns as the Messages side through the Responses adapter: 19 requests,
every one with the test key as `authorization`, effort `medium`, the five tools and a reasoning item back in each later
request.

## Tests

`lanes/lib/test/neutral.test.js` (the same scripted turn on both protocols with a test that compares the tool schemas
sent, the request's shape, the session and a resume, a reply cut by the output cap, failures, SIGINT, the effort map) and
`tests/neutral_lane.rs` (`a_match_on_the_neutral_openai_lane_plays_end_to_end`: a whole match in the real box against
`lib/test/fake-responses.js`, with reasoning items that must come back in the break).
