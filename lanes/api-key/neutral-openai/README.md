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
| Not sent | temperature, top-p, `previous_response_id`, `prompt_cache_key`, any provider tool. OpenAI caches the prompt's prefix on its own |
| A turn ends | as on the Messages protocol: `end_turn`; two replies in a row with no call; a reply cut by the output cap (the continue text); a message that is a refusal; the limits; SIGINT. A failed response (`server_error`, a 429, a 5xx, a stream that stops) is a retry; the request's own errors (`context_length_exceeded`, `invalid_prompt`) end the turn |

Tokens, cost and the reported model are counted by the proxy as for Codex (`lib/responses.js`): `input` less cached,
`cacheRead`, `output` with the reasoning tokens (`thinking`); the reported model is the `openai-model` header.

## Tests

`lanes/lib/test/neutral.test.js` (the same scripted turn on both protocols with a test that compares the tool schemas
sent, the request's shape, the session and a resume, a reply cut by the output cap, failures, SIGINT, the effort map) and
`tests/neutral_lane.rs` (`a_match_on_the_neutral_openai_lane_plays_end_to_end`: a whole match in the real box against
`lib/test/fake-responses.js`, with reasoning items that must come back in the break).
