#!/usr/bin/env bash
# Build and boot Bedrock in QEMU, with a private writable firmware variable store.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || { echo "Install Rust with rustup first." >&2; exit 1; }
command -v "${QEMU:-qemu-system-x86_64}" >/dev/null || { echo "Install qemu-system-x86." >&2; exit 1; }
cargo build --locked --release --target x86_64-unknown-uefi
mkdir -p target/esp/EFI/BOOT
cp target/x86_64-unknown-uefi/release/bedrock.efi target/esp/EFI/BOOT/BOOTX64.EFI

firmware=()
if [[ -n "${OVMF:-}" ]]; then
    [[ -r "$OVMF" ]] || { echo "Unreadable OVMF: $OVMF" >&2; exit 1; }
    firmware=(-bios "$OVMF")
else
    code="${OVMF_CODE:-}"
    vars="${OVMF_VARS:-}"
    if [[ -z "$code" && -z "$vars" ]]; then
        for dir in /usr/share/OVMF /usr/share/edk2/ovmf /usr/share/edk2/x64 /usr/share/ovmf; do
            for suffix in _4M ""; do
                if [[ -r "$dir/OVMF_CODE${suffix}.fd" && -r "$dir/OVMF_VARS${suffix}.fd" ]]; then
                    code="$dir/OVMF_CODE${suffix}.fd"
                    vars="$dir/OVMF_VARS${suffix}.fd"
                    break 2
                fi
            done
        done
    fi
    if [[ -n "$code" && -n "$vars" && -r "$code" && -r "$vars" ]]; then
        cp "$vars" target/OVMF_VARS.fd
        firmware=(-drive "if=pflash,format=raw,readonly=on,file=$code"
                  -drive "if=pflash,format=raw,file=target/OVMF_VARS.fd")
    elif [[ -z "$code" && -z "$vars" && -r /usr/share/ovmf/OVMF.fd ]]; then
        firmware=(-bios /usr/share/ovmf/OVMF.fd)
    else
        echo "OVMF not found; set OVMF to a combined image or OVMF_CODE and OVMF_VARS to matching files." >&2
        exit 1
    fi
fi

case "${1:-}" in
    --headless) terminal=(-display none -serial stdio -monitor none) ;;
    --socket)
        port="${SERIAL_PORT:-4444}"
        if [[ ! "$port" =~ ^[0-9]{1,5}$ ]] || (( 10#$port < 1 || 10#$port > 65535 )); then
            echo "SERIAL_PORT must be 1..65535." >&2; exit 2
        fi
        terminal=(-display none -monitor none -serial "tcp:127.0.0.1:$port,server=on,wait=on")
        ;;
    "") terminal=(-nographic) ;;
    *) echo "Usage: $0 [--headless|--socket]" >&2; exit 2 ;;
esac

model_args=()
disk_args=(-drive format=raw,file=fat:rw:target/esp)
if [[ -n "${BEDROCK_QWEN:-}" ]]; then
    [[ -r "$BEDROCK_QWEN" ]] || { echo "Cannot read model: $BEDROCK_QWEN" >&2; exit 1; }
    RAM="${RAM:-1536M}"
    case "${BEDROCK_MODEL_TRANSPORT:-fwcfg}" in
        fwcfg) model_args=(-fw_cfg "name=opt/bedrock/qwen,file=$BEDROCK_QWEN") ;;
        esp)
            # A real GPT/FAT32 boot volume, not a host-side fw_cfg payload.
            for tool in sgdisk mkfs.fat mmd mcopy; do
                command -v "$tool" >/dev/null || { echo "Install gdisk, dosfstools and mtools." >&2; exit 1; }
            done
            image=target/model-esp.img
            rm -f "$image"
            truncate -s 768M "$image"
            sgdisk --new=1:2048:1502047 --typecode=1:ef00 --change-name=1:BEDROCK "$image"
            mkfs.fat -F 32 --offset=2048 -h 2048 "$image" 750000
            volume="$image@@1048576"
            mmd -i "$volume" ::/EFI ::/EFI/BOOT
            mcopy -i "$volume" target/esp/EFI/BOOT/BOOTX64.EFI ::/EFI/BOOT/BOOTX64.EFI
            mcopy -i "$volume" "$BEDROCK_QWEN" ::/EFI/BOOT/QWEN.BRQ
            disk_args=(-drive "format=raw,file=$image")
            ;;
        *) echo "BEDROCK_MODEL_TRANSPORT must be fwcfg or esp." >&2; exit 2 ;;
    esac
fi
# Use KVM if explicitly selected; otherwise a portable TCG default.
cpu_args=(-accel tcg -cpu max)
if [[ "${BEDROCK_ACCEL:-tcg}" == kvm ]]; then
    cpu_args=(-accel kvm -cpu host)
fi
hardware_args=()
case "${BEDROCK_VGA:-std}" in
    std|virtio|qxl|cirrus|vmware|none) hardware_args+=(-vga "${BEDROCK_VGA:-std}") ;;
    *) echo "Unsupported BEDROCK_VGA selection." >&2; exit 2 ;;
esac
if [[ "${BEDROCK_TEST_HARDWARE:-0}" == 1 ]]; then
    truncate -s 8M target/hardware-test-nvme.img
    hardware_args+=(-device qemu-xhci
        -drive if=none,format=raw,file=target/hardware-test-nvme.img,id=testnvme
        -device nvme,drive=testnvme,serial=BEDROCKTEST01)
fi
exec "${QEMU:-qemu-system-x86_64}" -machine q35 -m "${RAM:-256M}" \
    "${cpu_args[@]}" "${model_args[@]}" "${hardware_args[@]}" \
    "${firmware[@]}" "${disk_args[@]}" \
    "${terminal[@]}" -net none -no-reboot
