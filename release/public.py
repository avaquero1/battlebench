#!/usr/bin/env python3
"""The public export's file list and its scan.

  python3 -I release/public.py list [REV]     the files at REV (default HEAD) that release/public.txt lets out
  python3 -I release/public.py scan DIR       check an export tree; exit 1 on any finding

The scan fails on: a file release/public.txt doesn't list; a file release/private.txt names, or a house bot
public.txt leaves out; a match folder from a model's lane; and, in any file's text, e-mail addresses, IP addresses,
home folders, task ids, private paths of this repository, and the words of release/private-terms.txt (names, host
names). release/private.txt, private-terms.txt and scan-allow.txt stay in the private repository: without them the
scan still runs every other check, and says so. "Step N" lines are listed as notes, not failures.
"""
import fnmatch
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REL = os.path.join(ROOT, "release")

# Each pattern is written so that its own source text doesn't match it, so this file passes its own scan.
CONTENT = [
    ("e-mail address", re.compile(r"[A-Za-z0-9._%+-]+@(?!bench\.invalid\b|example\.(?:com|org|net)\b)[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b")),
    ("IP address", re.compile(r"(?<![\d.])(?!127\.0\.0\.1(?![\d.])|0\.0\.0\.0(?![\d.]))(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3}(?![\d.])")),
    ("home folder", re.compile(r"/hom[e]/(?!model\b)[a-z_][a-z0-9_-]*|/User[s]/[A-Za-z]|[A-Za-z]:\\\\?User[s]\\\\")),
    ("private workspace path", re.compile(r"~/sire[n]\b|\bsire[n]/(?:bench|apps|tasks|domains|memory|agents|reports)\b")),
    ("task id", re.compile(r"\b20\d\d-[01]\d-[0-3]\d-(?:[a-z0-9]+-){2,}[0-9a-f]{4}\b|\bas[k]-20\d{6}-\d{6}-[0-9a-f]{6}\b")),
    ("private file named", re.compile(r"HANDOF[F]-|\bevidenc[e]/|\bprivat[e]/(?:seed|maps|luck)")),
]
NOTE = ("step N", re.compile(r"\b[Ss]te[p] \d+[a-z]?\b"))


def patterns(name):
    path = os.path.join(REL, name)
    if not os.path.exists(path):
        return None
    out = []
    for l in open(path, encoding="utf-8").read().splitlines():
        l = l.strip()
        if l and not l.startswith("#"):
            out.append(l)
    return out


def braces(p):
    m = re.search(r"\{([^{}]*)\}", p)
    if not m:
        return [p]
    return [x for alt in m.group(1).split(",") for x in braces(p[:m.start()] + alt + p[m.end():])]


def matches(path, pats):
    for pat in pats:
        for p in braces(pat):
            if p.endswith("/"):
                if path.startswith(p) or fnmatch.fnmatchcase(path, p + "*"):
                    return True
            elif "**" in p:
                rx = re.escape(p).replace(r"\*\*/", "(?:.*/)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*").replace(r"\?", "[^/]")
                if re.fullmatch(rx, path):
                    return True
            elif re.fullmatch(re.escape(p).replace(r"\*", "[^/]*").replace(r"\?", "[^/]"), path):
                return True
    return False


def head_files(rev):
    out = subprocess.run(["git", "-C", ROOT, "ls-tree", "-r", "-z", "--name-only", rev], check=True, capture_output=True).stdout
    return [f.decode() for f in out.split(b"\0") if f]


def listed(rev="HEAD"):
    public = patterns("public.txt")
    return [f for f in head_files(rev) if matches(f, public)]


def private_bots(public):
    """The house bots in this repository that public.txt leaves out."""
    d = os.path.join(ROOT, "js", "house")
    names = sorted(f for f in os.listdir(d) if f.endswith(".js") and f != "lib.js") if os.path.isdir(d) else []
    return [f"js/house/{n}" for n in names if not matches(f"js/house/{n}", public)]


def scan(tree):
    tree = os.path.abspath(tree)
    public = patterns("public.txt")
    private = patterns("private.txt")
    terms = patterns("private-terms.txt")
    allow = []
    for l in patterns("scan-allow.txt") or []:
        f, rx = l.split("\t", 1)
        allow.append((f, re.compile(rx)))
    words = [re.compile(rf"(?<![A-Za-z0-9]){t}(?![A-Za-z0-9])", re.I) for t in terms or []]
    bots = private_bots(public)
    fails, notes, files = [], [], []
    for dp, dns, fns in os.walk(tree):
        dns.sort()
        if ".git" in dns:
            fails.append(f"{os.path.relpath(os.path.join(dp, '.git'), tree)}: a git folder")
            dns.remove(".git")
        for fn in sorted(fns):
            files.append(os.path.relpath(os.path.join(dp, fn), tree))
    for f in files:
        full = os.path.join(tree, f)
        if os.path.islink(full):
            fails.append(f"{f}: a symbolic link")
            continue
        if not matches(f, public):
            fails.append(f"{f}: not in release/public.txt")
        if private is not None and matches(f, private):
            fails.append(f"{f}: a private path (release/private.txt)")
        if f in bots:
            fails.append(f"{f}: a private house bot")
        if os.path.basename(f) == "match.json":
            try:
                sides = json.load(open(full, encoding="utf-8")).get("sides", {})
                lanes = [s.get("lane") or "" for s in sides.values() if s.get("kind") == "lane"]
                real = [l for l in lanes if not l.startswith("test/")]
                if real:
                    fails.append(f"{f}: a match with a model's lane ({', '.join(real)})")
            except (ValueError, AttributeError):
                pass
        text = open(full, "rb").read().decode("latin-1" if b"\0" in open(full, "rb").read(4096) else "utf-8", errors="replace")
        for n, line in enumerate(text.splitlines(), 1):
            if any(af == f and rx.fullmatch(line) for af, rx in allow):
                continue
            show = line.strip()[:120]
            for what, rx in CONTENT:
                m = rx.search(line)
                if m:
                    fails.append(f"{f}:{n}: {what} {m.group(0)!r}: {show}")
            for rx in words:
                m = rx.search(line)
                if m:
                    fails.append(f"{f}:{n}: private word {m.group(0)!r}: {show}")
            m = NOTE[1].search(line)
            if m:
                notes.append(f"{f}:{n}: {show}")
    for n in notes:
        print(f"note (step N): {n}")
    for x in fails:
        print(f"FAIL {x}")
    lists = "with the private lists" if terms is not None and private is not None else "WITHOUT the private lists (release/private.txt, private-terms.txt): generic checks only"
    print(f"scan: {len(files)} files, {len(fails)} findings, {len(notes)} step notes ({lists})")
    return not fails


def main():
    a = sys.argv[1:]
    if a[:1] == ["list"]:
        print("\n".join(listed(a[1] if len(a) > 1 else "HEAD")))
    elif a[:1] == ["scan"] and len(a) == 2:
        sys.exit(0 if scan(a[1]) else 1)
    else:
        print(__doc__, file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main()
