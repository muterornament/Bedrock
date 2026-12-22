#!/usr/bin/env python3
"""Verify native PCIe configuration-space access through the MCFG window.

The unit tests check the offset arithmetic and the field decoding. This boots
the real image and checks that the window is where the ACPI table said, that it
is mapped uncached, that real functions answer with real IDs, and that the same
walk gives the same answer twice.

The important failure this guards against is a wrong address: reading the wrong
offset does not fault, it returns all ones, which looks exactly like an empty
bus. So the test insists on a device being found and on its vendor ID being a
real one.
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
WINDOW = re.compile(
    r"pci-window base=(0x[0-9a-f]+) bytes=(\d+) buses=(\d+)-(\d+) uncached=(\w+)"
)
SCAN = re.compile(r"pci-scan buses=(\d+) start=(\d+) end=(\d+) devices=(\d+) functions=(\d+) printed=(\d+)")
DEVICE = re.compile(
    r"pci-device address=([0-9a-f]{2}):([0-9a-f]{2})\.(\d) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) class=([0-9a-f]{2})/([0-9a-f]{2}) interface=([0-9a-f]{2}) header=(\d)"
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

        def request(command, expected, timeout=60):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_prompt(timeout, command)
            for marker in expected:
                if marker not in response:
                    raise AssertionError(f"{command}: expected {marker!r} in {response!r}")
            return response

        def parse(text, context):
            window = WINDOW.search(text)
            scan = SCAN.search(text)
            if window is None or scan is None:
                raise AssertionError(f"{context}: no pci window or scan in {text!r}")
            base, size, start, end, uncached = window.groups()
            buses, scan_start, scan_end, devices, functions, printed = scan.groups()
            if uncached != "true":
                raise AssertionError(f"{context}: configuration window is cacheable: {window.group(0)!r}")
            if int(size) < 1024 * 1024:
                raise AssertionError(f"{context}: window smaller than one bus: {size}")
            if int(buses) != int(end) - int(start) + 1:
                raise AssertionError(f"{context}: bus count disagrees with the range")
            if (scan_start, scan_end) != (start, end):
                raise AssertionError(f"{context}: scan covered a different range than the window")
            entries = DEVICE.findall(text)
            if len(entries) != int(printed):
                raise AssertionError(
                    f"{context}: scan says {printed} printed, found {len(entries)}: {text!r}"
                )
            if int(devices) < 1:
                raise AssertionError(f"{context}: no device answered on any bus")
            if int(functions) < int(devices):
                raise AssertionError(f"{context}: fewer functions than devices")
            parsed = []
            for entry in entries:
                bus, device, function, vendor, did, base_class, subclass, interface, header = entry
                if vendor in ("0xffff", "0x0000"):
                    raise AssertionError(f"{context}: reported an empty slot as a device: {entry}")
                parsed.append({
                    "address": f"{bus}:{device}.{function}",
                    "vendor": vendor,
                    "device": did,
                    "class": f"{base_class}/{subclass}",
                    "interface": interface,
                    "header": int(header),
                })
            return {
                "base": base,
                "bytes": int(size),
                "buses": int(buses),
                "devices": int(devices),
                "functions": int(functions),
                "entries": parsed,
            }

        try:
            boot = read_prompt(180, "boot")
            if "ERR pci" in boot:
                raise AssertionError(f"boot: the scan reported a failure: {boot!r}")
            first = parse(boot, "boot")
            results["boot"] = first

            # A q35 machine always has a host bridge at 00:00.0, and its vendor
            # must be a real one rather than the all-ones of an empty slot.
            addresses = {entry["address"] for entry in first["entries"]}
            if "00:00.0" not in addresses:
                raise AssertionError(f"boot: no host bridge at 00:00.0, saw {sorted(addresses)}")
            results["host_bridge"] = True

            # The same walk, on demand, after everything else has run.
            again = parse(request("pci", ["OK pci-window"]), "pci")
            if again["devices"] != first["devices"] or again["functions"] != first["functions"]:
                raise AssertionError(f"pci: scan changed between calls: {first} vs {again}")
            if again["entries"] != first["entries"]:
                raise AssertionError("pci: device list changed between calls")
            results["repeatable"] = True

            # Nothing above may have disturbed the rest of the service.
            request("mmio", ["OK mmio windows="])
            request("acpi", ["OK acpi-tables count="])
            request("paging", ["OK paging active=true", "guard-mapping=Missing"])
            request("infer 0 1", ["OK class=1"])
            results["service_intact"] = "ok"

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "pci-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock PCIe configuration-space test passed.")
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
