"""Compares Fast on the CPU and with an NPU against llama.cpp on the same rows, on an ARM machine without a phone.

check.py <model.gguf, 8 bits> <build folder> <llama.cpp's gguf-py folder>

The NPU is played by test/neuron.cpp. Two things are checked:
- the answers don't depend on how the rows are shared out: one group of 128 with rows that wait, or two groups, give the same text;
- the answers start like llama.cpp's. They can't be all the same, because numbers are rounded differently on the way.
It doesn't measure the speed on a phone.
"""

import json
import os
import pathlib
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
model, build, reader = sys.argv[1:]
sys.path[:0] = [reader, str(HERE.parents[2] / "tools")]

import add_npu_ranges  # noqa: E402
import numpy as np  # noqa: E402

WORDS = 24
ITEMS = ["t-shirt", "kurti", "steel bottle", "desk lamp", "backpack", "yoga mat", "saree", "phone case", "notebook", "water jug"]
COLOURS = ["navy", "red", "green", "white"]
DETAILS = ["", "; size: L", "; feature: washable, light and easy to carry on a long journey", "; made in: Jaipur"]


def rows() -> list[str]:
    start = "Write a short, friendly product description from these details.\\nProduct: name: "
    return [f"{start}{item}; colour: {colour}{detail}\\nDescription:" for item in ITEMS for colour in COLOURS for detail in DETAILS]


def answers(gguf: pathlib.Path | str, asked: list[str], **settings: str) -> list[str]:
    env = os.environ | {"LD_LIBRARY_PATH": build, "EKIDO_TIMES": "1"}
    for name in ("EKIDO_FAST_CPU", "EKIDO_SAVED", "EKIDO_GROUPS"):
        env.pop(name, None)
    env.update(settings)
    done = subprocess.run([f"{build}/ekidoanswers", str(gguf), str(WORDS)], input="\n".join(asked) + "\n", capture_output=True, text=True, env=env, timeout=1500)
    print(settings or "llama.cpp", done.stderr.strip(), sep="\n", flush=True)
    if done.returncode != 0:
        sys.exit(f"the engine ended with {done.returncode}")
    engine = "NPU" if "EKIDO_SAVED" in settings else "Fast CPU" if "EKIDO_FAST_CPU" in settings else "CPU only"
    if engine not in done.stderr.split("\n")[0]:
        sys.exit(f"did not run {engine}")
    result = done.stdout.removesuffix("\n").split("\n")
    if len(result) != len(asked):
        sys.exit(f"{engine} returned {len(result)} answers for {len(asked)} rows")
    return result


ready = pathlib.Path(build) / "with-ranges.gguf"
add_npu_ranges.write(model, str(ready), np.array(json.loads((HERE / "ranges.json").read_text()), dtype=np.float32))
asked = rows()
expected = answers(model, asked)
cpu = answers(model, asked, EKIDO_FAST_CPU="1")
two = answers(ready, asked, EKIDO_SAVED=f"{build}/saved", EKIDO_GROUPS="2")
one = answers(ready, asked, EKIDO_SAVED=f"{build}/saved", EKIDO_GROUPS="1")

for k in (0, 57, 159):
    print(f"\nrow {k}\n  llama.cpp: {expected[k]}\n  Fast CPU:  {cpu[k]}\n  NPU:       {two[k]}")
different = [k for k in range(len(asked)) if one[k] != two[k]]
print(f"{len(different)} differ between one and two NPU groups")
if different:
    k = different[0]
    print(f"row {k}\n  one group:  {one[k]}\n  two groups: {two[k]}")
    sys.exit("the answers depend on how the rows were shared out")


def compare(name: str, actual: list[str]) -> None:
    shared = []
    for a, b in zip(expected, actual):
        a, b = a.split(), b.split()
        same = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        shared.append(same / max(len(a), 1))
    first = sum(a.split()[:3] == b.split()[:3] for a, b in zip(expected, actual)) / len(asked)
    print(f"\n{len(asked)} rows: {name}; {first:.0%} start with llama.cpp's three words; "
          f"{sum(a == b for a, b in zip(expected, actual))} are the same to the end; on average the first {np.mean(shared):.0%} of an answer is the same")
    # The NPU reached 72% on this ARM machine. Use the same floor for both rounding schemes.
    if first < 0.60:
        sys.exit(f"{name} answers are too different from llama.cpp's")


compare("Fast CPU", cpu)
compare("NPU", two)
