"""Prepares a model file for a phone's NPU: measures the largest value at each step inside every big block, and writes them into a copy of the file.

add_npu_ranges.py <model folder> <sample rows, one per line> <model.gguf> <out.gguf>

The NPU calculates with 16-bit whole numbers, so it has to know beforehand how large a value can get. Seven numbers a layer go into
the file as "ekido.npu.ranges", with a fifth to spare. The weights stay the same. Needs torch, transformers and llama.cpp's gguf package.
"""

import sys

import gguf
import numpy as np

SPARE = 1.2


def measure(folder: str, rows: list[str]) -> np.ndarray:
    import torch
    from transformers import AutoModelForCausalLM, AutoTokenizer

    torch.set_grad_enabled(False)
    tokenizer = AutoTokenizer.from_pretrained(folder)
    model = AutoModelForCausalLM.from_pretrained(folder, dtype=torch.float32).eval()
    layers = model.model.layers
    top = np.zeros((len(layers), 7), dtype=np.float32)

    def watch(n):
        def step(block, given, out):
            x = given[0]
            gate, up = block.gate_proj(x), block.up_proj(x)
            opened = torch.sigmoid(gate)
            act = gate * opened
            for k, value in enumerate((x, gate, up, opened, act, act * up, out)):
                top[n, k] = max(top[n, k], value.abs().max().item())
        return step

    for n, layer in enumerate(layers):
        layer.mlp.register_forward_hook(watch(n))
    for row in rows:
        asked = tokenizer(row, return_tensors="pt")
        model.generate(**asked, max_new_tokens=32, do_sample=False, pad_token_id=tokenizer.eos_token_id)
    return top * SPARE


def write(source: str, target: str, ranges: np.ndarray) -> None:
    reader = gguf.GGUFReader(source)
    writer = gguf.GGUFWriter(target, arch=reader.fields["general.architecture"].contents())
    writer.data_alignment = reader.alignment
    for field in reader.fields.values():
        if field.name in ("general.architecture", "ekido.npu.ranges") or field.name.startswith("GGUF."):
            continue
        kind = field.types[0]
        writer.add_key_value(field.name, field.contents(), kind, field.types[-1] if kind == gguf.GGUFValueType.ARRAY else None)
    writer.add_array("ekido.npu.ranges", [float(v) for v in ranges.ravel()])
    for tensor in reader.tensors:
        writer.add_tensor_info(tensor.name, tensor.data.shape, tensor.data.dtype, tensor.data.nbytes, tensor.tensor_type)
    writer.write_header_to_file()
    writer.write_kv_data_to_file()
    writer.write_ti_data_to_file()
    for tensor in reader.tensors:
        writer.write_tensor_data(tensor.data)
    writer.close()


if __name__ == "__main__":
    folder, samples, source, target = sys.argv[1:]
    with open(samples, encoding="utf-8") as file:
        rows = [line.rstrip("\n").replace("\\n", "\n") for line in file if line.strip()]
    ranges = measure(folder, rows)
    if not np.isfinite(ranges).all() or (ranges <= 0).any():
        sys.exit("a range is missing or not a number")
    write(source, target, ranges)
    print(f"{ranges.shape[0]} layers, {len(rows)} rows, largest value {ranges.max():.0f}")
