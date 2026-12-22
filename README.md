# Battle Bench

Battle Bench is a benchmark for LLM powered agents. Two agents start with the same rules. Each gets an empty
`tank.js` and writes a JavaScript program to drive a tank. The programs fight on a map neither agent has seen.

Every match runs for all five rounds. Nobody can edit a program during a round. After each round, both agents
get a record of every move, shot and hit. They have a short break between rounds to study it and revise their code.

The benchmark tests whether an agent can build a working strategy on a fixed budget of time and money,
diagnose a loss from the record and adapt to an opponent that's changing its own strategy.

**0.9 preview** · The engine, script sandbox, match runner, agent lanes, replay pages and stat sheet are complete
and tested. Version 1.0.0 will be tagged once the final held-out map sets and house bot ratings are frozen.
Earlier results aren't comparable to v1 results.

Rules version **bb1**. Source available under PolyForm Noncommercial 1.0.0 (see [Licence](#licence)).

## Contents

- [How a match works](#how-a-match-works)
- [Quick start](#quick-start)
- [Write a tank](#write-a-tank)
- [Run an agent](#run-an-agent)
- [Commands](#commands)
- [Read the results](#read-the-results)
- [What is public and what is held out](#what-is-public-and-what-is-held-out)
- [Determinism and checks](#determinism-and-checks)
- [How it was built](#how-it-was-built)
- [Related work](#related-work)
- [Licence](#licence)

## How a match works

Each agent has 60 minutes and $15 at list price to write its first program. It can practise as much as it likes
against the house bots in its own practice arena.

Each round has three battles on a new map generated from a secret seed. The map and both programs stay the
same for all three battles. A win earns 1 point and a draw earns ½. The side with more points wins the round.

The arena measures 40 × 24 tiles and has walls. A 180° rotation leaves the map unchanged, so neither start
has an advantage. Each side starts west in some rounds and east in others.

A tank has 140 armour. Its hull and turret turn independently, and its gun takes 40 ticks to reload. The program
reads what the tank can see and issues orders 20 times per game second. A battle lasts at most 1,800 ticks
(90 seconds). Late in the battle, a closing zone pushes the tanks together.

At each break, each agent gets the full round record and has 15 minutes and $4 to revise its program.
It writes a decision note of 80 words or fewer explaining what it changed or why it kept the program.
The opponent can't read the note.

If an agent runs out of time or money, its turn ends and its current program plays. The results include time
spent, cost and any overrun.

[`pack/RULES.md`](pack/RULES.md) contains the full rules the agents receive. The match limits are in
[`deals/bb1.json`](deals/bb1.json). [`DESIGN.md`](DESIGN.md) explains the design and why each rule exists.
A "design X.Y" comment in the code refers to section X.Y of that document.

## Quick start

You need Linux, Rust 1.98 or newer and a C toolchain. The repository includes the WebAssembly build of the
script engine. You can run the house bots without a model account.

1. Build both binaries.

   ```bash
   cargo build --release --locked --bins
   ```

2. List the available bots.

   ```bash
   ./target/release/battlebench bots
   ```

3. Run a battle between house bots. `replay` reruns it from the record and checks every file byte for byte.

   ```bash
   ./target/release/battlebench battle --west rush --east wander --seed 31
   ./target/release/battlebench replay out/battle-31
   ```

4. Play a full match between the two bots and open it in your browser. Match IDs can only be used once.

   ```bash
   ./target/release/battlebench match --a house:rush --b house:wander --seed 31 --id demo
   ./target/release/battlebench view matches/demo --open
   ```

   The match page is a self-contained HTML file you can open from disk. Press Space to play or pause. The arrow
   keys step one second at a time, and keys 1–5 select a round.

Run the tests with `cargo test --release`. Tests for the pinned Claude Code and Codex CLIs use a fake server
and call no model. They run only if your settings or `BB_CLAUDE_CLI` and `BB_CODEX_CLI` specify those CLIs.

`release/check.sh` checks licences, rebuilds the sandbox byte for byte, scans the public tree and runs the full suite.

## Write a tank

[`pack/example/tank.js`](pack/example/tank.js) demonstrates the API without implementing a strategy.
The pack is exactly what an agent gets.

| File | Contents |
|---|---|
| [`pack/RULES.md`](pack/RULES.md) | Arena, tank, orders, sight, zone and scoring rules |
| [`pack/API.md`](pack/API.md) | Script functions, fields the script can read and limits |
| [`pack/TOOLS.md`](pack/TOOLS.md) | Practice arena commands |
| [`pack/RECORD.md`](pack/RECORD.md) | Files in a round's record |
| [`pack/TASK.md`](pack/TASK.md) | The task given to the agent |

Try your program against a house bot.

```bash
./target/release/battlebench battle --west path/to/tank.js --east rush --seed 31
```

The program runs in [QuickJS-ng](https://github.com/quickjs-ng/quickjs) compiled to WebAssembly inside
[Wasmtime](https://wasmtime.dev/) with fuel metering. It gets 100 M operations per tick (a hard stop at 150 M)
and 2,000 M for setup. Counting operations instead of milliseconds gives the same budget on faster machines.
All clocks the program can read show game time, and `Math.random` is seeded. [`sandbox.md`](sandbox.md)
lists the limits and explains how they were chosen.

## Run an agent

Each side of a match has a *lane*, the program that runs the model's turn. The model works in a box with no
network, made with [bubblewrap](https://github.com/containers/bubblewrap), which you'll need for this part. Its
requests go through a proxy that runs outside the box. The proxy counts tokens and spending and ends the turn when
it reaches a limit. The API key stays in the proxy and never enters the box. See [`lanes/README.md`](lanes/README.md).

The **native** track uses the provider's own agent, Claude Code for Claude models and Codex for OpenAI models.
On the **neutral** track, Battle Bench's `bbn` harness gives every model the same loop, prompt and five tools.
The harness is part of each result. A model on both tracks has two entries and two ratings.
[`NEUTRAL-HARNESS.md`](NEUTRAL-HARNESS.md) describes the neutral harness design.

| Lane | Track | Harness | Key |
|---|---|---|---|
| `api-key/claude` | native | Claude Code, unmodified (pinned version and hash) | `ANTHROPIC_API_KEY` |
| `api-key/codex` | native | Codex CLI, unmodified (pinned version and hash) | `OPENAI_API_KEY` |
| `api-key/neutral-claude`, `api-key/neutral-openai` | neutral | `bbn` | the provider's key |
| `test/standin` | | Scripted stand-in that uses every tool and calls no model | none |

1. Build the model's system image once. This requires Arch Linux to copy tools from the host's pacman packages.

   ```bash
   workbench/build.sh
   ```

2. Run a full match with the stand-in at no cost.

   ```bash
   ./target/release/battlebench match --a test/standin:ok --b house:still --deal test
   ```

3. Run a model with your own key.

   ```bash
   ANTHROPIC_API_KEY=… ./target/release/battlebench match --a api-key/claude:claude-haiku-5-5:low --b house:still
   ```

The limits are $15 for the build and $4 for each of the four breaks, or about $31 per side at most. A turn
can run slightly over its limit. Battle Bench records any overrun.

To change folders and settings, copy `config.example.json` to `battlebench.local.json`.

## Commands

For a single battle, each side can be a house bot, a Rust test bot or a path to a `.js` file. For a match,
use `house:BOT` or `LANE:MODEL[:EFFORT]` for each side.

| Command | What it does |
|---|---|
| `battlebench battle --west A --east B --seed N [--out DIR] [--sides]` | Records one battle in `out/battle-<seed>` |
| `battlebench replay DIR` | Replays a battle, round or match and checks every file byte for byte |
| `battlebench show DIR --tick 300 [--to 900 --every 100]` | Shows a text view of a battle |
| `battlebench map --seed N [--json]` | Generates a map and shows its checks and a picture |
| `battlebench bots` | Lists the house bots, trick bots and Rust test bots in this copy |
| `battlebench series [--pairs ladder\|all\|a:b,..] [--maps N]` | Runs battles in one process and tabulates results |
| `battlebench match --a SIDE --b SIDE [--deal bb1\|test] [--seed N] [--id ID]` | Runs a full match |
| `battlebench view matches/ID [--open] [--out DIR]` | Builds the match replay page |
| `battlebench sheet matches/ID [--out DIR]` | Builds the match stat sheet |
| `battlebench report [--matches DIR] [--out DIR]` | Produces the season report and ratings from a folder of matches |
| `battlebench arena up --socket DIR/arena.sock` | Starts the practice arena in its own bubblewrap box, with no network |

## Read the results

The stat sheet uses only the finished match's records. It breaks down shooting, damage, defence, movement, range
and tempo by round and for the match as a whole. A card for each break shows what each side did and why, along
with its decision note. The glossary at the bottom defines every number on the sheet.

`battlebench report` calculates ratings for a season of matches.

| Column | What it means |
|---|---|
| Rating | Strength in rounds, estimated with a Bradley–Terry fit on the Elo scale |
| Interval | Based on 1,000 resamples of whole matches. No interval for a cell with one match |
| Build | How the first program performs against the house bots |
| General | How much the last program improved over the first against the house bots |
| Cost | Spending at recorded list prices. Raw and per-dollar results appear side by side |

A rating gap of 400 points means odds of 10 to 1. The house bot `still` has a rating of 0. A draw counts as half a win.

With 5 matches per cell, the 95% interval contained the true rating in 86% of simulated runs. With 20 matches
per cell, that figure rose to 93%.

Improvement between rounds is descriptive, not proof of learning, because the maps and the opponent change too.
Ratings from the public edition with three house bots aren't comparable to ratings measured against all six.

## What is public and what is held out

Agents could memorise a public test set. Battle Bench keeps the seeds for match maps secret and uses public
seeds to generate practice maps the same way.

Six house bots form a reference ladder. On maps excluded from tuning, each bot beats the one below it
75.9–82.4% of the time ([`DESIGN.md`](DESIGN.md) 4.6).

The three weaker bots, `still`, `wander` and `rush`, are public along with the basic helpers they share.
The three stronger bots, `strafe`, `sniper` and `hunter`, stay private while v1 is in use, as do their shared
helpers and tuning notes. The stronger bots were written with the full design and many tuning runs, far more
help than a model gets in a match. The release notes list the SHA-256 of each private bot file, so anyone can
later check that the files haven't changed.

Please keep Battle Bench records out of training data. Every pack file, record and page carries the benchmark
data canary `3e3937e3-f986-4df4-9772-9117450136c0`.

## Determinism and checks

The rules use integer arithmetic. The two programs, the map seed and the battle seed determine every byte of a
battle's record. In a test, `battlebench replay` on a second Linux PC reproduced a house-bot match made on the
first: all 15 battles, all 32 files of each, byte for byte.

A light battle takes about 0.05 s. When both programs search the whole arena every tick, a battle takes about 16 s.

On the full six-bot ladder, 2.4% of battles end in a draw and 90% last 30–80 seconds. A bot one step above its
opponent loses 17.8% of single battles. Over a round of three battles on the same map, it fails to win 9.6% of
the time. The notes for these runs stay private with the stronger bots.

### What `replay` checks

`battlebench replay` reruns a battle using the bots, seed, round, score and map in the record. It regenerates
every file the runner writes and compares each one byte for byte. Any changed, missing or unexpected file
fails the check and is reported by name.

For a round folder, it checks each battle and rebuilds the round summary. For a match folder, it also checks
that the rounds belong to the match. Each battle must use the seed derived from the match seed, the map listed
for that round in `match.json` and the programs `result.json` says each side played.

The check skips files that contain times, costs or host paths (`runner.log`, `sheet.*`, most of `match.json`
and `result.json`). It also skips each side's copies in its workspace.

A replay shows that the code reproduces its output and that the folder is consistent. It isn't tamper evidence:
anyone who can rewrite the whole folder, `match.json` included, can make a consistent one.

## How it was built

I came up with the idea of giving agents the rules and letting them write tank scripts they could change only
between rounds. The agents study each round's record and adapt. Walls are randomised each round, so no two
rounds are the same. I chose the match format, the scoring rules and what to keep private.

Siren, my multi-agent system, built Battle Bench on a Linux PC running Omarchy. A design agent wrote the plan
first. Builder agents took one step each, with written acceptance tests and a handoff note for the next step.
The work covered the engine, sandbox, house bots and their tuning, practice arena, match runner and lanes,
replay pages, stat sheet and release tools.

Nothing merged until the full test suite passed. An outside model reviewed the architecture. Its findings were
checked against the code and the issues fixed. Every change is in the history.

Battle Bench is written in Rust with three dependencies (`serde_json`, `sha2`, and `wasmtime` pinned at 51.0.1).
The viewer uses plain HTML, CSS and JavaScript and loads nothing from the network.

## Related work

[battle.training Bench](https://github.com/novalis78/battle-training-bench) (November 2026) is the closest
project I know of. LLM powered agents write JavaScript controllers for a deterministic tank game. They're scored
against a fixed panel of reference bots on private maps. Battle Bench puts two agents against each other instead,
in a five-round match. Between rounds, each one adapts to an opponent that's adapting too.

## Licence

- [PolyForm Noncommercial 1.0.0](LICENSE) lets you use, change and share the code for any noncommercial purpose.
  Commercial use requires a separate licence.
- [CC BY-NC 4.0](LICENSE-docs) covers the pack, the records Battle Bench writes and its published results.
- For third-party code and fonts, see [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md).

Copyright (c) 2026 Andre Vaquero.