#!/usr/bin/env python3
"""Verify the kernel page tables, the guard page and the kernel-owned stack.

The unit tests build tables in local arrays and walk them with the same code the
kernel uses. This boots the real image and checks what only a running machine
can show:

* the kernel is executing on its own page tables (CR3 changed),
* the guard page below the kernel stack is genuinely absent, while the stack
  above it is mapped,
* the timer, the serial service, inference and fault recovery all still work
  once the kernel is running on its own stack,
* touching the guard page raises a real page fault naming the right address.
"""
import json
import os
import re
import selectors
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"bedrock> "
PAGING = re.compile(
    r"paging active=(\w+) cr3=(0x[0-9a-f]+) identity_bytes=(\d+) windows=(\d+) "
    r"stack_top=(0x[0-9a-f]+) stack_bytes=(\d+) guard=(0x[0-9a-f]+) "
    r"guard-mapping=(\w+)(?: \{[^}]*\})? stack-mapping=(\w+)"
)


def main():
    results = {}
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"],
        cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def read_until(marker, timeout, context):
            deadline = time.monotonic() + timeout
            while marker not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"{context}: {marker!r} not received: {buffer[-4000:]!r}")
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"{context}: QEMU exited: {buffer[-4000:]!r}")
                buffer.extend(chunk)
                sys.stdout.buffer.write(chunk)
                sys.stdout.flush()
            end = buffer.index(marker) + len(marker)
            response = bytes(buffer[:end])
            del buffer[:end]
            return response.decode("ascii", errors="replace")

        def request(command, expected, timeout=20):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_until(PROMPT, timeout, command)
            for marker in expected:
                if marker not in response:
                    raise AssertionError(f"{command}: expected {marker!r} in {response!r}")
            return response

        def ticks():
            match = re.search(r"ticks=(\d+)", request("ticks", ["OK ticks="]))
            if match is None:
                raise AssertionError("ticks: no count in response")
            return int(match.group(1))

        try:
            boot = read_until(PROMPT, 180, "boot")
            for marker in [
                "OK paging-tables windows=8 identity_bytes=8589934592",
                "OK paging-enabled cr3=0x",
                "OK stack-switch top=0x",
                "OK inference-ready",
            ]:
                if marker not in boot:
                    raise AssertionError(f"boot: missing {marker!r} in {boot!r}")
            if "ERR paging" in boot:
                raise AssertionError(f"boot: paging setup failed: {boot!r}")
            results["boot"] = "ok"

            report = request("paging", ["OK paging"])
            match = PAGING.search(report)
            if match is None:
                raise AssertionError(f"paging: unparsable report: {report!r}")
            active, cr3, identity, windows, stack_top, stack_bytes, guard, guard_map, stack_map = (
                match.groups()
            )
            if active != "true":
                raise AssertionError(f"paging: not installed: {report!r}")
            if int(identity) != 8 * 1024 * 1024 * 1024:
                raise AssertionError(f"paging: unexpected identity window: {identity}")
            if int(stack_bytes) < 16 * 1024:
                raise AssertionError(f"paging: stack only {stack_bytes} bytes")
            # The guard must be absent and the stack must be present.
            if guard_map != "Missing":
                raise AssertionError(f"paging: guard page is mapped: {report!r}")
            if stack_map not in ("Large", "Page"):
                raise AssertionError(f"paging: stack page is not mapped: {report!r}")
            # The guard sits one page below the stack, and the stack top is
            # inside the stack region.
            guard_address = int(guard, 16)
            if guard_address % 4096 != 0:
                raise AssertionError(f"paging: guard not page aligned: {guard}")
            if int(stack_top, 16) != guard_address + 4096 + int(stack_bytes):
                raise AssertionError(f"paging: stack top does not follow the guard: {report!r}")
            results["paging"] = {
                "cr3": cr3,
                "guard": guard,
                "identity_bytes": identity,
                "windows": windows,
            }

            # Everything the kernel does must still work on its own stack.
            first = ticks()
            time.sleep(1.2)
            second = ticks()
            if second <= first:
                raise AssertionError(f"timer stalled on the kernel stack: {first} -> {second}")
            results["ticks"] = {"first": first, "second": second}

            request("frames", ["OK frames total="])
            request("infer 0 1", ["OK class=1"])
            request("alloc 4096", ["OK alloc bytes=4096", "verified=true"])
            request("heap", ["OK heap ready=true", "allocated=0"])
            # Fault recovery must survive the stack switch.
            request("fault de", [
                "OK fault-recovered vector=0 name=divide-error action=resume",
                "OK fault-recovered action=request-abandoned",
            ])
            request("infer 0 0", ["OK class=0"])
            results["service_on_kernel_stack"] = "ok"

            # Finally the guard page: a real page fault, naming the guard address.
            process.stdin.write(b"fault guard\n")
            process.stdin.flush()
            faulted = read_until(b"action=halt", 20, "fault guard")
            for marker in [
                "ERR cpu-exception vector=14 name=page-fault",
                f"ERR page-fault address={guard}",
                "FATAL cpu-fault vector=14 name=page-fault action=halt",
            ]:
                if marker not in faulted:
                    raise AssertionError(f"fault guard: missing {marker!r} in {faulted!r}")
            if "OK fault-recovered" in faulted:
                raise AssertionError(f"fault guard: a page fault must not be resumed: {faulted!r}")
            results["guard_fault"] = guard

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "paging-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock paging and kernel-stack test passed.")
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
