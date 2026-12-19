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
DEFAULT_PROMPT = "Reply with only the word Hello."
SUITE = [
    ("greeting", DEFAULT_PROMPT, 8, "Hello"),
    ("arithmetic", "What is 2 + 2? Answer with a number.", 12, "4"),
    ("geography", "What is the capital city of India?", 16, "New Delhi"),
    ("repeat-greeting", DEFAULT_PROMPT, 8, "Hello"),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=ROOT / "target/qwen.brq")
    parser.add_argument("--tokenizer", type=Path, default=ROOT / "target/qwen/tokenizer.json")
    parser.add_argument("--prompt", default=DEFAULT_PROMPT)
    parser.add_argument("--transport",choices=("fwcfg","esp","catalog"),default="fwcfg")
    parser.add_argument("--suite", action="store_true", help="run independent prompts and verify KV cache isolation")
    parser.add_argument("--max-new-tokens", type=int, default=8)
    parser.add_argument("--expect", default=None, help="case-insensitive required substring")
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--output", type=Path, default=ROOT / "target/qwen-reply.json")
    args = parser.parse_args()
    tokenizer = Tokenizer.from_file(str(args.tokenizer))
    cases = SUITE if args.suite else [("custom", args.prompt, args.max_new_tokens, args.expect)]
    prepared = []
    for name, prompt, budget, expected in cases:
        chat = "<|im_start|>user\n" + prompt + "<|im_end|>\n<|im_start|>assistant\n"
        ids = tokenizer.encode(chat, add_special_tokens=False).ids
        if not ids or not 1 <= budget <= 64 - len(ids):
            raise ValueError("prompt plus output must fit the guest's 64-token context")
        prepared.append((name, prompt, budget, expected, ids))
    env = {**os.environ, "BEDROCK_QWEN": str(args.model.resolve()), "BEDROCK_MODEL_TRANSPORT": args.transport}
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
            if b"OK boot-services-exited" not in boot:
                raise RuntimeError("the guest did not complete the boot handoff")
            if args.transport == "catalog":
                expected = ("OK llm-ready model="+args.model.name+" format=BRQ1").encode().lower()
                if expected not in boot.lower() or b"OK qwen-boot-self-test=" in boot:
                    raise RuntimeError("the guest did not select the supplied catalog model")
            else:
                if b"OK llm-ready model=Qwen2.5-0.5B-Instruct" not in boot:
                    raise RuntimeError("the booted guest did not load the Qwen model")
                if b"OK qwen-boot-self-test=passed" not in boot:
                    raise RuntimeError("guest boot-time Qwen arithmetic self-test failed")
            source = b"source=uefi-filesystem" if args.transport in ("esp","catalog") else b"source=fwcfg"
            if source not in boot:
                raise RuntimeError(f"the guest did not use the requested model transport: {args.transport}")
            def request(command, timeout):
                process.stdin.write(command.encode("ascii") + b"\n")
                process.stdin.flush()
                return read_prompt(timeout)
            if args.transport == "catalog":
                listing = request("models",12).lower()
                assert ("name="+args.model.name).encode().lower() in listing
                assert b"format=brq1 state=ready" in listing
                assert b"OK model-selected" in request("use "+args.model.name,30)
                assert b"OK format=BRQ1" in request("model",12)

            results = []
            failures = []
            if args.suite:
                invalid = request("generate 1 151936", 12)
                if b"ERR generation-token" not in invalid:
                    failures.append("out-of-vocabulary token was not rejected")
                else:
                    print("PASS: out-of-vocabulary token rejected", flush=True)

            for name, prompt, budget, expected, ids in prepared:
                print("Test case:", name, flush=True)
                print("Test prompt:", prompt, flush=True)
                print("Prompt token IDs:", ids, flush=True)
                command = f"generate {budget} " + " ".join(map(str, ids))
                started = time.monotonic()
                response = request(command, args.timeout)
                if b"ERR " in response or b"OK generation-done" not in response:
                    raise RuntimeError(f"guest generation failed: {response[-3000:]!r}")
                generated = [int(t) for t in re.findall(rb"OK token=(\d+)", response)]
                count = re.search(rb"OK generation-done count=(\d+)", response)
                if not generated or not count or int(count[1]) != len(generated):
                    raise RuntimeError("invalid or empty generated token stream")
                if any(t >= 151936 for t in generated) or len(generated) > budget:
                    raise RuntimeError("invalid output token IDs")
                reply = tokenizer.decode(generated, skip_special_tokens=True).strip()
                passed = bool(reply) and (not expected or expected.casefold() in reply.casefold())
                if name == "arithmetic":
                    passed = bool(re.search(r"(?<![0-9])4(?![0-9])", reply))
                result = {
                    "case": name, "model": args.model.name if args.transport == "catalog" else "Qwen/Qwen2.5-0.5B-Instruct", "prompt": prompt,
                    "prompt_token_ids": ids, "generated_token_ids": generated,
                    "reply": reply, "generation_seconds": round(time.monotonic()-started, 3),
                    "expected_substring": expected, "passed": passed,
                    "execution": "Bedrock QEMU guest, after ExitBootServices, BRQ1 int8",
                    "model_transport": args.transport,
                }
                results.append(result)
                if not passed:
                    failures.append(f"{name}: expected {expected!r}, got {reply!r}")
                if name == "repeat-greeting" and generated != results[0]["generated_token_ids"]:
                    failures.append("repeat prompt changed after unrelated requests; check KV cache isolation")
                print("\nBEDROCK MODEL REPLY:", reply, flush=True)
                print("RESULT_JSON:", json.dumps(result, ensure_ascii=False), flush=True)
                # Persist each observed answer immediately in case a later prompt fails.
                report = {"model": result["model"], "execution": result["execution"],
                          "results": results, "failures": failures} if args.suite else result
                args.output.parent.mkdir(parents=True, exist_ok=True)
                args.output.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
            if failures:
                raise AssertionError("; ".join(failures))
            if args.suite:
                print("PASS: all prompt assertions and repeat-prompt KV cache isolation", flush=True)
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
