#!/usr/bin/env bash
# Create a disposable regular-file GPT/FAT32 image. Never write a block device.
set -euo pipefail
cd "$(dirname "$0")/.."
model="${1:-target/qwen.brq}"
[[ -f "$model" ]] || { echo "Model not found: $model" >&2; exit 1; }
python3 - "$model" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
with p.open("rb") as f:
    if p.stat().st_size != 496088072 or f.read(8) != b"BRQ1\x00\x00\x00\x00":
        raise SystemExit("Invalid Qwen BRQ1 model format or size")
PY
for tool in cargo sgdisk mkfs.fat mmd mcopy; do
    command -v "$tool" >/dev/null || { echo "Missing $tool (install Rust, gdisk, dosfstools, mtools)." >&2; exit 1; }
done
cargo build --locked --release --target x86_64-unknown-uefi
mkdir -p target
# mktemp ensures the builder writes only a newly created ordinary file.
image="$(mktemp target/model-esp.XXXXXXXX.img)"
trap 'rm -f -- "$image"' EXIT
truncate -s 768M "$image"
sgdisk --new=1:2048:1502047 --typecode=1:ef00 --change-name=1:BEDROCK "$image"
mkfs.fat -F 32 --offset=2048 -h 2048 "$image" 750000
volume="$image@@1048576"
mmd -i "$volume" ::/EFI ::/EFI/BOOT
mcopy -i "$volume" target/x86_64-unknown-uefi/release/bedrock.efi ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$volume" "$model" ::/EFI/BOOT/QWEN.BRQ
sgdisk --verify "$image"
mv -fT -- "$image" target/model-esp.img
trap - EXIT
echo "USB image: target/model-esp.img (UEFI x86-64, model included)"
