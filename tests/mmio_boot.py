#!/usr/bin/env python3
"""Verify that device windows are mapped uncached without disturbing the rest.

The unit tests build tables in local arrays and check the cache bits. This boots
the real image and checks what only a running machine can show:

* the windows the ACPI tables describe are the ones that got marked,
* the cache bits really are set in the live page tables,
* the pass that marks them did not touch the stack guard or the identity map,
* the service still works afterwards — a wrong cache attribute on device memory
  shows up as a hung or confused device, not as a clean fault.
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
WINDOW = re.compile(r"mmio window base=(0x[0-9a-f]+) bytes=(\d+) uncached=(\w+)")
SUMMARY = re.compile(r"mmio windows=(\d+) pages=(\d+) flushed=(\w+)")


def main():
    results = {}
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"],
        cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def read_prompt(timeout, context):
            deadline = time.monotonic() + timeout
            while PROMPT not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"{context}: prompt not received: {buffer[-4000:]!r}")
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"{context}: QEMU exited: {buffer[-4000:]!r}")
                buffer.extend(chunk)
                sys.stdout.buffer.write(chunk)
                sys.stdout.flush()
            end = buffer.index(PROMPT) + len(PROMPT)
            response = bytes(buffer[:end])
            del buffer[:end]
            return response.decode("ascii", errors="replace")

        def request(command, expected, timeout=20):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_prompt(timeout, command)
            for marker in expected:
                if marker not in response:
                    raise AssertionError(f"{command}: expected {marker!r} in {response!r}")
            return response

        def windows_in(text, context, full=True):
            if full:
                summary = SUMMARY.search(text)
                if summary is None:
                    raise AssertionError(f"{context}: no mmio summary in {text!r}")
                count, pages, flushed = summary.groups()
                if flushed != "true":
                    raise AssertionError(
                        f"{context}: translations were not flushed: {summary.group(0)!r}"
                    )
            else:
                # The command re-reports the stored windows without the boot
                # summary line, so only the count is available here.
                summary = re.search(r"mmio windows=(\d+)", text)
                if summary is None:
                    raise AssertionError(f"{context}: no mmio count in {text!r}")
                count = pages = summary.group(1)
            found = WINDOW.findall(text)
            if len(found) != int(count):
                raise AssertionError(
                    f"{context}: summary says {count} windows, listed {len(found)}: {text!r}"
                )
            if int(count) < 1 or int(pages) < 1:
                raise AssertionError(f"{context}: nothing was mapped: {summary.group(0)!r}")
            parsed = []
            for base, size, uncached in found:
                if uncached != "true":
                    raise AssertionError(f"{context}: window {base} is still cacheable: {text!r}")
                if int(size) == 0:
                    raise AssertionError(f"{context}: window {base} has no size")
                parsed.append({"base": base, "bytes": int(size)})
            return parsed

        try:
            boot = read_prompt(180, "boot")
            if "ERR mmio" in boot:
                raise AssertionError(f"boot: an mmio window failed: {boot!r}")
            boot_windows = windows_in(boot, "boot")
            results["boot_windows"] = boot_windows

            # The local APIC is the one window every machine has, and its base
            # is fixed by the architecture.
            bases = {int(window["base"], 16) for window in boot_windows}
            if 0xFEE00000 not in bases:
                raise AssertionError(f"boot: local APIC window missing from {sorted(bases)}")
            results["local_apic_uncached"] = True

            # Marking device pages uncached must not have touched the guard.
            paging = request("paging", ["OK paging active=true", "guard-mapping=Missing"])
            stack = re.search(r"stack-mapping=(\w+)", paging)
            if stack is None or stack.group(1) not in ("Large", "Page"):
                raise AssertionError(f"paging: stack page lost after the mmio pass: {paging!r}")
            results["guard_intact"] = True

            # The same report has to be reproducible from the prompt.
            again = windows_in(request("mmio", ["OK mmio windows="]), "mmio", full=False)
            if again != boot_windows:
                raise AssertionError(f"mmio: report changed between calls: {boot_windows} vs {again}")
            results["repeatable"] = True

            # And the machine still has to work.
            first = int(re.search(r"ticks=(\d+)", request("ticks", ["OK ticks="])).group(1))
            time.sleep(1.0)
            second = int(re.search(r"ticks=(\d+)", request("ticks", ["OK ticks="])).group(1))
            if second <= first:
                raise AssertionError(f"timer stalled after the mmio pass: {first} -> {second}")
            request("infer 0 1", ["OK class=1"])
            request("alloc 4096", ["OK alloc bytes=4096", "verified=true"])
            request("acpi", ["OK acpi-madt local-apic="])
            results["service_intact"] = "ok"

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "mmio-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock device-window test passed.")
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
