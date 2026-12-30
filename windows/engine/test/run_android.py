"""Runs android/engine/answers.cpp (`ekidoanswers`) in `every` mode on the same pieces."""

import json
import os
import pathlib
import subprocess
import sys

answers_bin, model_path, pieces_path, out_path = sys.argv[1:5]
pieces = json.loads(pathlib.Path(pieces_path).read_text(encoding="utf-8"))
max_tokens = int(pieces["max_tokens"])
rows = pieces["rows"]

encoded = [r["prompt"].replace("\n", "\\n") for r in rows]
env = os.environ | {"LD_LIBRARY_PATH": str(pathlib.Path(answers_bin).resolve().parent)}
proc = subprocess.run(
    [answers_bin, str(pathlib.Path(model_path).resolve()), str(max_tokens), "every"],
    input=("\n".join(encoded) + "\n").encode("utf-8"),
    capture_output=True,
    env=env,
    timeout=600,
)
print(proc.stderr.decode("utf-8", errors="replace").strip(), flush=True)
if proc.returncode != 0:
    sys.exit(f"ekidoanswers failed with exit code {proc.returncode}")

# Match Kotlin's ByteArray.decodeToString() when a byte-level BPE model stops mid-character.
lines = proc.stdout.decode("utf-8", errors="replace").split("\n")[: len(rows)]
if len(lines) != len(rows):
    sys.exit(f"Expected {len(rows)} answers, got {len(lines)}")

answers = [{"index": int(r["index"]), "text": text} for r, text in zip(rows, lines)]
pathlib.Path(out_path).write_text(
    json.dumps({"answers": answers}, ensure_ascii=False, indent=2),
    encoding="utf-8",
)
print(f"Android engine produced {len(answers)} answers -> {out_path}")
