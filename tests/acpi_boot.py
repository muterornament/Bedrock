#!/usr/bin/env python3
"""Verify ACPI discovery against the tables the firmware actually publishes.

The unit tests build synthetic tables and check every parser against them. This
boots the real image and checks that the root pointer really was found through
the UEFI configuration table, that the table walk finds the tables a q35 machine
is supposed to have, and that the interrupt-controller and PCIe-window fields
are sane — none of which a synthetic table can prove.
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
MADT = re.compile(
    r"acpi-madt local-apic=(0x[0-9a-f]+) processors=(\d+) enabled=(\d+) "
    r"io-apics=(\d+) io-apic=(0x[0-9a-f]+) overrides=(\d+) legacy-8259=(\w+)"
)
MCFG = re.compile(r"acpi-mcfg base=(0x[0-9a-f]+) segment=(\d+) bus=(\d+)-(\d+) entries=(\d+)")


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

        def check_report(text, context):
            """Assert the parts of the ACPI report that must hold on any machine."""
            for marker in [
                "OK acpi-rsdp revision=",
                "OK acpi-tables count=",
                "OK acpi-table signature=APIC",
                "OK acpi-table signature=FACP",
            ]:
                if marker not in text:
                    raise AssertionError(f"{context}: missing {marker!r} in {text!r}")
            if "ERR acpi-rsdp" in text or "ERR acpi-root" in text:
                raise AssertionError(f"{context}: ACPI root unusable: {text!r}")
            if "ERR acpi-madt" in text:
                raise AssertionError(f"{context}: MADT unusable: {text!r}")

            match = MADT.search(text)
            if match is None:
                raise AssertionError(f"{context}: no MADT summary in {text!r}")
            local_apic, processors, enabled, io_apics, io_apic, overrides, legacy = match.groups()
            if int(local_apic, 16) != 0xFEE00000:
                raise AssertionError(f"{context}: unexpected local APIC base {local_apic}")
            if int(processors) < 1:
                raise AssertionError(f"{context}: no processors reported")
            if not 1 <= int(enabled) <= int(processors):
                raise AssertionError(f"{context}: enabled={enabled} of processors={processors}")
            if int(io_apics) < 1:
                raise AssertionError(f"{context}: no I/O APIC reported")
            if int(io_apic, 16) == 0:
                raise AssertionError(f"{context}: I/O APIC base is zero")
            if int(overrides) < 0 or legacy not in ("true", "false"):
                raise AssertionError(f"{context}: malformed MADT summary")
            return {
                "local_apic": local_apic,
                "processors": int(processors),
                "enabled": int(enabled),
                "io_apics": int(io_apics),
                "io_apic": io_apic,
                "overrides": int(overrides),
                "legacy_8259": legacy == "true",
            }

        try:
            boot = read_prompt(180, "boot")
            for marker in [
                "OK acpi-rsdp-source address=0x",
                "present=true",
            ]:
                if marker not in boot:
                    raise AssertionError(f"boot: missing {marker!r} in {boot!r}")
            madt = check_report(boot, "boot")
            results["boot"] = "ok"
            results["madt"] = madt

            # q35 publishes a PCIe configuration window; if the firmware did not,
            # the kernel must say so rather than invent one.
            mcfg = MCFG.search(boot)
            if mcfg is not None:
                base, segment, start_bus, end_bus, entries = mcfg.groups()
                if int(base, 16) == 0:
                    raise AssertionError(f"boot: MCFG base is zero: {mcfg.group(0)!r}")
                if int(start_bus) > int(end_bus):
                    raise AssertionError(f"boot: MCFG bus range is inverted: {mcfg.group(0)!r}")
                if int(entries) < 1:
                    raise AssertionError(f"boot: MCFG has no entries: {mcfg.group(0)!r}")
                results["mcfg"] = {
                    "base": base,
                    "segment": int(segment),
                    "start_bus": int(start_bus),
                    "end_bus": int(end_bus),
                    "entries": int(entries),
                }
            else:
                if "OK acpi-mcfg absent" not in boot:
                    raise AssertionError(f"boot: MCFG neither parsed nor reported absent: {boot!r}")
                results["mcfg"] = "absent"

            # The same walk has to work on demand, after the kernel is on its own
            # page tables and its own stack.
            again = request("acpi", ["OK acpi-rsdp revision="])
            repeat = check_report(again, "acpi")
            if repeat != madt:
                raise AssertionError(f"acpi: report changed between calls: {madt} vs {repeat}")
            results["repeatable"] = True

            # Nothing above may have disturbed the rest of the service.
            request("paging", ["OK paging active=true"])
            request("infer 0 1", ["OK class=1"])
            request("frames", ["OK frames total="])
            results["service_intact"] = "ok"

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "acpi-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock ACPI discovery test passed.")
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
