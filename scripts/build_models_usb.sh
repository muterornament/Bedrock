#!/usr/bin/env bash
# Build model-optional GPT/FAT32 media as a new regular file, never a device.
set -euo pipefail
# Resolve inputs before moving to the repository root.
models=()
for file in "$@"; do
    [[ -f "$file" ]] || { echo "Not a regular model file: $file" >&2; exit 2; }
    models+=("$(realpath -- "$file")")
done
cd "$(dirname "$0")/.."
for tool in cargo sgdisk mkfs.fat mmd mcopy; do
    command -v "$tool" >/dev/null || { echo "Missing $tool (Rust, gdisk, dosfstools, mtools)." >&2; exit 1; }
done
# Bound filenames, count, total size, FAT file size and collisions. Unsupported
# files can intentionally be included for detection but will never be executed.
mb="$(python3 - "${models[@]}" <<'PY'
import os, re, sys
from pathlib import Path
paths = [Path(v) for v in sys.argv[1:]]
if len(paths) > 24: raise SystemExit("At most 24 model files")
seen = set()
total = 0
for p in paths:
    n = p.name
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,62}",n):
        raise SystemExit("Unsafe filename: "+n)
    if n.lower() in seen: raise SystemExit("Duplicate filename: "+n)
    seen.add(n.lower())
    total += p.stat().st_size
if total > 1024*1024*1024: raise SystemExit("Maximum total input size is 1 GiB")
print(max(768,(total+1024*1024-1)//(1024*1024)+128))
PY
)"
cargo build --locked --release --target x86_64-unknown-uefi
mkdir -p target
image="$(mktemp target/model-catalog.XXXXXXXX.img)"
trap 'rm -f -- "$image"' EXIT
truncate -s "${mb}M" "$image"
# 1 MiB reserved at each end for GPT metadata and alignment.
blocks=$(( (mb-2)*1024 ))
end=$(( 2048 + blocks*2 - 1 ))
sgdisk --new=1:2048:"$end" --typecode=1:ef00 --change-name=1:BEDROCK "$image"
mkfs.fat -F 32 --offset=2048 -h 2048 "$image" "$blocks"
volume="$image@@1048576"
mmd -i "$volume" ::/EFI ::/EFI/BOOT ::/EFI/BOOT/MODELS
mcopy -i "$volume" target/x86_64-unknown-uefi/release/bedrock.efi ::/EFI/BOOT/BOOTX64.EFI
for model in "${models[@]}"; do
    mcopy -i "$volume" "$model" "::/EFI/BOOT/MODELS/$(basename -- "$model")"
done
sgdisk --verify "$image"
mv -fT -- "$image" target/bedrock-models-x86_64.img
trap - EXIT
echo "Created target/bedrock-models-x86_64.img with ${#models[@]} supplied models"
