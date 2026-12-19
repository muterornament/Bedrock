#!/usr/bin/env python3
"""Serialize a quantized dense network into Bedrock's BRM1 format.

No external dependencies. This tool exports supplied weights; it does not
train or automatically quantize a floating-point network.
"""
import argparse
import json
import struct
from pathlib import Path


def integer(value, low, high, label):
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{label} must be an integer in {low}..{high}")
    return value


def layer(spec, inputs, max_rows):
    weights, biases = spec["weights"], spec["biases"]
    if not isinstance(weights, list) or not 1 <= len(weights) <= max_rows:
        raise ValueError(f"layer must have 1..{max_rows} rows")
    if not isinstance(biases, list) or len(biases) != len(weights):
        raise ValueError("one bias required per weight row")
    bias_bytes = b"".join(struct.pack("<i", integer(b, -(2**31), 2**31-1, "bias"))
                          for b in biases)
    weight_bytes = bytearray()
    for row in weights:
        if not isinstance(row, list) or len(row) != inputs:
            raise ValueError(f"weight rows must contain {inputs} elements")
        weight_bytes.extend(integer(w, -128, 127, "weight") & 255 for w in row)
    return len(weights), bias_bytes + weight_bytes


def encode(spec):
    inputs = integer(spec["inputs"], 1, 16, "inputs")
    shift = integer(spec["shift"], 0, 31, "shift")
    hidden, first = layer(spec["hidden"], inputs, 32)
    outputs, second = layer(spec["output"], hidden, 16)
    return b"BRM1" + bytes((inputs, hidden, outputs, shift)) + first + second


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("-o", "--output", type=Path, help="write raw binary; otherwise print serial request")
    args = parser.parse_args()
    try:
        payload = encode(json.loads(args.model.read_text(encoding="utf-8")))
        if args.output:
            args.output.write_bytes(payload)
        else:
            print("load " + payload.hex())
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.exit(2, f"model error: {error}\n")


if __name__ == "__main__":
    main()
