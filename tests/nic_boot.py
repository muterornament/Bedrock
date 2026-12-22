#!/usr/bin/env python3
"""Verify that the kernel finds a network controller and maps its registers.

Two machines are booted. One has an emulated NIC; the kernel must find it by
class code, read its base address register and map that window uncached. The
other has no NIC at all; the kernel must say so plainly rather than reporting a
device or faulting on a read of nothing.

Neither boot writes to configuration space. Sizing a base address register means
writing all ones to a live device, which is not something this milestone does.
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
NETWORK = re.compile(
    r"pci-network address=([0-9a-f]{2}):([0-9a-f]{2})\.(\d) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) interface=([0-9a-f]{2}) bar=(\w+) bar-address=(0x[0-9a-f]+) "
    r"mapped=(\w+)"
)


def boot(nic):
    """Boot once with the given NIC setting and return the captured transcript."""
    env = {**os.environ, "BEDROCK_NIC": nic}
    env.pop("BEDROCK_QWEN", None)
    transcript = []
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"],
        cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def read_prompt(timeout, context):
            deadline = time.monotonic() + timeout
            while PROMPT not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"{nic}/{context}: prompt not received: {buffer[-4000:]!r}")
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"{nic}/{context}: QEMU exited: {buffer[-4000:]!r}")
                buffer.extend(chunk)
                sys.stdout.buffer.write(chunk)
                sys.stdout.flush()
            end = buffer.index(PROMPT) + len(PROMPT)
            response = bytes(buffer[:end])
            del buffer[:end]
            text = response.decode("ascii", errors="replace")
            transcript.append(text)
            return text

        try:
            read_prompt(180, "boot")
            process.stdin.write(b"pci\n")
            process.stdin.flush()
            read_prompt(60, "pci")
            return "".join(transcript)
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def main():
    results = {}
    try:
        # ---- a machine with a NIC -----------------------------------------
        present = boot("e1000")
        if "ERR pci" in present:
            raise AssertionError(f"e1000: the scan reported a failure: {present!r}")
        if "OK pci-network absent" in present:
            raise AssertionError(f"e1000: the kernel did not find the NIC: {present!r}")
        match = NETWORK.search(present)
        if match is None:
            raise AssertionError(f"e1000: no network report in {present!r}")
        bus, device, function, vendor, did, interface, kind, bar, mapped = match.groups()
        if vendor in ("0xffff", "0x0000"):
            raise AssertionError(f"e1000: implausible vendor {vendor}")
        if kind != "memory":
            raise AssertionError(f"e1000: the NIC's register window is {kind}, not memory")
        if int(bar, 16) == 0:
            raise AssertionError("e1000: the register window is at address zero")
        if mapped != "true":
            raise AssertionError(f"e1000: the register window was not mapped: {match.group(0)!r}")
        # The scan must be reproducible from the prompt.
        if len(NETWORK.findall(present)) < 2:
            raise AssertionError(f"e1000: the second scan reported no NIC: {present!r}")
        reports = set(NETWORK.findall(present))
        if len(reports) != 1:
            raise AssertionError(f"e1000: the two scans disagree: {reports}")
        results["with_nic"] = {
            "address": f"{bus}:{device}.{function}",
            "vendor": vendor,
            "device": did,
            "interface": interface,
            "bar": kind,
            "bar_address": bar,
            "mapped": mapped == "true",
        }

        # ---- a machine without one ----------------------------------------
        absent = boot("none")
        if "OK pci-network absent" not in absent:
            raise AssertionError(f"none: expected the kernel to report no NIC: {absent!r}")
        if NETWORK.search(absent) is not None:
            raise AssertionError(f"none: a NIC was reported on a machine without one: {absent!r}")
        results["without_nic"] = "absent"

        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        (target / "nic-results.json").write_text(json.dumps(results, indent=2) + "\n")
        print("\nBedrock network-controller test passed.")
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
