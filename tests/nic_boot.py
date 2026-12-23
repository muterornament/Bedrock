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
STATUS = re.compile(r"nic-status value=(0x[0-9a-f]+) link-up=(\w+) init-done=(\w+)")
RESET = re.compile(r"nic-reset cleared=(\w+) polls=(\d+)")
TX = re.compile(
    r"nic-tx ring=(0x[0-9a-f]+) buffer=(0x[0-9a-f]+) bytes=(\d+) done=(\w+) "
    r"error=(\w+) polls=(\d+) head=(\d+) tail=(\d+)"
)
ARP = re.compile(
    r"arp-reply mac=([0-9a-f]{2}(?::[0-9a-f]{2}){5}) ip=(\d+)\.(\d+)\.(\d+)\.(\d+) polls=(\d+)"
)
PACKETS = re.compile(
    r"packets seen=(\d+) arp=(\d+) icmp=(\d+) udp=(\d+) tcp=(\d+) other=(\d+) foreign=(\d+)"
)
NEIGHBOUR = re.compile(
    r"neighbour lookup ip=(\d+)\.(\d+)\.(\d+)\.(\d+) hit=(\w+)(?: mac=([0-9a-f:]{17}))?"
)
UDP = re.compile(
    r"udp-sent destination=(\d+)\.(\d+)\.(\d+)\.(\d+):(\d+) source-port=(\d+) "
    r"bytes=(\d+) verified=(\w+) checksum=(\w+) done=(\w+) polls=(\d+)"
)
ICMP = re.compile(
    r"icmp-reply from=(\d+)\.(\d+)\.(\d+)\.(\d+) sequence=(\d+) payload=(\d+) polls=(\d+)"
)
AFTER = re.compile(r"nic-mac-after-reset address=([0-9a-f:]{17}) valid=(\w+) same=(\w+)")
MAC = re.compile(
    r"nic-mac address=([0-9a-f]{2}(?::[0-9a-f]{2}){5}) valid=(\w+) local=(\w+) "
    r"registers=(0x[0-9a-f]+)/(0x[0-9a-f]+)"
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
            # The second scan, and proof the machine still runs after the reset.
            for command in ("pci", "ticks", "infer 0 1"):
                process.stdin.write(command.encode("ascii") + b"\n")
                process.stdin.flush()
                read_prompt(60, command)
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
        # The station address must be readable, plausible, and the one QEMU
        # programs into the first adapter.
        status = STATUS.search(present)
        if status is None:
            raise AssertionError(f"e1000: no status register report in {present!r}")
        value, link_up, init_done = status.groups()
        if int(value, 16) == 0xFFFFFFFF:
            raise AssertionError(
                f"e1000: the status register reads all ones, so the window does not "
                f"point at the device: {status.group(0)!r}"
            )
        if link_up not in ("true", "false") or init_done not in ("true", "false"):
            raise AssertionError(f"e1000: malformed status flags: {status.group(0)!r}")

        mac = MAC.search(present)
        if mac is None:
            raise AssertionError(f"e1000: no station address reported in {present!r}")
        address, valid, local, ral, rah = mac.groups()
        if valid != "true":
            raise AssertionError(
                f"e1000: the controller reported an address that is not a station "
                f"address: {mac.group(0)!r}"
            )
        if not address.startswith("52:54:00"):
            raise AssertionError(
                f"e1000: expected QEMU's 52:54:00 prefix, read {address}: {mac.group(0)!r}"
            )
        if address != "52:54:00:12:34:56":
            raise AssertionError(
                f"e1000: read {address}, but QEMU programs 52:54:00:12:34:56 into the "
                f"first adapter -- if QEMU changed that default this assertion needs "
                f"updating, otherwise the register offset is wrong"
            )
        # Both scans must agree on the address too.
        if len(MAC.findall(present)) != 2 or len(set(MAC.findall(present))) != 1:
            raise AssertionError(f"e1000: the two scans disagree on the address: {present!r}")

        # The reset must complete, and must be bounded if it does not.
        reset = RESET.search(present)
        if reset is None:
            raise AssertionError(f"e1000: no reset report in {present!r}")
        cleared, polls = reset.groups()
        if cleared != "true":
            raise AssertionError(
                f"e1000: the controller did not finish resetting within the poll "
                f"bound: {reset.group(0)!r}"
            )
        if not 1 <= int(polls) <= 10_000:
            raise AssertionError(f"e1000: implausible poll count: {reset.group(0)!r}")

        # The controller reloads its address from the EEPROM during reset, so
        # this is a direct check that the reset really happened.
        after = AFTER.search(present)
        if after is None:
            raise AssertionError(f"e1000: no post-reset address report in {present!r}")
        after_address, after_valid, same = after.groups()
        if after_valid != "true" or same != "true":
            raise AssertionError(
                f"e1000: after reset the controller reports {after_address} "
                f"(valid={after_valid}, same={same}); the EEPROM reload is not "
                f"behaving as expected"
            )

        # The controller must have accepted the descriptor. This is the only
        # visible evidence that it read memory the driver wrote: a frame that
        # goes nowhere and a frame that was never queued look identical, but a
        # descriptor marked done means the device walked the ring.
        transmit = TX.search(present)
        if transmit is None:
            raise AssertionError(f"e1000: no transmit report in {present!r}")
        ring, buffer, length, done, error, polls, head, tail = transmit.groups()
        if done != "true":
            raise AssertionError(
                f"e1000: the controller never completed the descriptor within "
                f"{polls} polls: {transmit.group(0)!r}"
            )
        if error != "false":
            raise AssertionError(f"e1000: the controller reported a transmit error: {transmit.group(0)!r}")
        if int(length) < 60:
            raise AssertionError(f"e1000: frame shorter than the Ethernet minimum: {length}")
        if int(ring, 16) % 16 != 0 or int(buffer, 16) % 16 != 0:
            raise AssertionError(f"e1000: ring or buffer is not aligned: {transmit.group(0)!r}")
        if int(head) < 1:
            raise AssertionError(
                f"e1000: the descriptor completed but the ring head did not move: {transmit.group(0)!r}"
            )

        # The answer to the request must be remembered, and the table must hand
        # it back: a driver that re-asks the link for every frame is not usable.
        lookups = NEIGHBOUR.findall(present)
        if not lookups:
            raise AssertionError(f"e1000: the neighbour table was never consulted: {present!r}")
        hits = [entry for entry in lookups if entry[4] == "true"]
        misses = [entry for entry in lookups if entry[4] == "false"]
        if not misses:
            raise AssertionError(f"e1000: the table claimed a hit before anything was learned: {present!r}")
        if not hits:
            raise AssertionError(
                f"e1000: the answer was never stored in the table: {present!r}"
            )
        if "OK neighbour inserted ip=10.0.2.2 mac=" not in present:
            raise AssertionError(f"e1000: no insert was reported: {present!r}")
        # And the command must show the entry.
        table = request("neighbours", ["OK neighbours entries="])
        if "entries=1" not in table:
            raise AssertionError(f"neighbours: expected one entry: {table!r}")
        if "OK neighbour ip=10.0.2.2 mac=" not in table:
            raise AssertionError(f"neighbours: the gateway is missing from the table: {table!r}")

        # The receive ring must be programmed before anything can arrive.
        if "OK nic-rx ring=0x" not in present or "enabled=true" not in present:
            raise AssertionError(f"e1000: the receive ring was not enabled: {present!r}")
        if "OK arp-request target=10.0.2.2" not in present:
            raise AssertionError(f"e1000: no ARP request was sent: {present!r}")

        # The round trip: a peer the kernel does not control has to answer.
        reply = ARP.search(present)
        if reply is None:
            if "ERR arp-timeout" in present:
                raise AssertionError(
                    "e1000: the ARP request went unanswered -- the receive path, the "
                    "receive ring or the framing is wrong (transmit alone is proven "
                    "by the descriptor check above)"
                )
            raise AssertionError(f"e1000: no ARP outcome reported: {present!r}")
        mac_text, a, b, c, d, polls = reply.groups()
        if (int(a), int(b), int(c), int(d)) != (10, 0, 2, 2):
            raise AssertionError(f"e1000: the reply came from the wrong host: {reply.group(0)!r}")
        if mac_text in ("ff:ff:ff:ff:ff:ff", "00:00:00:00:00:00"):
            raise AssertionError(f"e1000: implausible peer address: {reply.group(0)!r}")
        if int(polls) < 1:
            raise AssertionError(f"e1000: implausible poll count: {reply.group(0)!r}")

        # The echo has to survive a real IP stack on the other side: the peer
        # parses our header, checks both checksums, and builds a reply.
        if "OK icmp-request target=10.0.2.2" not in present:
            raise AssertionError(f"e1000: no ICMP echo was sent: {present!r}")
        echo = ICMP.search(present)
        if echo is None:
            if "ERR icmp-timeout" in present:
                raise AssertionError(
                    "e1000: the echo went unanswered -- the IPv4 header, the "
                    "checksums or the receive path is wrong (ARP and transmit "
                    "are proven separately above)"
                )
            raise AssertionError(f"e1000: no ICMP outcome reported: {present!r}")
        a, b, c, d, sequence, payload, polls = echo.groups()
        if (int(a), int(b), int(c), int(d)) != (10, 0, 2, 2):
            raise AssertionError(f"e1000: the echo came from the wrong host: {echo.group(0)!r}")
        if int(payload) != 7:
            raise AssertionError(f"e1000: the peer echoed {payload} bytes, not 7: {echo.group(0)!r}")
        if int(sequence) != 1:
            raise AssertionError(f"e1000: the wrong sequence came back: {echo.group(0)!r}")

        # The datagram has to validate under the same checks a receiver applies,
        # including the pseudo-header checksum, and the controller has to take
        # it. There is no reply to wait for: the name server would need an
        # upstream this machine does not have.
        datagram = UDP.search(present)
        if datagram is None:
            raise AssertionError(f"e1000: no UDP report in {present!r}")
        a, b, c, d, port, source_port, length, verified, checksum, done, polls = datagram.groups()
        if verified != "true" or checksum != "true":
            raise AssertionError(
                f"e1000: the datagram did not validate locally: {datagram.group(0)!r}"
            )
        if done != "true":
            raise AssertionError(
                f"e1000: the controller never accepted the datagram: {datagram.group(0)!r}"
            )
        if int(port) != 53 or int(source_port) != 49152:
            raise AssertionError(f"e1000: unexpected ports: {datagram.group(0)!r}")
        if int(length) != 5:
            raise AssertionError(f"e1000: unexpected payload length: {datagram.group(0)!r}")
        if (int(a), int(b), int(c), int(d)) != (10, 0, 2, 2):
            raise AssertionError(f"e1000: datagram addressed to the wrong host: {datagram.group(0)!r}")

        # Frames must have been classified, not just handed to each parser in
        # turn: the counters are the only evidence of what actually arrived.
        counts = PACKETS.search(request("packets", ["OK packets seen="]))
        if counts is None:
            raise AssertionError("packets: unparsable report")
        seen, arp_count, icmp_count, udp_count, tcp_count, other, foreign = (
            int(value) for value in counts.groups()
        )
        if seen < 2:
            raise AssertionError(f"packets: only {seen} frames were classified")
        if arp_count < 1:
            raise AssertionError(f"packets: the ARP reply was never classified: {counts.group(0)!r}")
        if icmp_count < 1:
            raise AssertionError(f"packets: the echo reply was never classified: {counts.group(0)!r}")
        if arp_count + icmp_count + udp_count + tcp_count + other + foreign != seen:
            raise AssertionError(f"packets: the counts do not add up: {counts.group(0)!r}")
        results["packets"] = {
            "seen": seen,
            "arp": arp_count,
            "icmp": icmp_count,
            "foreign": foreign,
        }

        # And the machine must still work with a reset controller on the bus.
        if "OK ticks=" not in present:
            raise AssertionError(f"e1000: the timer stopped after the reset: {present!r}")
        if "OK class=1" not in present:
            raise AssertionError(f"e1000: inference failed after the reset: {present!r}")

        results["with_nic"] = {
            "reset_cleared": cleared == "true",
            "reset_polls": int(polls),
            "mac_after_reset": after_address,
            "neighbours": {
                "misses": len(misses),
                "hits": len(hits),
                "table": "10.0.2.2",
            },
            "udp": {
                "destination": f"{a}.{b}.{c}.{d}:{port}",
                "source_port": int(source_port),
                "bytes": int(length),
                "done": done == "true",
            },
            "icmp": {
                "from": f"{a}.{b}.{c}.{d}",
                "sequence": int(sequence),
                "payload": int(payload),
                "polls": int(polls),
            },
            "arp": {
                "peer": mac_text,
                "ip": f"{a}.{b}.{c}.{d}",
                "polls": int(polls),
            },
            "transmit": {
                "ring": ring,
                "buffer": buffer,
                "bytes": int(length),
                "done": done == "true",
                "error": error == "false",
                "polls": int(polls),
                "head": int(head),
                "tail": int(tail),
            },
            "status": value,
            "link_up": link_up == "true",
            "init_done": init_done == "true",
            "mac": address,
            "mac_valid": valid == "true",
            "mac_local": local == "true",
            "registers": [ral, rah],
        }
        results["with_nic"].update({
            "address": f"{bus}:{device}.{function}",
            "vendor": vendor,
            "device": did,
            "interface": interface,
            "bar": kind,
            "bar_address": bar,
            "mapped": mapped == "true",
        })

        # ---- a machine without one ----------------------------------------
        absent = boot("none")
        if "OK pci-network absent" not in absent:
            raise AssertionError(f"none: expected the kernel to report no NIC: {absent!r}")
        if NETWORK.search(absent) is not None:
            raise AssertionError(f"none: a NIC was reported on a machine without one: {absent!r}")
        if UDP.search(absent) is not None or "OK udp-sent" in absent:
            raise AssertionError(f"none: UDP ran with no NIC present: {absent!r}")
        if ICMP.search(absent) is not None or "OK icmp-request" in absent:
            raise AssertionError(f"none: ICMP ran with no NIC present: {absent!r}")
        if ARP.search(absent) is not None or "OK arp-request" in absent:
            raise AssertionError(f"none: ARP ran with no NIC present: {absent!r}")
        if TX.search(absent) is not None:
            raise AssertionError(f"none: a frame was transmitted with no NIC present: {absent!r}")
        if MAC.search(absent) is not None:
            raise AssertionError(f"none: a station address was read with no NIC present: {absent!r}")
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
