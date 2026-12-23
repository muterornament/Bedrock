#!/usr/bin/env python3
"""Verify the physical frame allocator and the kernel heap on real memory.

The unit tests exercise both allocators over synthetic buffers. This boots the
EFI image and checks the same contracts against the memory the firmware
actually handed over:

* frames come back aligned, distinct, cleared and inside the reported pool,
* every frame can be returned and handed out again,
* the heap's free list still accounts for every byte after real allocations,
* an over-large request is refused rather than halting the machine.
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
FRAMES = re.compile(r"frames total=(\d+) used=(\d+) free=(\d+) total_bytes=(\d+) free_bytes=(\d+)")
HEAP = re.compile(r"heap ready=(\w+) bytes=(\d+) allocated=(\d+) available=(\d+) peak=(\d+) blocks=(\d+)")
ALLOCATED = re.compile(r"allocated=(\d+)->(\d+)->(\d+)")
DMA = re.compile(
    r"dma ready=(\w+) base=(0x[0-9a-f]+) bytes=(\d+) used=(\d+) available=(\d+) "
    r"peak=(\d+) allocations=(\d+) failures=(\d+)"
)
DMA_SELF = re.compile(r"dma-self-test first=(0x[0-9a-f]+) second=(0x[0-9a-f]+)")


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

        try:
            boot = read_prompt(180, "boot")
            for marker in [
                "OK frames-ready regions=",
                "OK heap-ready base=0x",
                "OK frames-self-test frames=4",
                "OK heap-self-test blocks=1",
                "OK dma-ready base=0x",
                "OK dma-self-test first=0x",
            ]:
                if marker not in boot:
                    raise AssertionError(f"boot: missing {marker!r} in {boot!r}")
            if "ERR frames-self-test" in boot or "ERR heap-self-test" in boot or "ERR dma" in boot:
                raise AssertionError(f"boot: allocator self-test failed: {boot!r}")
            results["boot"] = "ok"

            # The pool must be real memory, and none of it may be lost.
            match = FRAMES.search(request("frames", ["OK frames"]))
            if match is None:
                raise AssertionError("frames: unparsable report")
            total, used, free, total_bytes, free_bytes = (int(g) for g in match.groups())
            if total == 0:
                raise AssertionError("frames: the allocator found no memory")
            # Some frames are legitimately in use at boot: the page tables took
            # eleven of them when paging was installed, and those are held for
            # the life of the kernel. What matters is that the books balance.
            assert used + free == total, (
                f"frames: used {used} + free {free} != total {total}"
            )
            if used > 16:
                raise AssertionError(
                    f"frames: {used} frames already in use at boot, more than the page tables need"
                )
            assert total_bytes == total * 4096, "frames: byte count is not frame sized"
            assert free_bytes == free * 4096, "frames: free bytes are not frame sized"
            results["frames"] = {"total": total, "total_bytes": total_bytes}

            # Take and return frames; the pool must be whole again afterwards.
            request("frames test", ["OK frames-test verified=4 released=4"])
            request("frames 8", ["OK frames-test verified=8 released=8"])
            request("frames 99", ["ERR request frame-count"])
            request("frames 0", ["ERR request frame-count"])
            after = FRAMES.search(request("frames", ["OK frames"]))
            if int(after.group(2)) != used:
                raise AssertionError(
                    f"frames: self-test changed the used count from {used}: {after.group(0)!r}"
                )
            if int(after.group(1)) != total:
                raise AssertionError("frames: pool size changed across self-tests")
            results["frames_test"] = "ok"

            # The heap starts empty and reports its own region size.
            match = HEAP.search(request("heap", ["OK heap"]))
            if match is None:
                raise AssertionError("heap: unparsable report")
            if match.group(1) != "true":
                raise AssertionError(f"heap: not ready: {match.group(0)!r}")
            heap_bytes = int(match.group(2))
            if heap_bytes < 64 * 1024:
                raise AssertionError(f"heap: only {heap_bytes} bytes")
            if int(match.group(3)) != 0:
                raise AssertionError("heap: allocated bytes at boot")
            if int(match.group(6)) != 0:
                raise AssertionError("heap: live blocks at boot")
            results["heap_bytes"] = heap_bytes

            # A real allocation through the global allocator, then release.
            for size in (64, 4096, 16384):
                response = request(f"alloc {size}", [f"OK alloc bytes={size}", "verified=true"])
                live = ALLOCATED.search(response)
                if live is None:
                    raise AssertionError(f"alloc {size}: no live-byte figures: {response!r}")
                before, during, after = (int(g) for g in live.groups())
                if before != 0 or during == 0 or after != 0:
                    raise AssertionError(
                        f"alloc {size}: heap did not return to zero: {live.group(0)!r}"
                    )
            # The free list still accounts for the whole region.
            match = HEAP.search(request("heap", ["OK heap"]))
            if int(match.group(3)) != 0 or int(match.group(6)) != 0:
                raise AssertionError(f"heap: not empty after release: {match.group(0)!r}")
            assert int(match.group(4)) == heap_bytes, "heap: available bytes did not recover"
            results["alloc"] = "ok"

            # Refusals, not panics: nothing here may halt the machine.
            request("alloc 0", ["ERR request size"])
            request("alloc 999999999", ["ERR request size"])
            request("alloc x", ["ERR request size"])
            request("heap", ["OK heap ready=true"])
            results["refused"] = "ok"

            # The device pool is the only memory a device will read by physical
            # address, so its blocks must be aligned and distinct.
            self_test = DMA_SELF.search(boot)
            if self_test is None:
                raise AssertionError(f"boot: no device-pool self-test in {boot!r}")
            first, second = (int(value, 16) for value in self_test.groups())
            if first % 4096 != 0 or second % 4096 != 0:
                raise AssertionError(f"boot: unaligned device block: {self_test.group(0)!r}")
            if first + 4096 > second:
                raise AssertionError(f"boot: device blocks overlap: {self_test.group(0)!r}")

            match = DMA.search(request("dma", ["OK dma"]))
            if match is None:
                raise AssertionError("dma: unparsable report")
            ready, base, size, used, available, peak, allocations, failures = match.groups()
            if ready != "true":
                raise AssertionError(f"dma: pool not ready: {match.group(0)!r}")
            if int(size) < 16 * 1024:
                raise AssertionError(f"dma: pool only {size} bytes")
            if int(base, 16) % 4096 != 0:
                raise AssertionError(f"dma: pool base is not page aligned: {base}")
            if int(used) < 8192:
                raise AssertionError(f"dma: self-test left no trace: used={used}")
            if int(available) == 0:
                raise AssertionError(f"dma: pool is exhausted at boot: {match.group(0)!r}")
            if int(used) + int(available) != int(size):
                raise AssertionError(f"dma: accounting does not add up: {match.group(0)!r}")
            if int(allocations) < 2:
                raise AssertionError(f"dma: fewer allocations than the self-test made")
            results["dma"] = {
                "base": base,
                "bytes": int(size),
                "used": int(used),
                "available": int(available),
            }

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "memory-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock memory allocator test passed.")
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
