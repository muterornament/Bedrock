#!/usr/bin/env python3
"""Boot with user-provided model files, switch models, reject bad files, lock inference."""
import json
import os
import selectors
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"bedrock> "

def main():
    models = ROOT / "target/esp/EFI/BOOT/MODELS"
    models.parent.mkdir(parents=True, exist_ok=True)
    # Never overwrite an existing user's directory.
    if models.exists():
        raise RuntimeError(f"Refusing to overwrite {models}; use a clean checkout")
    models.mkdir()
    try:
        for name in ("xor", "threshold"):
            command = subprocess.check_output([sys.executable, str(ROOT/"scripts/model.py"),
                str(ROOT/f"models/{name}.json")],text=True).strip()
            (models/f"{name}.brm").write_bytes(bytes.fromhex(command.split()[1]))
        (models/"broken.brm").write_bytes(b"BRM1\x00\x00\x00\x00")
        (models/"sarvam.gguf").write_bytes(b"GGUF")
        # Build the actual writable GPT/FAT image and boot it instead of QEMU's
        # synthetic directory drive. This also verifies the user-facing builder.
        subprocess.run(["bash", "scripts/build_models_usb.sh", *map(str,sorted(models.iterdir()))],
                       cwd=ROOT,check=True)
        with subprocess.Popen(["bash",str(ROOT/"scripts/run.sh"),"--headless"],
            cwd=ROOT,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,
            env={**os.environ,"RAM":"512M","BEDROCK_BOOT_IMAGE":"target/bedrock-models-x86_64.img"},bufsize=0) as p, selectors.DefaultSelector() as poll:
            poll.register(p.stdout,selectors.EVENT_READ)
            buffer = bytearray()
            def read_prompt(timeout=15):
                deadline = time.monotonic()+timeout
                while PROMPT not in buffer:
                    if not poll.select(max(0,deadline-time.monotonic())):
                        raise TimeoutError(bytes(buffer[-4000:]))
                    chunk = os.read(p.stdout.fileno(),4096)
                    if not chunk: raise RuntimeError("QEMU exited: "+str(buffer[-4000:]))
                    buffer.extend(chunk)
                    sys.stdout.buffer.write(chunk); sys.stdout.flush()
                end = buffer.index(PROMPT)+len(PROMPT)
                response = bytes(buffer[:end]); del buffer[:end]
                return response
            def request(command,expected):
                p.stdin.write(command.encode("ascii")+b"\n"); p.stdin.flush()
                response = read_prompt()
                assert expected in response,(command,expected,response)
                return response
            try:
                boot = read_prompt(120)
                assert b"OK boot-services-exited" in boot
                listing = request("models",b"count=4").lower()
                for name,state in [(b"xor.brm",b"ready"),(b"threshold.brm",b"ready"),
                                   (b"broken.brm",b"invalid"),(b"sarvam.gguf",b"unsupported")]:
                    assert any(b"name="+name in line and b"state="+state in line for line in listing.splitlines()),listing
                request("use threshold.brm",b"OK model-selected")
                request("infer 5",b"OK class=0 scores=10,5")
                request("infer 20",b"OK class=1 scores=10,20")
                request("use sarvam.gguf",b"ERR model-unavailable state=unsupported")
                request("infer 20",b"OK class=1 scores=10,20")
                request("use broken.brm",b"ERR model-unavailable state=invalid")
                request("use xor.brm",b"OK model-selected")
                request("infer 1 1",b"OK class=0")
                request("infer 1 0",b"OK class=1")
                request("safety",b"OK safety=ready")
                request("safety stop",b"OK safety=locked reboot-required")
                for command in ("infer 1 0","generate 1 1","reset","use threshold.brm"):
                    request(command,b"ERR safety-locked reason=OperatorStop")
                request("safety",b"OK safety=locked")
                result={"discovery":"passed","switching":"passed","invalid_models":"rejected",
                        "unsupported_models":"reported","interlock":"passed","physical_thermal":"not tested"}
                (ROOT/"target/model-discovery-results.json").write_text(json.dumps(result,indent=2)+"\n")
            finally:
                if p.poll() is None:
                    p.terminate()
                    try: p.wait(timeout=5)
                    except subprocess.TimeoutExpired: p.kill(); p.wait()
    finally:
        shutil.rmtree(models)
    print("Model discovery and safety interlock passed.")
if __name__ == "__main__":
    main()
