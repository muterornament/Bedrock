# Bedrock physical-hardware test (UEFI x86-64)

Use the `bedrock-qwen-bootable-usb` GitHub Actions artifact. Download and
extract the ZIP. It contains a **768 MiB raw GPT/FAT32 USB disk image**
with the Bedrock EFI executable and the Qwen2.5-0.5B-Instruct BRQ1 model,
the host tokenizer, licenses, and SHA256SUMS. This is an IMG, not a bootable
optical ISO. It is designed for direct removable-media boot; no OS installer.

1. Verify the downloaded image against SHA256SUMS. On Windows PowerShell:
   `Get-FileHash .\bedrock-qwen-x86_64.img -Algorithm SHA256`.
2. Use a blank/spare USB drive with at least 1 GiB available (2 GB or larger
   recommended). Back up everything on it. Writing the disk image erases it.
3. Open a raw-image USB writer such as Rufus (select the IMG and use DD/raw
   mode if prompted), or balenaEtcher. Select **the spare USB drive**, not
   your system drive. Flash the IMG, not the outer ZIP.
4. Reboot using the PC's one-time boot menu and choose the USB's UEFI entry.
   Disable Secure Boot only if the unsigned developer image is blocked.
   Keep your recovery key available if you use BitLocker/device encryption;
   changing firmware settings may require it. Restore your normal settings
   after testing. Do not change the system boot disk or flash the motherboard.
5. Bedrock uses GOP on supported linear framebuffers. The status screen can
   show BEDROCK, UEFI HANDOFF COMPLETE, and QWEN TEST 2+2=4 PASS if the
   actual boot-time inference produces the expected token and stop token.
   The model does not run in firmware; execution continues after
   ExitBootServices. A serial console can show more detailed diagnostics.

Requirements: x86-64 UEFI, ~2 GB RAM recommended, firmware-readable USB and
a supported linear RGB/BGR framebuffer for the display. Secure Boot signing
has not been implemented. Physical hardware remains unverified; CI tests
OVMF/QEMU only. A blank screen is not proof of boot failure (unsupported
framebuffer or firmware mappings are possible).

To ask arbitrary questions, the target currently needs a working 16550
COM1 (115200 8N1), connected to a companion machine via an appropriate
serial link. Use correct electrical levels and cables, never connect
RS-232 voltage directly to TTL pins. A USB serial dongle on the companion
does not substitute for a COM1 UART on the target. There is no native USB
keyboard, text tokenizer, network stack, or Wi-Fi driver in the kernel yet.
See API.md for the companion gateway. The boot panel is not an interactive UI.

## Build locally

On Linux/WSL in the repository, after installing Rust's UEFI target,
gdisk, dosfstools, mtools, Python and Qwen export dependencies:

```bash
python3 -m venv .venv
.venv/bin/pip install numpy tokenizers
.venv/bin/python scripts/prepare_qwen.py
bash scripts/build_usb.sh target/qwen.brq
```

The builder only creates a regular file in target/, never writes a physical
disk. The generated image is target/model-esp.img.
