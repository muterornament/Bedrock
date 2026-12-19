#!/usr/bin/env python3
"""Batch client for the loopback QEMU serial bridge (not a guest TCP server)."""
import argparse
import socket
import sys
from pathlib import Path

from model import encode
import json

PROMPT = b"bedrock> "
MAX_LINE = 2453


class Client:
    def __init__(self, connection):
        self.connection = connection
        self.pending = bytearray()

    def read_prompt(self):
        while PROMPT not in self.pending:
            chunk = self.connection.recv(4096)
            if not chunk:
                raise ConnectionError("serial connection closed")
            self.pending.extend(chunk)
            if len(self.pending) > 256 * 1024:
                raise ValueError("unexpectedly large serial response")
        end = self.pending.index(PROMPT) + len(PROMPT)
        response = bytes(self.pending[:end - len(PROMPT)])
        del self.pending[:end]
        return response.decode("ascii", errors="replace").strip()

    def request(self, command):
        payload = command.encode("ascii")
        if not payload or len(payload) > MAX_LINE or any(b < 32 or b > 126 for b in payload):
            raise ValueError("expected one printable ASCII command")
        self.connection.sendall(payload + b"\n")
        return self.read_prompt()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=4444)
    parser.add_argument("--timeout", type=float, default=60)
    parser.add_argument("--load", type=Path, help="upload a BRM1 JSON weight specification before commands")
    parser.add_argument("commands", nargs="*", help='commands such as "infer 0 1"')
    args = parser.parse_args()
    try:
        with socket.create_connection(("127.0.0.1", args.port), timeout=args.timeout) as connection:
            client = Client(connection)
            print(client.read_prompt())
            commands = args.commands or ["info", "model"]
            if args.load:
                data = encode(json.loads(args.load.read_text(encoding="utf-8")))
                commands = ["load " + data.hex(), *commands]
            failed = False
            for command in commands:
                response = client.request(command)
                print(response)
                failed |= any(line.startswith("ERR ") for line in response.splitlines())
            return int(failed)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"client error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
