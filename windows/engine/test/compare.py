"""Compares Windows ekido-engine answers against Android ekidoanswers (both parse_special=false)."""

import json
import pathlib
import re
import sys

# Exact port of server/src/agree.rs so CI checks the server's real acceptance rule.
SHORT = 4
ALIKE = 0.15


def plain(text: str) -> str:
    return " ".join(text.split()).lower()


def shared_word_pairs(a: str, b: str) -> float:
    def pairs(text: str) -> set[tuple[str, str]]:
        toks = [w for w in re.split(r"[^0-9a-zA-Z\u0900-\u097f]+", text.lower()) if w]
        return set(zip(toks, toks[1:]))

    pa, pb = pairs(a), pairs(b)
    union = pa | pb
    return 0.0 if not union else len(pa & pb) / len(union)


def server_agree(win_texts: list[str], android_texts: list[str]) -> tuple[bool, int, int, float, int]:
    short = same = long_n = 0
    alike = 0.0
    for x, y in zip(win_texts, android_texts):
        equal = plain(x) == plain(y)
        if min(len(x.split()), len(y.split())) < SHORT:
            short += 1
            same += int(equal)
        else:
            long_n += 1
            alike += 1.0 if equal else shared_word_pairs(x, y)
    ok = len(win_texts) == len(android_texts) and same * 2 >= short and alike >= ALIKE * long_n
    return ok, same, short, alike, long_n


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
agree_ok, same_s, short_n, alike_sum, long_n = server_agree(
    [w["text"] for w in win], [a["text"] for a in android]
)
avg_alike = alike_sum / long_n if long_n else 1.0
print(f"\nSummary: {exact}/{total} exact, {first3}/{total} ({ratio:.0%}) share the first three words")
print(
    f"Server rule (server/src/agree.rs): {'PASS' if agree_ok else 'FAIL'} "
    f"(short exact {same_s}/{short_n}, long avg word-pair overlap {avg_alike:.2f} vs >= {ALIKE:.2f})"
)
if not agree_ok:
    sys.exit("Windows and Android answers did not satisfy server/src/agree.rs")
# Same 60% bar as android/engine/test/check.py (x86 vs ARM rounding can diverge on long greedy rollouts).
if ratio < 0.60:
    sys.exit("Windows and Android answers diverged too far")
