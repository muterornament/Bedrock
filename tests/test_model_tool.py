import json
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from model import encode


class ModelToolTests(unittest.TestCase):
    def test_xor_matches_firmware_example(self):
        spec = json.loads((ROOT / "models/xor.json").read_text())
        expected = "42524d3102020200" + "0000000000000000" + "01ffff01" + "0100000000000000" + "00000202"
        self.assertEqual(encode(spec).hex(), expected)

    def test_invalid_dimensions_and_weight_ranges(self):
        spec = json.loads((ROOT / "models/xor.json").read_text())
        for bad in (128, -129, 1.5, True):
            spec["hidden"]["weights"][0][0] = bad
            with self.assertRaises(ValueError):
                encode(spec)
        spec["hidden"]["weights"][0] = [1]
        with self.assertRaises(ValueError):
            encode(spec)

    def test_maximum_payload(self):
        spec = {
            "inputs": 16, "shift": 31,
            "hidden": {"weights": [[127] * 16 for _ in range(32)], "biases": [0] * 32},
            "output": {"weights": [[-128] * 32 for _ in range(16)], "biases": [0] * 16},
        }
        self.assertEqual(len(encode(spec)), 1224)


if __name__ == "__main__":
    unittest.main()
