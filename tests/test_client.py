import socket
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from client import Client


class ClientTests(unittest.TestCase):
    def test_buffered_responses_and_request(self):
        left, right = socket.socketpair()
        with left, right:
            left.settimeout(1)
            right.settimeout(1)
            client = Client(left)
            right.sendall(b"boot\r\nbedrock> OK class=1\r\nbedrock> ")
            self.assertEqual(client.read_prompt(), "boot")
            self.assertEqual(client.request("infer 0 1"), "OK class=1")
            self.assertEqual(right.recv(32), b"infer 0 1\n")

    def test_reject_multiline_request(self):
        left, right = socket.socketpair()
        with left, right:
            with self.assertRaises(ValueError):
                Client(left).request("model\nreset")


if __name__ == "__main__":
    unittest.main()
