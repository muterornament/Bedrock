#!/usr/bin/env bash
# Build and boot Bedrock in QEMU. Needs: rustup, qemu-system-x86, ovmf.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release
mkdir -p target/esp/EFI/BOOT
cp target/x86_64-unknown-uefi/release/bedrock.efi target/esp/EFI/BOOT/BOOTX64.EFI
OVMF="${OVMF:-/usr/share/ovmf/OVMF.fd}"
exec qemu-system-x86_64 -bios "$OVMF" -drive format=raw,file=fat:rw:target/esp -nographic -net none
