# User-supplied models and hardware interlock

Bedrock does not download or require a default LLM in the firmware. The executable can
start without any model file (only the built-in XOR diagnostic is then available).
The Qwen download in CI is a regression fixture, not a firmware requirement.
The older Qwen-specific image remains supported.

## Add and select models

On a writable UEFI boot volume, place the new `BOOTX64.EFI` and model files here:

```text
EFI/
  BOOT/
    BOOTX64.EFI
    MODELS/
      classifier.brm
      my-model.brq
      another-model.gguf
```

For QEMU: create the directory under `target/esp/EFI/BOOT/MODELS`, copy your
files and run `RAM=1536M bash scripts/run.sh --headless`. For a writable
GPT/FAT32 disk image, build with no weights or with your own files:

```sh
bash scripts/build_models_usb.sh
bash scripts/build_models_usb.sh /path/to/classifier.brm /path/to/model.brq
```

Output: `target/bedrock-models-x86_64.img` (regular file only).
CI publishes a boot-tested model-empty image as the `bedrock-model-optional-usb` artifact. Boot the
image with UEFI in your VM; transfer to a USB using a disk-image writer only
after carefully verifying the removable device. A physical drive write
erases that drive. Use a spare USB, not your system disk. Optical ISOs are
read-only; use the writable FAT media to add/change models without rebuilding.

The firmware scans the named directory once, before ExitBootServices. It does
not search other disks or download files. After reboot, use the serial console:

```text
models
use classifier.brm
model
infer 1 0
use my-model.brq
generate 4 151644 872 198
safety
safety stop
```

The catalog lists stable IDs for this boot, filenames, format, byte count,
and state: ready, unsupported, invalid, memory-limit or read-error.
Select by ID or case-insensitive filename. The first ready entry is selected
at boot; select another explicitly. Invalid or unsupported choices never replace
the active model. `reset` returns to the XOR diagnostic, not to a mandatory LLM.
Files added after boot require a reboot.

| Format | Detection | Inference |
|---|---|---|
| BRM1 (.brm) | Yes | Bounded quantized dense classifier |
| BRQ1 (.brq) | Yes | Fixed Qwen2.5-0.5B-compatible transformer layout |
| GGUF, safetensors, ONNX, PyTorch, TFLite, GGML | Filename recognition | Not implemented |

BRQ1 requires matching architecture, tensor layout, tokenizer, vocabulary and
64-token context. Merely renaming a GGUF or safetensors file will not convert it.
The default exporter downloads the pinned regression checkpoint, but the
same converter can export a local, architecture-compatible single-file
safetensors checkpoint without downloading a model:

```sh
python scripts/prepare_qwen.py --offline --cache /path/to/local-checkpoint --output my-model.brq
```

The input directory must contain a matching `config.json` and
`model.safetensors`. The tokenizer must match the checkpoint. No arbitrary-architecture
LLM or Sarvam weights are supported yet. Use the host tokenizer matching your
weights. The current HTTPS chat gateway is specifically configured for the
pinned Qwen tokenizer/identifier; custom selection is via BRP1 serial.

## Safety design and limitations

* Read-only filesystem discovery; fixed allowlisted filename syntax, bounds,
  actual-length checks, magic validation and dense/transformer shape validation.
  Model bytes are data, never executable plugins.
* Up to 24 discovered entries, 128 directory records, 1 GiB total preloaded
  weights and at least 128 MiB conventional RAM left at each model reservation.
  Limit calculations count page rounding; no allocation after the handoff.
  Insufficient memory is rejected instead of forcing allocation.
* SSE capability check before enabling the transformer instructions.
* The inference interlock latches the first computation fault or operator stop.
  It refuses inference, generation, model replacement and reset until reboot.
* On physical Intel processors explicitly advertising both MSRs and a digital
  thermal sensor, Bedrock only reads IA32_THERM_STATUS. It checks during idle
  serial polling, before inference, and between transformer layers and logits.
  An active thermal/critical/external throttling alert halts the boot CPU.
  This is cooperative polling, not an interrupt-driven emergency shutdown.
  Intel reference: [Intel SDM, Power and Thermal Management](https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html).
* Virtual machines, AMD and other vendors report thermal monitoring unavailable;
  GPU temperature, fan, battery, ECC, machine-check recovery, watchdog and
  system-wide emergency power-off are not implemented. There are no voltage,
  fan, clock, flash or thermal-control MSR writes. Existing platform firmware
  and hardware protections remain essential.

This is a research prototype, not a certified hardware safety system. The
software interlock can only handle the conditions it observes; it cannot
guarantee hardware will be protected from every fault. Do not disable built-in
thermal or electrical protections. Physical Intel monitoring is not validated
by a VM test; validate first on supported spare hardware using normal cooling.
