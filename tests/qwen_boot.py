#!/usr/bin/env python3
"""Boot Bedrock with actual Qwen weights and capture generated guest tokens.

The host only applies the tokenizer/chat template, transports token IDs and
decodes them. Transformer forward passes and greedy selection happen in Rust
in the booted UEFI guest. No host language-model runtime is called.
"""
import argparse
import json
import os
import re
import selectors
import subprocess
import sys
import time
from pathlib import Path
from tokenizers import Tokenizer

ROOT = Path(__file__).resolve().parents[1]
PROMPT = b"bedrock> "


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=ROOT / "target/qwen.brq")
    parser.add_argument("--tokenizer", type=Path, default=ROOT / "target/qwen/tokenizer.json")
    parser.add_argument("--prompt", default="Reply with only the word Hello.")
    parser.add_argument("--max-new-tokens", type=int, default=8)
    parser.add_argument("--expect", default=None, help="case-insensitive required substring")
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--output", type=Path, default=ROOT / "target/qwen-reply.json")
    args = parser.parse_args()
    tokenizer = Tokenizer.from_file(str(args.tokenizer))
    chat = "<|im_start|>user\n" + args.prompt + "<|im_end|>\n<|im_start|>assistant\n"
    ids = tokenizer.encode(chat, add_special_tokens=False).ids
    if not ids or not 1 <= args.max_new_tokens <= 64 - len(ids):
        raise ValueError("prompt plus output must fit the guest's 64-token context")
    print("Test prompt:", args.prompt, flush=True)
    print("Prompt token IDs:", ids, flush=True)
    env = {**os.environ, "BEDROCK_QWEN": str(args.model.resolve())}
    with subprocess.Popen(
        ["bash", str(ROOT / "scripts/run.sh"), "--headless"],
        cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, bufsize=0,
    ) as process, selectors.DefaultSelector() as poll:
        poll.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def read_prompt(timeout):
            deadline = time.monotonic() + timeout
            while PROMPT not in buffer:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError(f"guest prompt not received: {buffer[-2000:]!r}")
                chunk = os.read(process.stdout.fileno(), 4096)
                if not chunk:
                    raise RuntimeError(f"QEMU exited early: {buffer[-2000:]!r}")
                buffer.extend(chunk)
                sys.stdout.buffer.write(chunk)
                sys.stdout.flush()
            end = buffer.index(PROMPT) + len(PROMPT)
            response = bytes(buffer[:end])
            del buffer[:end]
            return response

        try:
            boot = read_prompt(180)
            if b"OK boot-services-exited" not in boot or b"OK llm-ready model=Qwen2.5-0.5B-Instruct" not in boot:
                raise RuntimeError("the booted guest did not load the Qwen model")
            command = f"generate {args.max_new_tokens} " + " ".join(map(str, ids))
            started = time.monotonic()
            process.stdin.write(command.encode("ascii") + b"\n")
            process.stdin.flush()
            response = read_prompt(args.timeout)
            if b"ERR " in response or b"OK generation-done" not in response:
                raise RuntimeError(f"guest generation failed: {response[-3000:]!r}")
            generated = [int(t) for t in re.findall(rb"OK token=(\d+)", response)]
            count = re.search(rb"OK generation-done count=(\d+)", response)
            if not generated or not count or int(count[1]) != len(generated):
                raise RuntimeError("invalid or empty generated token stream")
            if any(t >= 151936 for t in generated) or len(generated) > args.max_new_tokens:
                raise RuntimeError("invalid output token IDs")
            reply = tokenizer.decode(generated, skip_special_tokens=True).strip()
            result = {"model": "Qwen/Qwen2.5-0.5B-Instruct", "prompt": args.prompt,
                      "prompt_token_ids": ids, "generated_token_ids": generated,
                      "reply": reply, "generation_seconds": round(time.monotonic()-started, 3),
                      "execution": "Bedrock QEMU guest, after ExitBootServices, BRQ1 int8"}
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
            print("\nBEDROCK MODEL REPLY:", reply, flush=True)
            print("RESULT_JSON:", json.dumps(result, ensure_ascii=False), flush=True)
            if not reply or (args.expect and args.expect.casefold() not in reply.casefold()):
                raise AssertionError(f"unexpected reply: {reply!r}")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    main()
