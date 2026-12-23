# The script sandbox: versions, budgets, speed

How each tank's JS script runs: QuickJS-ng compiled to WebAssembly, inside Wasmtime, with its CPU counted in fuel.
Built and measured in December 2026. The code is `src/sandbox.rs` (host), `sandbox/guest.c` (the C side inside the VM)
and `sandbox/build.sh`. The tests are `tests/sandbox.rs`.

## Pinned versions and where they came from

| What | Version | From | Checked by |
|---|---|---|---|
| QuickJS-ng | v0.18.0 (2026-11-01) | `github.com/quickjs-ng/quickjs/archive/refs/tags/v0.18.0.tar.gz` | SHA-256 `28bcd89aa3683fd2a946537e5ce3f11cc46b5cbf3383c7561aaef3df5ff9f1dd` in build.sh |
| wasi-sdk (clang 23, wasm-ld) | 34 (2026-08-25) | `github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-34/wasi-sdk-34.0-x86_64-linux.tar.gz` | SHA-256 `b761e3a0…b2c4`, the same as GitHub's own digest for the asset |
| wasi-libc | tag `wasi-sdk-34` | `github.com/WebAssembly/wasi-libc/archive/refs/tags/wasi-sdk-34.tar.gz` | SHA-256 `21bc47f96cf0eb535e532697dce4cdfdbc91f59223bdc00d8495d191888c5fe8` |
| CMake (only to build wasi-libc once) | 3.31.6 | PyPI, run as `uvx --from cmake==3.31.6 cmake` | the exact version pin |
| wasmtime (Rust crate) | =51.0.1 (2026-12-04) | crates.io; features `cranelift`, `runtime`, `std` only | `Cargo.toml` pins it exactly; `Cargo.lock` (committed) pins every crate under it |
| Rust | rustc 1.99.0 (the machine's toolchain) | rustup, already installed | `rust-version = "1.98"` in Cargo.toml (wasmtime 51 needs it) |
| The guest | `sandbox/quickjs.wasm`, 1.0 MB | built by `sandbox/build.sh`, committed, embedded with `include_bytes!` | SHA-256 below; `sandbox/build.sh --check` rebuilds and compares byte for byte |

`sandbox/quickjs.wasm` SHA-256: `f5bd801731e45909dec9d9678861503dc6032584f2138612a40eda42794f8ecd`. Every
record's `summary.json` carries it (`sandbox.guest_sha256`) with the limits below (`sandbox.tick_ops`, …). The build is
reproducible: `sandbox/build.sh --check` gave the same bytes (local paths are mapped out with `-ffile-prefix-map`).

wasi-sdk 34 was picked over 35 (then five days old) and wasmtime 51.0.1 over 52.0.0-rc.1, to stay on settled releases.
Nothing is installed system-wide; downloads and the rebuilt libc live in `.toolchain/` (git-ignored, about 0.9 GB).
Only `sandbox/build.sh` needs them; `cargo build` needs nothing but crates.io.

### The one patch: wasi-libc without bulk memory

wasi-sdk's prebuilt libc uses the bulk-memory instructions (`memory.copy`, `memory.fill`) in memcpy, memset, calloc,
realloc and printf. What one `memory.copy` costs depends on the Wasmtime version: when it is 1 op whatever its size, a
script can move tens of MB per op (for example `bigTypedArray.copyWithin` in a loop) and run for minutes inside its
budget. The pinned version charges 1 op per byte. Without those instructions it doesn't matter. So:

- `build.sh` rebuilds wasi-libc for the MVP feature set (`-mcpu=mvp`), with one line patched out (wasi-libc forces
  `-mbulk-memory` on memcpy/memmove/memset; its plain C fallback is used instead), and builds QuickJS and the guest the
  same way. Every byte moved now costs ops.
- Wasmtime is configured with `wasm_bulk_memory(false)`, so a guest that used those instructions would be refused at
  load time. That is a hard guarantee, not a convention.

## How it works

- **One VM per tank per battle**, a Wasmtime instance of the guest, on the script's own thread (16 MiB stack; the
  guest's native stack is capped at 8 MiB by Wasmtime). A crash of the VM is a trap that throws the VM away; it can't
  take the engine with it.
- **Fuel** is Wasmtime's count of executed Wasm instructions. Ops = fuel. The host sets the fuel before each call.
- **Soft stop**: QuickJS calls an interrupt handler once in 10,000 function calls and loop jumps; `guest.c` asks the
  host for the fuel left and stops the script when it has used its budget. QuickJS-ng raises that as an uncatchable
  error: `catch` and `finally` don't run, the stack unwinds, globals stay. Overshoot measured: 1.6 M ops for a plain
  loop, and up to 46 M for loops with array or string built-ins. From an average of about 5,000 ops per call or jump on
  (100,000 in `setup`) the hard stop can come first: in a tick it did in 22 of 35 endless loops with everyday bodies
  (`slice`, `indexOf`, `JSON.stringify` and the like). Queued promise jobs are checked between jobs too.
- **Hard stop** at 1.5 × the budget: Wasmtime traps out of fuel (built-ins like `'x'.repeat(1 << 24)`, `join`, typed
  array `fill`/`sort`/`reverse` don't poll the handler). The VM is thrown away; at the next tick a new VM runs the
  top level and `setup` again, then `tick`. The hard stop falls on the same instruction on every machine.
- **Memory**: QuickJS's heap limit is 64 MiB (`JS_SetMemoryLimit`); the Wasm linear memory is capped at 80 MiB by a
  `ResourceLimiter`. Running out is an `InternalError: out of memory`. **QuickJS-ng makes every InternalError
  uncatchable** (out of memory, string too long), so the tick fails with an error and the VM and its globals stay. A
  script that filled the heap with typed arrays can free them on a later tick and go on (a test shows it). With many
  small objects the VM is mostly lost first: the garbage collector visits every live object (about 500 ops each) inside
  the running tick and doesn't poll the handler, or the next `view` doesn't fit into the heap any more.
- **Stack**: QuickJS's limit is 1 MiB of its C stack (in linear memory); deep recursion is a catchable `RangeError` at
  about 3,000 plain JS calls (about 600–900 through `map`, `sort` or a JSON replacer). The native stack (8 MiB) never
  runs out first: a JS call takes about 350 bytes of the 1 MiB and about 700 of the 8 MiB. With a 1 MiB native stack
  the trap came first, so the native stack was raised and the work moved onto the script's own thread.
- **100 restarts** in a battle make the script dead: the 100th restart's error says `dead script: 100 restarts this
  round`, every later tick has the outcome `dead` in orders.csv (no orders, 0 ops, no more error events).
- **No real clock, no real randomness.** The guest is a WASI reactor with no file, network or thread access. The WASI
  calls libc makes are answered by the host: every clock reads the game clock (tick × 50 ms since the battle began, so
  `Date.now()`, `new Date()` and `performance.now()` all agree; `setup` sees 0); `random_get` gives zeros; file calls
  fail; `proc_exit` breaks the VM. QuickJS seeds its own hash tables from the clock at start-up, which is now always 0,
  so hash order and the ops count are the same every run.
- **`Math.random`**: QuickJS-ng has no host-supplied random seed (there is no `JS_NewRuntime3` or the like; it
  seeds from the time of day). So `Math.random` is replaced at start-up by a C function: xoshiro256** seeded by
  splitmix64 from `game.seed`, 53 random bits in [0, 1). `game.seed` is the tank's 64-bit seed (`derive(battle seed,
  side)`) shifted right by 11, so a JS number holds it exactly and a script can rebuild the stream. A restarted VM
  starts the stream again from the same seed.
- **`console.log`** (also `info`, `warn`, `error`): objects as JSON; strings, errors, functions and the rest with
  `String()`; one line at most 4 KiB; 64 KiB a battle, lines that no longer fit counted in `log_dropped`.

## The API as built (`pack/API.md` is the scripts' own copy)

`setup(game)` is optional; `tick(view)` is called every tick and returns the orders. All numbers are in tiles, tiles
per tick and degrees, as decimals made from the engine's integers.

```js
game = { width: 40, height: 24,
  walls: [".......#…", …],             // rows; walls[y][x] is "#" (wall) or "."; the arena's edge is not in them
  rects: [[7, 0, 1, 4], …],            // the same walls as rectangles [x, y, w, h], in tiles
  me: {x, y}, enemy: {x, y},           // the starts
  side: "west" | "east", round: 1, score: {me, enemy},
  seed,                                // Math.random's seed (53-bit integer)
  rules: { width, height, max_ticks, tank_radius, armour, speed_ahead, speed_reverse, accel, decel,
           hull_turn, turret_turn, reload, shell_speed, shell_radius, muzzle, damage,
           zone_start, zone_end, zone_final: [x1, y1, x2, y2], zone_damage } }
view = { tick,
  me: {x, y, hull, speed, turret, armour, reload},
  enemy: null | {x, y, hull, speed, turret, armour},
  shells: [{x, y, heading, mine}],     // the shells in sight
  zone: {x1, y1, x2, y2},              // the safe area
  ops,                                 // ops its script used last tick
  last: [ {type: "hit", damage, heading} | {type: "enemyHit"} | {type: "burst", x, y}
        | {type: "bump", by: "wall" | "tank"} | {type: "zone", damage} | {type: "failed"} ] }
orders = { drive, body, turret, fire, marks: [{x, y, text}] }   // every field optional
```

From floats to the engine's integers: positions and drive × 1000, headings × 10, rounded half away from zero. Drive
is clamped to −1..1 (±Infinity too); headings wrap. Bad orders are dropped and each becomes a `warning` event (the
other orders still apply): NaN or a non-number drive; a non-finite or non-number heading; `fire` that isn't true or
false; a mark without finite `x` and `y`; `marks` that isn't an array; an unknown key such as `turrent`; returning a
non-object or a Promise. `undefined` and `null` mean "not given". Only the first 4 marks are read; a mark's text is
`String(text)`, at most 40 characters. To keep the record small, a battle keeps the first 200 warnings and the first 50
errors with their stacks; later errors keep their first line.

## The ops budgets: calibrated

`battlebench calibrate` measures it. The machine: AMD Ryzen 7 PRO 5750GE, one core per battle.

| Measure | Result |
|---|---|
| One full-arena path search (`js/pathfinder.js`: BFS from the goal to every open tile, 8 neighbours, no corner cutting, typed arrays) | **47.9 M ops** (47.4–48.2 M over 5 maps) |
| Time per op on this machine | 0.088 ns: 1 M ops ≈ 0.09 ms; 100 M ops ≈ 8.8 ms. On the second PC (below): 0.080 ns |
| A plain loop step (`s += i`, global `s`) | about 860 ops; an empty `tick` about 9,000 ops |
| The example script (`js/example.js`) | 15–30 thousand ops a tick |
| A new VM (instantiate, top level, `setup` of the example) | about 1 ms |
| Compiling the guest | 1.2 s, once per process |

Ops are cheap in time (Wasmtime counts `local.get`, constants and the like, which cost nothing once compiled), so the
first draft's budget of 10 M ops (written down before any measurement) is only about 0.9 ms and **does not buy one
path search**. The draft's two aims (about 5 ms, and a whole-arena path search every tick) both point to about 50 M. **Set in `Limits::BB1`:**

| Limit | First draft | Calibrated | Why |
|---|---|---|---|
| Ops per tick | 10 M | **100 M** (hard stop 150 M) | two full path searches with room for the rest of a tick; about 9 ms here |
| Ops for the top level + `setup` | 500 M | **2,000 M** (hard stop 3,000 M) | about 40 path searches (precomputing tables); about 0.18 s; keeps a restart storm bounded |
| Memory, stack, log, marks, restarts, file size | 64 MiB, 1 MiB, 64 KiB, 4, 100, 256 KiB | unchanged | |

## Battle speed (measured)

One core of a second PC with an 8-core Intel processor, otherwise idle, tick budget 100 M (`battlebench calibrate`):

| Battle | Ticks | Time | Per tick |
|---|---|---|---|
| Rust bots only | 1,800 | under 0.01 s | about 1 µs |
| `example.js` vs `seeker` | 1,235 | 0.02 s | 17 µs |
| `pathfinder.js` (a full search every tick) vs `example.js` | 875 | 3.5 s | 4.0 ms |
| `pathfinder.js` vs `pathfinder.js` | 730 | 5.7 s | 7.8 ms |
| `spin.js` vs `spin.js` (both use the whole budget every tick) | 1,114 | 11.9 s | 10.6 ms |
| `crash.js` vs `crash.js` (hard stop every tick, dead after 100) | 1,114 | 2.4 s | 2.2 ms |

So a full 1,800-tick battle costs about 0.03 s for light scripts, about 14 s when both search the whole arena every
tick, and about 19 s when both use their whole budget every tick (the first draft guessed 0.5–3 s typical and 30–60 s
worst). The worst case of all is a script whose `setup` uses its 2,000 M ops and whose `tick` hard-stops: 100 restarts ×
(3,000 M + 150 M) ≈ 25 s per side, once. (With the draft 10 M budget the worst case was 1.5 ms a tick.)

## Determinism

- Fuel counts, soft and hard stops, `Math.random`, the clock and QuickJS's hash seed are all fixed by the inputs.
- Wasmtime: NaN canonicalisation on, SIMD and relaxed SIMD off, bulk memory off, no WASI crate, no epochs.
- Tests: a battle with a JS side replays byte-identical (both sides, two seeds), and runs twice in one process with
  the same files for every point of view. `battlebench replay` refuses a record whose `scripts/<side>.js` doesn't
  match the hash in the bot's name.
- Tested on two machines: the 15 battles of a match between house bots, played on the PC with the Intel processor,
  replay byte for byte on the one with the AMD processor. The one machine-dependent thing left is the native stack
  depth, which only matters if the 8 MiB native stack is reached before QuickJS's 1 MiB limit; measured margin is about
  4×.
