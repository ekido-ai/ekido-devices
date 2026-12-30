"""Runs windows/target/release/ekido-engine.exe on shared comparison pieces."""

import json
import pathlib
import subprocess
import sys

engine_bin, model_path, pieces_path, out_path = sys.argv[1:5]
pieces = json.loads(pathlib.Path(pieces_path).read_text(encoding="utf-8"))
max_tokens = int(pieces["max_tokens"])
rows = [{"index": int(r["index"]), "prompt": r["prompt"]} for r in pieces["rows"]]

req = json.dumps(
    {
        "model_path": str(pathlib.Path(model_path).resolve()),
        "max_tokens": max_tokens,
        "rows": rows,
    },
    ensure_ascii=False,
)

proc = subprocess.run(
    [engine_bin],
    input=req + "\n",
    capture_output=True,
    text=True,
    encoding="utf-8",
    timeout=600,
)
if proc.returncode != 0:
    print(proc.stderr, file=sys.stderr)
    sys.exit(f"ekido-engine failed with exit code {proc.returncode}")

data = json.loads(proc.stdout)
answers = data["answers"]
if len(answers) != len(rows):
    sys.exit(f"Expected {len(rows)} answers, got {len(answers)}")
for row, ans in zip(rows, answers):
    if ans["index"] != row["index"]:
        sys.exit(f"Answer index mismatch: {ans['index']} != {row['index']}")
    if ans["tokens"] > max_tokens:
        sys.exit(f"Row {row['index']} exceeded max_tokens: {ans['tokens']} > {max_tokens}")
    if "\0" in ans["text"]:
        sys.exit(f"Row {row['index']} contained NUL")
    if len(ans["text"].encode("utf-8")) > 64 * max_tokens:
        sys.exit(f"Row {row['index']} exceeded max byte length")

pathlib.Path(out_path).write_text(
    json.dumps({"answers": answers}, ensure_ascii=False, indent=2),
    encoding="utf-8",
)
print(f"Windows engine produced {len(answers)} valid answers -> {out_path}")
