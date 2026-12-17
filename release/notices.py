#!/usr/bin/env python3
"""Writes the Rust crates part of THIRD-PARTY-NOTICES.md from `cargo metadata`.

Usage: python3 -I release/notices.py [--check]
Every package in Cargo.lock gets a row: version, its licence, the licence this project takes it under, whether it is
in the x86_64 Linux binary, and its copyright lines (from the crate's own licence files, or its authors). --check
changes nothing and exits 1 when the file is out of date (a crate added, removed or updated).
"""
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NOTICES = os.path.join(ROOT, "THIRD-PARTY-NOTICES.md")
BEGIN, END = "<!-- crates:begin (release/notices.py) -->", "<!-- crates:end -->"
TARGET = "x86_64-unknown-linux-gnu"
# The licence taken when a crate offers a choice, most preferred first.
PREFER = ["MIT", "Apache-2.0 WITH LLVM-exception", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib",
          "Unicode-3.0", "Unlicense", "CC0-1.0"]
EMAIL = re.compile(r"\s*<[^>]*@[^>]*>|\s*\([^)]*@[^)]*\)|\S+@\S+")


def metadata(*extra):
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--offline", *extra],
                         cwd=ROOT, check=True, capture_output=True, text=True).stdout
    return json.loads(out)


def options(expr):
    """The ways to satisfy an SPDX expression, each a list of licence ids that must all be met."""
    expr = expr.replace("/", " OR ")
    toks = re.findall(r"\(|\)|[A-Za-z0-9.+-]+", expr)
    pos = 0

    def atom():
        nonlocal pos
        t = toks[pos]; pos += 1
        if t == "(":
            r = alt()
            pos += 1  # ')'
            return r
        if pos < len(toks) and toks[pos] == "WITH":
            t = f"{t} WITH {toks[pos + 1]}"; pos += 2
        return [[t]]

    def conj():
        nonlocal pos
        r = atom()
        while pos < len(toks) and toks[pos] == "AND":
            pos += 1
            nxt = atom()
            r = [a + b for a in r for b in nxt]
        return r

    def alt():
        nonlocal pos
        r = conj()
        while pos < len(toks) and toks[pos] == "OR":
            pos += 1
            r += conj()
        return r

    return alt()


def chosen(expr):
    rank = lambda opt: max(PREFER.index(l) if l in PREFER else 99 for l in opt)
    return " AND ".join(min(options(expr), key=rank))


def copyrights(pkg):
    d = os.path.dirname(pkg["manifest_path"])
    lines = []
    for f in sorted(os.listdir(d)):
        if not re.match(r"(?i)(licen[cs]e|copying|copyright|notice|unlicense)", f):
            continue
        try:
            text = open(os.path.join(d, f), encoding="utf-8", errors="replace").read()
        except (IsADirectoryError, OSError):
            continue
        for l in text.splitlines():
            l = l.strip().lstrip("/#* ").strip()
            if re.match(r"(?i)copyright\s*(\(c\)|©|[0-9]|by\b|[A-Z])", l) and not re.search(r"(?i)holders|\[yyyy\]|\{yyyy\}|<year>|notice|owner\]|license\b|licen[cs]e\s*$", l):
                l = EMAIL.sub("", l).strip().rstrip(",")
                if l not in lines:
                    lines.append(l)
    if not lines:
        who = [EMAIL.sub("", a).strip() for a in pkg.get("authors") or []]
        who = [w for w in who if w]
        lines = [f"Copyright the {pkg['name']} authors" + (f" ({', '.join(who)})" if who else "")]
    return lines


def where(meta_linux):
    """package id -> 'yes' (in the binary) or 'build' (build scripts and proc macros only)."""
    res = meta_linux["resolve"]
    macro = {p["id"] for p in meta_linux["packages"] if any("proc-macro" in t["kind"] for t in p["targets"])}
    nodes = {n["id"]: n for n in res["nodes"]}
    kinds = {}
    todo = [(res["root"], "yes")]
    while todo:
        pid, kind = todo.pop()
        if kinds.get(pid) == "yes" or kinds.get(pid) == kind:
            continue
        kinds[pid] = "yes" if kinds.get(pid) == "yes" or kind == "yes" else kind
        for d in nodes[pid]["deps"]:
            ks = {k["kind"] for k in d["dep_kinds"]}
            if None in ks:
                todo.append((d["pkg"], "build" if d["pkg"] in macro else kind))
            elif "build" in ks:
                todo.append((d["pkg"], "build"))
    return kinds


def block():
    meta = metadata()
    kinds = where(metadata("--filter-platform", TARGET))
    root = meta["resolve"]["root"]
    pkgs = sorted((p for p in meta["packages"] if p["id"] != root), key=lambda p: (p["name"], p["version"]))
    out = [BEGIN, "",
           f"{len(pkgs)} packages (every one in Cargo.lock but Battle Bench itself). \"In the binary\": yes = compiled into an "
           f"{TARGET} build; build = used at build time only; no = only on other systems. \"Taken under\" is the licence "
           "this project uses when the crate offers a choice. The texts are in \"The licence texts\" below.", "",
           "| Crate | Version | Licence | Taken under | In the binary | Copyright |",
           "|---|---|---|---|---|---|"]
    for p in pkgs:
        k = kinds.get(p["id"], "no")
        cr = "<br>".join(c.replace("|", "\\|") for c in copyrights(p))
        out.append(f"| {p['name']} | {p['version']} | {p['license']} | {chosen(p['license'])} | {k} | {cr} |")
    out += ["", END]
    return "\n".join(out)


def main():
    text = open(NOTICES, encoding="utf-8").read()
    a, b = text.index(BEGIN), text.index(END) + len(END)
    new = text[:a] + block() + text[b:]
    if "--check" in sys.argv:
        if new != text:
            print("THIRD-PARTY-NOTICES.md: the crate list is out of date; run python3 -I release/notices.py", file=sys.stderr)
            sys.exit(1)
        print("THIRD-PARTY-NOTICES.md: the crate list matches Cargo.lock")
        return
    open(NOTICES, "w", encoding="utf-8").write(new)
    print("THIRD-PARTY-NOTICES.md: crate list written")


if __name__ == "__main__":
    main()
