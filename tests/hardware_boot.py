#!/usr/bin/env python3
"""Verify firmware hardware inventory and real GOP graphics operations in QEMU.

QEMU's VGA and virtio display adapters do not provide native GPU compute.
Tests explicitly require that Bedrock reports this rather than faking a backend.
"""
import json
import os
import selectors
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"bedrock> "


def exercise(vga, expected_vendor, required_gop):
    env = {**os.environ, "BEDROCK_VGA": vga, "BEDROCK_TEST_HARDWARE": "1"}
    env.pop("BEDROCK_QWEN", None)
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"], cwd=ROOT,
        env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def response(timeout=30):
            deadline = time.monotonic() + timeout
            while PROMPT not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"{vga}: prompt not received: {buffer[-4000:]!r}")
                data = os.read(process.stdout.fileno(), 4096)
                if not data:
                    raise RuntimeError(f"{vga}: QEMU exited: {buffer[-4000:]!r}")
                buffer.extend(data)
                sys.stdout.buffer.write(data)
                sys.stdout.flush()
            end = buffer.index(PROMPT) + len(PROMPT)
            reply = bytes(buffer[:end])
            del buffer[:end]
            return reply.decode("ascii", errors="replace")

        def request(command):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            return response()

        def require(data, expected):
            if expected not in data:
                raise AssertionError(f"{vga}: missing {expected!r} in {data!r}")

        try:
            print(f"Testing virtual hardware: {vga}", flush=True)
            boot = response(180)
            require(boot, "OK boot-services-exited")
            require(boot, "pci=uefi-pci-io")
            devices = request("hardware")
            require(devices, "kind=NVMe")
            require(devices, "kind=xHCI")
            gpu = request("gpu")
            require(gpu, "vendor=" + expected_vendor)
            require(gpu, "gpu-compute=unavailable")
            display = request("display")
            if required_gop:
                require(boot, "OK status-screen=drawn")
                require(display, "display=uefi-gop")
                require(display, "blt-probe=passed")
            else:
                # Some OVMF images do not ship a GOP driver for virtio.
                # If firmware initializes it, require an actual read/write probe.
                if "display=uefi-gop" in display:
                    require(display, "blt-probe=passed")
                else:
                    require(display, "display=unavailable")
            cpu = request("cpu")
            require(cpu, "sse2=1")
            backend = request("backend")
            require(backend, "backend=cpu-sse2")
            refused = request("backend gpu")
            require(refused, "ERR gpu-compute-unavailable")
            prediction = request("infer 0 1")
            require(prediction, "OK class=1")
            result = {"vga": vga, "pci_inventory": devices, "gpu": gpu,
                      "display": display, "cpu": cpu, "backend": backend,
                      "gpu_request": refused, "cpu_prediction": prediction,
                      "passed": True}
            print("HARDWARE_RESULT:", json.dumps(result), flush=True)
            return result
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def main():
    results = []
    target = ROOT / "target/hardware-results.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    for variant in (("std", "QEMU", True), ("virtio", "VirtIO", False)):
        results.append(exercise(*variant))
        target.write_text(json.dumps(results, indent=2) + "\n")
    print("PASS: hardware inventory, UEFI GOP probe, CPU backend and honest GPU capability reporting")


if __name__ == "__main__":
    main()
