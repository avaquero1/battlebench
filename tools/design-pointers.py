#!/usr/bin/env python3
"""Every "design X.Y" pointer in the public files, and the heading it lands on.

  python3 -I tools/design-pointers.py [--out FILE]

The code and the docs point into two design documents by section number: DESIGN.md (the game, the engine, the maps, the
match, the scoring, the viewer, versions) and NEUTRAL-HARNESS.md (the neutral harness, bbn). Their numbers overlap, so a
pointer goes to NEUTRAL-HARNESS.md when it says so ("the neutral harness design 7.2", "neutral-harness design 7"), when
it sits in the neutral harness's own code (FILES below), or when it is one of the few lines in LINES below; every other
pointer goes to DESIGN.md.

The files read are the tracked files that release/public.txt lets out, as they are in the working tree, plus README.md.
It prints one line for each distinct pointer: the document and heading it lands on, and where it is used. Exit 1 when a
pointer has no heading.
"""
import importlib.util
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOCS = {"design": "DESIGN.md", "harness": "NEUTRAL-HARNESS.md"}

# The neutral harness's own code: a bare "design X.Y" here means NEUTRAL-HARNESS.md.
FILES = re.compile(r"^(lanes/lib/neutral/|lanes/lib/neutral-turn\.js$|lanes/lib/test/neutral\.test\.js$"
                   r"|tests/neutral_dry\.rs$|tests/harness\.rs$|src/harness\.rs$)")
# Lines elsewhere whose bare pointer means NEUTRAL-HARNESS.md, by a piece of their text.
LINES = [
    ("src/runner.rs", "the harness is a variable (design 7.2)"),
    ("src/prices.rs", "The neutral harness's trims (design 5.1)"),
]

NUM = r"\d+(?:\.\d+)*"
# "design 4.6, 2.7", "design 2.4-2.6", "design 4.1/4.5", "design, 1.5, 2, 6", "design 2.3, 2.5 and Appendix B",
# "design.md section 1-3", "the design asks (4.2: ...)", "design's numbers (4.1, 4.5)", "design_7_2" in a test's name.
POINTER = re.compile(
    r"(?P<who>(?:the )?neutral[- ]harness design|design(?:\.md)?(?:'s numbers| asks| leaves out(?: of the benchmark)?)?)"
    r"(?P<sep>,? (?:section )?\(?|_)"
    rf"(?P<nums>{NUM}(?:(?:, | and |/|-|–| ?\(|_){NUM}|(?:,? and | )Appendix [A-Z])*)",
    re.IGNORECASE)
NOT_OURS = re.compile(r"Screeps Bench(?:'s)? design|its design", re.IGNORECASE)


def public_files():
    sys.dont_write_bytecode = True  # no __pycache__ left in release/
    spec = importlib.util.spec_from_file_location("public", os.path.join(ROOT, "release", "public.py"))
    public = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(public)
    pats = public.patterns("public.txt")
    tracked = subprocess.run(["git", "-C", ROOT, "ls-files", "-z"], capture_output=True, check=True).stdout
    files = [f for f in tracked.decode().split("\0") if f and public.matches(f, pats)]
    for extra in ("README.md", "DESIGN.md", "NEUTRAL-HARNESS.md"):
        if extra not in files and os.path.exists(os.path.join(ROOT, extra)):
            files.append(extra)
    return sorted(f for f in files if f not in DOCS.values())


def sections(doc):
    """Section number (or "Appendix B") -> its heading line, for one design document."""
    heads = {}
    path = os.path.join(ROOT, doc)
    if not os.path.exists(path):
        return heads
    for line in open(path, encoding="utf-8"):
        m = re.match(r"^#{2,4} (?:(\d+(?:\.\d+)*)\.? |(Appendix [A-Z])\b)", line)
        if m:
            heads.setdefault(m.group(1) or m.group(2), line.strip())
    return heads


def numbers(nums):
    """The section numbers a pointer names: "2.4-2.6" is 2.4, 2.5, 2.6; "1-3" is 1, 2, 3."""
    out = []
    nums = nums.replace("_", ".") if re.fullmatch(r"\d+(?:_\d+)+", nums) else nums
    for part in re.split(r", | and |/| ?\(", nums):
        part = part.strip()
        if not part:
            continue
        if part.startswith("Appendix") or part.startswith("and Appendix"):
            out.append(part.replace("and ", ""))
            continue
        r = re.fullmatch(r"(\d+(?:\.(\d+))?)[-–](\d+(?:\.(\d+))?)", part)
        if r and r.group(2) and r.group(4) and r.group(1).split(".")[0] == r.group(3).split(".")[0]:
            major = r.group(1).split(".")[0]
            out += [f"{major}.{k}" for k in range(int(r.group(2)), int(r.group(4)) + 1)]
        elif r and not r.group(2) and not r.group(4):
            out += [str(k) for k in range(int(r.group(1)), int(r.group(3)) + 1)]
        else:
            for p in re.split(r"[-–]", part):
                out.append(p)
    return out


def main():
    a = sys.argv[1:]
    out = a[a.index("--out") + 1] if "--out" in a else None
    heads = {key: sections(doc) for key, doc in DOCS.items()}
    found = {}  # (doc key, number) -> ["file:line", ...]
    for f in public_files():
        try:
            text = open(os.path.join(ROOT, f), encoding="utf-8").read()
        except (UnicodeDecodeError, IsADirectoryError, FileNotFoundError):
            continue
        for n, line in enumerate(text.splitlines(), 1):
            for m in POINTER.finditer(line):
                if NOT_OURS.search(line[max(0, m.start() - 20):m.end()]):
                    continue
                if m.group("sep") == "_" and not line.lstrip().startswith(("fn ", "pub fn ", "async fn ")):
                    continue
                who = m.group("who").lower()
                harness = ("harness" in who or FILES.match(f)
                           or any(f == lf and piece in line for lf, piece in LINES))
                key = "harness" if harness else "design"
                for num in numbers(m.group("nums")):
                    found.setdefault((key, num), []).append(f"{f}:{n}")

    def order(k):
        doc, num = k
        return (doc != "design", [int(x) if x.isdigit() else 999 for x in re.split(r"[. ]", num.replace("Appendix ", "99 "))])

    lines, missing = [], 0
    for k in sorted(found, key=order):
        doc, num = k
        head = heads[doc].get(num)
        if head is None:
            missing += 1
        where = found[k]
        lines.append(f"{DOCS[doc]} {num}: {head or 'NO HEADING'}  [{len(where)}: {', '.join(where)}]")
    total = sum(len(v) for v in found.values())
    lines.append(f"{len(found)} distinct pointers, {total} uses, {missing} without a heading")
    text = "\n".join(lines) + "\n"
    if out:
        with open(out, "w", encoding="utf-8") as fh:
            fh.write(text)
    sys.stdout.write(text)
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
