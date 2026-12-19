# Bedrock wire protocol: BRP1 and BRM1

## BRP1 serial service

Transport: COM1, 115200 baud, 8 data bits, no parity, 1 stop bit, polling.
The QEMU socket bridge passes this byte stream through unchanged.

The server prints startup diagnostics and a prompt (`bedrock> `, including
the space). Send one ASCII command ending in LF, CR or CRLF. Wait for the
next prompt before sending another command. Responses are one line with
`OK` or `ERR` followed by details. Empty lines produce only the prompt.
The serial service does not echo request characters.

| Request | Action |
| --- | --- |
| `help` | Print command list |
| `info` | CPU vendor, UEFI conventional memory bytes/regions |
| `model` | Active model dimensions and size |
| `infer -128 127` | Run one classification; input length must match the model |
| `load 42524d31...` | Decode hex and validate the complete binary model, then activate it |
| `reset` | Restore default XOR model |

Input values must be decimal integers from -128 through 127. Inference replies
look like `OK class=1 scores=1,2`; scores are raw output accumulators and
the class is the lowest index with the maximum score. A malformed or
oversized request does not change the active model. The maximum request
line is 2453 bytes, excluding its line terminator. An overlong line is
discarded through the next terminator.

## BRM1 model binary

All counts are unsigned bytes. Biases use signed little-endian 32-bit integers.
Weights are signed 8-bit integers, stored with one output row at a time.

| Field | Size |
| --- | --- |
| ASCII magic `BRM1` | 4 |
| Input count I (1..16) | 1 |
| Hidden count H (1..32) | 1 |
| Output count O (1..16) | 1 |
| Hidden right shift S (0..31) | 1 |
| Hidden biases | 4H |
| Hidden weights | HI |
| Output biases | 4O |
| Output weights | OH |

Exact length is `8 + 4H + HI + 4O + OH` (maximum 1224 bytes); trailing bytes,
zero dimensions, oversized counts and invalid shift values are rejected.

Hidden activation j:

```text
a[j] = clamp((hidden_bias[j] + sum_i(hidden_weight[j,i] * input[i])) >> S, 0, 127)
```

Output k:

```text
score[k] = output_bias[k] + sum_j(output_weight[k,j] * a[j])
```

Both dot products accumulate in signed 64-bit arithmetic. There is no
softmax, floating-point conversion, batch input, or on-device training.
The encoder takes already-quantized weights, not ONNX, GGUF, or safetensors
files. The loaded model is discarded on reboot.

## Trust boundary

This early-stage service is designed for controlled local development.
No authentication, encryption, interrupt-driven I/O, rate limiting,
persistent storage or isolation is implemented. Do not deploy it as an
internet-accessible inference server.


The companion HTTPS gateway described in [API.md](API.md) authenticates and
encrypts API requests and exposes a separate opt-in task worker. BRP1 itself
remains a trusted local serial link and must not be exposed to the internet.


## Boot model catalog and interlock

`models` lists discovered entries and the active ID. `use <id|filename>`
selects a ready model; unsupported or rejected files remain inactive.
`model` reports the active dense dimensions or transformer context.
`infer` is for BRM1; `generate` is for BRQ1. `reset` restores the diagnostic
dense model, without unlocking safety. `safety` reports interlock/thermal
status; `safety stop` latches an operator stop until reboot. A safety lock
rejects further computation and model changes. On a supported physical Intel
CPU a thermal alert halts the boot CPU rather than accepting more work.
See [MODELS.md](MODELS.md) for bounds and physical safety limitations.
