#!/usr/bin/env python3
"""Download the pinned Qwen2.5-0.5B-Instruct checkpoint, export BRQ1.

Quantize matrices symmetrically to int8 with one f32 scale per row. Norms,
biases and rotary tables remain f32. This script does no model inference.
"""
import argparse
import hashlib
import json
import mmap
import struct
import subprocess
from pathlib import Path

import numpy as np

REPO = "Qwen/Qwen2.5-0.5B-Instruct"
REVISION = "c89bee90d9f811437d9735454613c35b4a3c4dc8"
SHA256 = "fdf756fa7fcbe7404d5c60e26bff1a0c8b8aa1f72ced49e7dd0210fe288fb7fe"
DIM, FF, LAYERS, KV, VOCAB, CONTEXT, HEAD = 896, 4864, 24, 128, 151936, 64, 64


def download(directory):
    directory.mkdir(parents=True, exist_ok=True)
    for name in ("config.json", "tokenizer.json", "model.safetensors", "LICENSE"):
        dest = directory / name
        if not dest.exists():
            temp = dest.with_suffix(dest.suffix + ".part")
            subprocess.run([
                "curl", "--fail", "--location", "--retry", "3", "--retry-all-errors",
                "--connect-timeout", "30", "-o", str(temp),
                f"https://huggingface.co/{REPO}/resolve/{REVISION}/{name}",
            ], check=True)
            temp.replace(dest)
    weights = directory / "model.safetensors"
    with weights.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    if digest != SHA256:
        raise ValueError(f"checkpoint SHA256 mismatch: {digest}")
    print(f"Verified pinned checkpoint {REPO}@{REVISION} sha256={digest}", flush=True)


class SafeTensor:
    """Minimal read-only safetensors parser for BF16/F16/F32 from this checkpoint."""
    def __init__(self, file):
        self.data = mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ)
        header_len = struct.unpack_from("<Q", self.data)[0]
        if not 0 < header_len <= 16 * 1024 * 1024 or header_len + 8 > len(self.data):
            raise ValueError("invalid safetensors header")
        self.header = json.loads(self.data[8:8 + header_len])
        self.start = 8 + header_len

    def view(self, name, shape):
        meta = self.header[name]
        if tuple(meta["shape"]) != tuple(shape):
            raise ValueError(f"{name}: got {meta['shape']}, expected {shape}")
        dtype = {"BF16": "<u2", "F16": "<f2", "F32": "<f4"}[meta["dtype"]]
        begin, end = meta["data_offsets"]
        itemsize = np.dtype(dtype).itemsize
        size = int(np.prod(shape)) * itemsize
        if begin < 0 or end - begin != size or self.start + end > len(self.data):
            raise ValueError(f"invalid tensor range: {name}")
        return np.ndarray(shape, dtype=dtype, buffer=self.data, offset=self.start + begin), meta["dtype"]

    @staticmethod
    def f32(array, dtype):
        if dtype == "BF16":
            return (array.astype(np.uint32) << 16).view(np.float32)
        return array.astype(np.float32, copy=True)

    def close(self):
        self.data.close()


def float_vector(source, file, name, count):
    v, dtype = source.view(name, (count,))
    v = source.f32(v, dtype)
    if not np.isfinite(v).all():
        raise ValueError(f"nonfinite values: {name}")
    file.write(v.astype("<f4", copy=False).tobytes())


def matrix(source, file, name, rows, cols):
    v, dtype = source.view(name, (rows, cols))
    scale_pos = file.tell()
    file.write(b"\0" * (rows * 4))
    scales = np.empty(rows, dtype="<f4")
    for start in range(0, rows, 512):
        stop = min(start + 512, rows)
        value = source.f32(v[start:stop], dtype)
        if not np.isfinite(value).all():
            raise ValueError(f"nonfinite weights: {name}")
        maxval = np.max(np.abs(value), axis=1)
        scale = np.where(maxval == 0, 1.0, maxval / 127.0).astype("<f4")
        scales[start:stop] = scale
        quant = np.clip(np.rint(value / scale[:, None]), -127, 127).astype(np.int8)
        file.write(quant.tobytes())
    end = file.tell()
    file.seek(scale_pos)
    file.write(scales.tobytes())
    file.seek(end)


def export(directory, target):
    config = json.loads((directory / "config.json").read_text())
    expected = {"model_type": "qwen2", "hidden_size": DIM, "intermediate_size": FF,
                "num_hidden_layers": LAYERS, "num_attention_heads": 14, "num_key_value_heads": 2,
                "vocab_size": VOCAB, "tie_word_embeddings": True, "rope_theta": 1000000.0,
                "hidden_act": "silu", "rms_norm_eps": 1e-6}
    for key, value in expected.items():
        if config.get(key) != value:
            raise ValueError(f"unsupported config {key}: {config.get(key)}")
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_suffix(".part")
    with (directory / "model.safetensors").open("rb") as weights, tmp.open("wb") as file:
        source = SafeTensor(weights)
        try:
            file.write(b"BRQ1\x00\x00\x00\x00")
            matrix(source, file, "model.embed_tokens.weight", VOCAB, DIM)
            for i in range(LAYERS):
                p = f"model.layers.{i}."
                for n in ("input_layernorm", "post_attention_layernorm"):
                    float_vector(source, file, p + n + ".weight", DIM)
                for n, rows in (("q_proj", DIM), ("k_proj", KV), ("v_proj", KV), ("o_proj", DIM)):
                    matrix(source, file, p + "self_attn." + n + ".weight", rows, DIM)
                for n, rows in (("q_proj", DIM), ("k_proj", KV), ("v_proj", KV)):
                    float_vector(source, file, p + "self_attn." + n + ".bias", rows)
                for n in ("gate_proj", "up_proj"):
                    matrix(source, file, p + "mlp." + n + ".weight", FF, DIM)
                matrix(source, file, p + "mlp.down_proj.weight", DIM, FF)
                print(f"exported layer {i+1}/{LAYERS}", flush=True)
            float_vector(source, file, "model.norm.weight", DIM)
            omega = 1.0 / (config["rope_theta"] ** (np.arange(HEAD//2, dtype=np.float64)*2/HEAD))
            angle = np.arange(CONTEXT, dtype=np.float64)[:, None] * omega[None, :]
            file.write(np.cos(angle).astype("<f4").tobytes())
            file.write(np.sin(angle).astype("<f4").tobytes())
        finally:
            source.close()
    tmp.replace(target)
    print(f"Exported {target}: {target.stat().st_size:,} bytes", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=Path("target/qwen"))
    parser.add_argument("--output", type=Path, default=Path("target/qwen.brq"))
    parser.add_argument("--offline", action="store_true", help="use a previously downloaded checkpoint")
    args = parser.parse_args()
    if not args.offline:
        download(args.cache)
    export(args.cache, args.output)


if __name__ == "__main__":
    main()
