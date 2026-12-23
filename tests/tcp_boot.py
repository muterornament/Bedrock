#!/usr/bin/env python3
"""Verify the TCP state machine and its sequence arithmetic inside the kernel.

The unit tests drive the same transitions on the host. This boots the image and
checks the kernel reaches the same states, which catches the case where the
tests and the shipped code have drifted apart.

Nothing here touches a device: the segments are hand-built, so the machine needs
no network at all.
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
STEP = re.compile(r"tcp-step step=(\d+) name=(\S+) state=(\w+) action=(\w+)")
SUMMARY = re.compile(
    r"tcp-self-test steps=(\d+) final=(\w+) receive-next=(\d+) send-next=(\d+)"
)

# What each step must produce, in order.
EXPECTED = [
    ("open", "SynSent", "send"),
    ("syn-ack", "Established", "established"),
    ("data", "Established", "send"),
    ("close", "FinWait1", "send"),
    ("fin-ack", "FinWait2", "none"),
    ("fin", "TimeWait", "send"),
]


def main():
    results = {}
    env = {**os.environ}
    env.pop("BEDROCK_QWEN", None)
    env.pop("BEDROCK_NIC", None)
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

        try:
            boot = read_prompt(180, "boot")
            steps = STEP.findall(boot)
            if len(steps) != len(EXPECTED):
                raise AssertionError(f"boot: expected {len(EXPECTED)} steps, saw {steps}")
            for index, (observed, expected) in enumerate(zip(steps, EXPECTED)):
                number, name, state, action = observed
                want_name, want_state, want_action = expected
                if int(number) != index + 1:
                    raise AssertionError(f"boot: step numbering is wrong: {observed}")
                if (name, state, action) != (want_name, want_state, want_action):
                    raise AssertionError(
                        f"boot: step {number} ({name}) produced state={state} "
                        f"action={action}, expected state={want_state} action={want_action}"
                    )

            summary = SUMMARY.search(boot)
            if summary is None:
                raise AssertionError(f"boot: no tcp summary in {boot!r}")
            count, final, receive_next, send_next = summary.groups()
            if int(count) != len(EXPECTED):
                raise AssertionError(f"boot: summary counts {count} steps")
            if final != "TimeWait":
                raise AssertionError(f"boot: the connection ended in {final}, not TimeWait")
            # 5001 after the peer's SYN, plus ten bytes of data, plus the FIN.
            if int(receive_next) != 5012:
                raise AssertionError(f"boot: receive-next is {receive_next}, expected 5012")
            # 1000 for our SYN, plus one for our FIN.
            if int(send_next) != 1002:
                raise AssertionError(f"boot: send-next is {send_next}, expected 1002")
            results["steps"] = [
                {"name": name, "state": state, "action": action}
                for _, name, state, action in steps
            ]
            results["final"] = final
            results["receive_next"] = int(receive_next)
            results["send_next"] = int(send_next)

            # The command must reproduce the whole walk on demand.
            process.stdin.write(b"tcp\n")
            process.stdin.flush()
            again = read_prompt(30, "tcp")
            if len(STEP.findall(again)) != len(EXPECTED):
                raise AssertionError(f"tcp: the command did not repeat the walk: {again!r}")
            if STEP.findall(again) != steps:
                raise AssertionError("tcp: the command produced a different walk")
            results["repeatable"] = True

            # And the rest of the machine still works.
            process.stdin.write(b"ticks\n")
            process.stdin.flush()
            if "OK ticks=" not in read_prompt(30, "ticks"):
                raise AssertionError("ticks: the timer stopped")
            results["service_intact"] = "ok"

            target = ROOT / "target"
            target.mkdir(exist_ok=True)
            (target / "tcp-results.json").write_text(json.dumps(results, indent=2) + "\n")
            print("\nBedrock TCP state-machine test passed.")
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
