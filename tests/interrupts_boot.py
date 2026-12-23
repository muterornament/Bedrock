#!/usr/bin/env python3
"""Verify the kernel-owned GDT/IDT, the timer interrupt and fault recovery.

Boots the real EFI image in QEMU and checks four things the boot log alone
cannot show:

* the timer actually fires while the kernel is idle in its serial poll,
* a recoverable CPU exception is reported and then resumed, so the service
  keeps answering requests afterwards,
* an unrecoverable exception stops the machine instead of resuming on state
  the kernel cannot trust,
* every exception is raised by real instructions, not simulated in the host.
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
TICKS = re.compile(rb"ticks=(\d+)")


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

        def read_prompt(timeout, context):
            return read_until(PROMPT, timeout, context)

        def request(command, expected, timeout=20):
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_prompt(timeout, command)
            for marker in expected:
                if marker not in response:
                    raise AssertionError(f"{command}: expected {marker!r} in {response!r}")
            return response

        def ticks(command="ticks"):
            match = TICKS.search(request(command, ["OK ticks="]).encode("ascii"))
            if match is None:
                raise AssertionError(f"{command}: no tick count in response")
            return int(match.group(1))

        try:
            boot = read_prompt(180, "boot")
            # The descriptor tables, the remapped controller and the timer.
            for marker in [
                "OK boot-services-exited",
                "OK gdt-loaded",
                "OK idt-loaded stubs=33 exceptions=32 timer-vector=32",
                "OK pic-remapped master=0x20 slave=0x28",
                "OK pit-programmed hz=100 divisor=11932 irq0=unmasked master-mask=0xfe",
                "OK interrupts-enabled timer-vector=32",
                "OK inference-ready",
            ]:
                if marker not in boot:
                    raise AssertionError(f"boot: missing {marker!r} in {boot!r}")
            results["boot"] = "ok"

            # The double-fault stack must be a real, non-zero stack top.
            stack = re.search(r"double-fault-stack=(0x[0-9a-f]+)", boot)
            if stack is None or int(stack.group(1), 16) == 0:
                raise AssertionError(f"boot: no double-fault stack in {boot!r}")
            results["double_fault_stack"] = stack.group(1)

            # The controller must leave only IRQ0 open, and the recovery point
            # must be armed for the request that is running.
            request("irq", ["master-mask=0xfe", "slave-mask=0xff", "recovery-armed=true"])
            results["mask"] = "0xfe"

            # The timer must fire while the kernel sits in its serial poll.
            first = ticks()
            time.sleep(1.5)
            second = ticks()
            if second <= first:
                raise AssertionError(f"timer did not advance: {first} -> {second}")
            elapsed = second - first
            if not 20 <= elapsed <= 400:
                raise AssertionError(f"timer advanced {elapsed} ticks in 1.5 s, expected about 150")
            results["ticks"] = {"first": first, "second": second, "in_1_5s": elapsed}

            # Recoverable faults: reported, then resumed, and the service lives.
            recoverable = [
                ("fault de", "vector=0", "divide-error"),
                ("fault bp", "vector=3", "breakpoint"),
                ("fault of", "vector=4", "overflow"),
                ("fault ud", "vector=6", "invalid-opcode"),
            ]
            for command, vector, name in recoverable:
                response = request(command, [
                    f"ERR cpu-exception {vector} name={name}",
                    f"OK fault-recovered {vector} name={name} action=resume",
                    "OK fault-recovered action=request-abandoned",
                ])
                if "FATAL" in response:
                    raise AssertionError(f"{command}: halted instead of recovering: {response!r}")
            results["recovered"] = [name for _, _, name in recoverable]

            # Still serving, and the timer kept running through the faults.
            #
            # A short wait first: the whole recovery sequence now completes in
            # less than one 10 ms tick, so reading immediately can legitimately
            # show no advance and would test the timing of the test rather than
            # the timer.
            time.sleep(0.25)
            after = ticks()
            if after <= second:
                raise AssertionError(f"timer stalled across recovered faults: {second} -> {after}")
            request("infer 0 1", ["OK class=1"])
            results["service_after_recovery"] = "ok"

            request("fault nope", ["ERR request unknown-fault"])
            results["rejected"] = "unknown-fault"

            # Unrecoverable: #GP must report the fault and stop, not resume.
            process.stdin.write(b"fault gp\n")
            process.stdin.flush()
            halted = read_until(b"action=halt", 20, "fault gp")
            for marker in ["ERR cpu-exception vector=13 name=general-protection", "action=halt"]:
                if marker not in halted:
                    raise AssertionError(f"fault gp: missing {marker!r} in {halted!r}")
            if "OK fault-recovered" in halted:
                raise AssertionError(f"fault gp: resumed an unrecoverable fault: {halted!r}")
            # Nothing may answer after a fatal fault.
            time.sleep(1.0)
            if PROMPT in buffer:
                raise AssertionError("fault gp: prompt returned after a fatal fault")
            results["halted_on_fault"] = "general-protection"

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "interrupt-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock interrupt and fault-recovery test passed.")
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
