#!/usr/bin/env python3
"""Writes src/sin_table.rs, the frozen quarter-wave sine table (run once, 2026-12-16; the committed file is the truth).

Run from the repo root:  python3 -I tools/make_sin_table.py
"""
import math

q = [round(math.sin(math.radians(i / 10)) * 1_000_000) for i in range(901)]
lines = ["// The frozen quarter-wave sine table of bb1: SIN_Q[i] = round(sin(i * 0.1 deg) * 1,000,000), i = 0..=900.",
         "// Made once by tools/make_sin_table.py and committed; never regenerate it inside v1. trig.rs builds every other angle",
         "// from it by symmetry, so sin(h + 180 deg) == -sin(h) holds exactly.",
         "pub const SIN_Q: [i64; 901] = ["]
for i in range(0, 901, 12):
    lines.append("    " + ", ".join(str(v) for v in q[i:i + 12]) + ",")
lines.append("];")
open("src/sin_table.rs", "w").write("\n".join(lines) + "\n")
