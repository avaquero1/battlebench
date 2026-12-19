# Release tools

Everything needed to check a release, make the public tree and pack the v1 environment.

```
release/check.sh                       # the release check: all of the below must pass
release/export.sh DEST [REV]           # the public files of REV (default HEAD) into DEST, then the scan
python3 -I release/public.py list      # the files of HEAD that release/public.txt lets out
python3 -I release/public.py scan DIR  # scan a tree; exit 1 on any finding
release/archive.sh OUT [--sets DIR]    # bb1-env-public.tar.zst and bb1-env-private.tar.zst, with SHA256SUMS
python3 -I release/notices.py [--check]  # the crate table of THIRD-PARTY-NOTICES.md, from cargo metadata
```

## The release check

`release/check.sh` runs, in order:

1. the licence check: `cargo test --test licences` (below) and `release/notices.py --check`;
2. the guest rebuilt byte for byte: `sandbox/build.sh --check`;
3. the export of HEAD into a temporary folder, and its scan;
4. the whole test suite: the test binaries of `cargo test -j 2 --release`, three at a time (`BB_CHECK_SLOTS`; 1 runs
   them one after another, as `cargo test` does), the slowest first by the last check's times
   (`target/release-check-times.txt`), then the doc tests. Each result line ends with its binary and time.

It prints `release check: all passed`, or the steps that failed (and the test binaries that failed), and exits 1.

## Licences

| File | What it covers | Text from |
|---|---|---|
| `LICENSE` | The code: PolyForm Noncommercial 1.0.0, with its Required Notice line | https://raw.githubusercontent.com/polyformproject/polyform-licenses/1.0.0/PolyForm-Noncommercial-1.0.0.md (the PolyForm Project's own copy of https://polyformproject.org/licenses/noncommercial/1.0.0) |
| `LICENSE-docs` | The pack (`pack/`), the records and published results: CC BY-NC 4.0 | https://creativecommons.org/licenses/by-nc/4.0/legalcode.txt |
| `THIRD-PARTY-NOTICES.md` | What others made: QuickJS-ng, the Unicode data, wasi-libc (musl, cloudlibc, dlmalloc), Geist, every Rust crate | each project's own licence files |

Each licence file is a short header, an empty line, then the official text byte for byte. `licence-texts.txt` holds
each text's SHA-256 and URL, and `tests/licences.rs` checks them.

**The licence check** (`tests/licences.rs`) reads `cargo metadata` offline. Every package in `Cargo.lock` must have a
licence expression that the list in `allowed-licences.txt` can meet on its own (`MIT OR GPL-3.0` passes through MIT;
`MIT AND GPL-3.0` fails; no licence fails). Battle Bench itself must be `PolyForm-Noncommercial-1.0.0`. The test also
proves the check refuses a planted GPL package, and that `THIRD-PARTY-NOTICES.md` has a row for every crate.

## The canary

`record::CANARY` is one line with a fixed GUID (`3e3937e3-f986-4df4-9772-9117450136c0`). Every file in `pack/` ends
with it, every record's `summary.json` (and so `replay.json`) has it as `"canary"`, and so does a match's
`result.json`. It marks them as benchmark data that should stay out of training sets. `tests/canary.rs` checks it.

## The public export

- **`public.txt`** is the allow-list: only the paths it matches leave the repository, in the export and in the public
  history. One pattern a line: a path, a folder ending in `/`, `*`, `**` and `{a,b}`.
- **The house bots** are one line of it: `js/house/{still,wander,rush}.js` makes those three public, and
  `js/house/{still,wander,rush,strafe,sniper,hunter}.js` all six. `js/house/lib.js`, the helpers every bot uses, is
  always public. `js/house/lib-strong.js`, the helpers only `strafe`, `sniper` and `hunter` use (shell dodging, curving
  leads, skirmishing), is always private, as is `tuning.md`: both are in `private.txt`. A bot's script is `lib.js`, then
  `lib-strong.js` where it is present, then the bot's own file. `build.rs` builds the bots whose files are there, so the
  public copy builds with whichever bots it has.
- **`export.sh DEST [REV]`** copies the listed files of REV with `git archive` into an empty folder outside the
  repository (`target/` is allowed, for the tests), then scans it.
- **The scan** (`public.py scan`) fails on:
  - a file `public.txt` doesn't list, a symbolic link or a `.git` folder;
  - a path the private list names, or a house bot `public.txt` leaves out;
  - a match folder whose `match.json` names a lane other than a test lane;
  - in any file's text, binaries included: e-mail addresses (not `@bench.invalid` or `example.com`), IP addresses
    (not `127.0.0.1` or `0.0.0.0`), home folders (not the box's `/home/model`), task ids, paths into the private
    workspace, names of private files, "Step N" wording (code and docs say what the code does, not which build step
    made it), and the private words (people's names, host names).

  The private list, the private words and the allowed
  exceptions are kept out of the public tree; without them the scan still runs every other check, and says so.

## The v1 environment archive

`archive.sh OUT [--sets DIR] [--rev REV]` writes:

| File | What |
|---|---|
| `bb1-env-public.tar.zst` | The export of REV: the engine, the guest, the pack, the prompts, the deals, the scoring code, the public house bots |
| `bb1-env-private.tar.zst` | `private/seed`, `private/maps/` (the match sets and the gauntlet maps, as `battlebench mapset` wrote them; `--sets` points elsewhere) and the house bots and `js/house/lib-strong.js` that `public.txt` leaves out |
| `bb1-env-*/SHA256SUMS` | Every file of that part |
| `SHA256SUMS` | Both archives. Its SHA-256 is the environment id |

The bytes repeat and depend only on the files: names sorted, owner 0, every mtime 0, `zstd -19` on one thread. The public part must
pass the scan, and no file may be in both parts. `tests/archive.rs` builds it twice from the private sets and
compares (it is skipped in a copy without them).
