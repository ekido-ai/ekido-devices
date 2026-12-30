"""Compares Windows ekido-engine answers against Android ekidoanswers (both parse_special=false)."""

import json
import pathlib
import sys

pieces_path, win_path, and_path = sys.argv[1:4]
pieces = json.loads(pathlib.Path(pieces_path).read_text(encoding="utf-8"))["rows"]
win = json.loads(pathlib.Path(win_path).read_text(encoding="utf-8"))["answers"]
android = json.loads(pathlib.Path(and_path).read_text(encoding="utf-8"))["answers"]

if not (len(pieces) == len(win) == len(android)):
    sys.exit(f"Row count mismatch: pieces={len(pieces)}, win={len(win)}, android={len(android)}")


def norm(text: str) -> str:
    return text.replace("\n", " | ").strip()


def words(text: str) -> list[str]:
    return norm(text).split()


exact = 0
first3 = 0
for row, w, a in zip(pieces, win, android):
    wt = norm(w["text"])
    at = norm(a["text"])
    if not wt or not at:
        sys.exit(f"Empty answer on row {row['index']} ({row['kind']}): win={wt!r}, android={at!r}")
    if "\0" in wt or "\0" in at:
        sys.exit(f"NUL byte in answer on row {row['index']} ({row['kind']})")
    same_exact = wt == at
    same_first3 = words(wt)[:3] == words(at)[:3]
    exact += int(same_exact)
    first3 += int(same_first3)
    tag = "EXACT" if same_exact else ("HEAD3" if same_first3 else "DIFF")
    print(f"[{tag}] row {row['index']} ({row['kind']})")
    print(f"  windows: {wt}")
    print(f"  android: {at}")

total = len(pieces)
ratio = first3 / total
print(f"\nSummary: {exact}/{total} exact, {first3}/{total} ({ratio:.0%}) share the first three words")
# Same 60% bar as android/engine/test/check.py (x86 vs ARM rounding can diverge on long greedy rollouts).
if ratio < 0.60:
    sys.exit("Windows and Android answers diverged too far")
