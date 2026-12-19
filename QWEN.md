# Qwen language-model boot test

Bedrock now has an experimental native transformer path for the pinned
[Qwen2.5-0.5B-Instruct checkpoint](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct)
(approximately 0.49 billion parameters, Apache 2.0). The actual original
checkpoint is downloaded by the CI runner and checked against SHA-256 before
conversion, not committed to Git.

## Execution boundary

Host Python downloads the checkpoint, converts weights to the BRQ1 layout,
applies Qwen's chat template and tokenizer, and decodes returned token IDs.
It does **not** run a transformer, call an API, or produce response tokens.

Bedrock's no_std Rust UEFI image reserves model RAM, transfers weights using
QEMU's fw_cfg DMA device, exits Boot Services, and evaluates the 24-layer
transformer itself. It implements RMSNorm, grouped-query attention, rotary
position embeddings, a per-layer KV cache, SiLU gated FFN, the tied output head
and greedy next-token selection, with SSE2 integer dot products.
The original BRM1 classifier remains available when no language model is
attached.

The CPU-only path is experimental and restricted to this exact Qwen
architecture. The tokenizer is host-side, context is 64 tokens total, one
request executes at a time, and the weights use simple per-row symmetric int8
quantization. This is not arbitrary GGUF/ONNX loading or native guest networking.
The DMA loader is specific to QEMU's firmware configuration interface; real
hardware model I/O remains unimplemented.

Sarvam-1 is a larger 2B base text-completion model, not instruction-tuned,
so Qwen is the first test target. Sarvam support requires a separate compatible
architecture/export path and hardware/CI performance validation.

## Reproduce the prompt test

Linux or WSL with stable Rust, QEMU, OVMF, curl and Python:

```bash
sudo apt install qemu-system-x86 ovmf curl python3-venv
rustup target add x86_64-unknown-uefi
python3 -m venv .venv
.venv/bin/pip install numpy tokenizers
.venv/bin/python scripts/prepare_qwen.py
.venv/bin/python tests/qwen_boot.py --prompt "Reply with only the word Hello." --expect Hello
```

Allow several GB of disk space for the original checkpoint (about 988 MB),
tokenizer, generated int8 weights (about 0.5 GB) and build outputs. QEMU uses
1.5 GiB of guest RAM by default when a model is attached. KVM can be used where
supported by setting `BEDROCK_ACCEL=kvm`; TCG can be slow.

The default push workflow boots only once and performs a suite of independent
greeting, arithmetic and geography prompts, repeats the greeting to check KV
cache isolation, and rejects an out-of-vocabulary request. Each observed answer
and its token IDs is saved before starting the next case. To run that locally:

```bash
.venv/bin/python tests/qwen_boot.py --suite
```

The test logs the boot handoff, model-ready marker, prefill progress, generated
token IDs and decoded text. It writes `target/qwen-reply.json`, uploaded as
the `bedrock-qwen-reply` artifact by GitHub Actions. A successful test requires
a real, nonempty guest-generated response and, for the default prompt, the
expected text "Hello" (case insensitive). Manual workflow dispatch accepts
a different short prompt.

## BRQ1 binary layout

Fixed x86-64 little-endian format; all matrices are row-major signed int8
preceded by one little-endian float32 scale per output row. The first eight
bytes are ASCII BRQ1 followed by four zero bytes.

- Embedding matrix (151936 x 896), tied to the output head.
- For each of 24 layers: two normalization vectors (896 each); query, key,
  value, output matrices (896x896, 128x896, 128x896, 896x896); query/key/value
  biases (896, 128, 128); gate and up matrices (4864x896 each); down matrix
  (896x4864).
- Final RMSNorm vector (896).
- 64x32 cosine table, then 64x32 sine table, float32.

The guest dynamically quantizes each activation vector, computes signed SIMD
integer dot products and rescales outputs to float32. The entire model is
RAM-resident, with a bounded static KV workspace. No host-side model execution
or trained-model approximation replaces the guest inference.

## Serial generation

Send `generate <max-new-tokens> <prompt-token-id> ...` after the
`OK llm-ready` and `bedrock> ` signals. Input token IDs must be within the
model vocabulary; prompt length plus output budget cannot exceed 64. The guest
emits prefill progress, one `OK token=N` per generated token (excluding EOS),
then `OK generation-done count=N` and the next prompt.

The test harness is the recommended text interface; it applies the tokenizer
and decodes the generated IDs. It does not invent an answer when the guest
fails.

### Model from the UEFI boot volume

To test the hardware-oriented firmware filesystem transport instead of QEMU's
fw_cfg model injection, install `gdisk dosfstools mtools` and run:

```bash
.venv/bin/python tests/qwen_boot.py --transport esp --prompt "What is 2 + 2? Answer with a number." --expect 4
```

This prepares a disposable GPT/FAT32 disk image, stores the original exported
BRQ1 weights beside BOOTX64.EFI as QWEN.BRQ, and boots it. Bedrock must read
those weights through UEFI's storage/filesystem protocol, exit Boot Services,
then generate the answer. CI also records this independent transport result.
