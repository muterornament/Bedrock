#!/usr/bin/env python3
"""End-to-end QEMU smoke test: boot, request/response, model replacement."""
import os
import selectors
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"bedrock> "


def main():
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        cwd=ROOT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def read_prompt(timeout):
            deadline = time.monotonic() + timeout
            while PROMPT not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"Bedrock prompt not received: {buffer[-4000:]!r}")
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"QEMU exited early: {buffer[-4000:]!r}")
                buffer.extend(chunk)
                sys.stdout.buffer.write(chunk)
                sys.stdout.flush()
            end = buffer.index(PROMPT) + len(PROMPT)
            response = bytes(buffer[:end])
            del buffer[:end]
            return response

        def request(command, expected):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_prompt(12)
            if expected not in response:
                raise AssertionError(f"{command}: expected {expected!r}, received {response!r}")

        try:
            boot = read_prompt(120)
            assert b"OK boot-services-exited" in boot
            assert b"OK inference-ready" in boot
            request("info", b"OK arch=x86_64")
            request("model", b"inputs=2 hidden=2 outputs=2")
            for values, expected in [("0 0", 0), ("0 1", 1), ("1 0", 1), ("1 1", 0)]:
                request(f"infer {values}", f"OK class={expected}".encode())
            request("infer 128", b"ERR request Number")
            request("infer 1", b"ERR inference InputCount")
            request("load 00", b"ERR model Header")
            request("infer 0 1", b"OK class=1")
            load = subprocess.check_output(
                [sys.executable, str(ROOT / "scripts/model.py"), str(ROOT / "models/threshold.json")],
                text=True,
            ).strip()
            request(load, b"OK model-loaded")
            request("model", b"inputs=1 hidden=1 outputs=2")
            request("infer 5", b"OK class=0 scores=10,5")
            request("infer 20", b"OK class=1 scores=10,20")
            request("reset", b"OK model-reset")
            request("infer 1 1", b"OK class=0")
            print("\nBedrock QEMU smoke test passed.")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    main()
