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
if [[ -n "${BEDROCK_BOOT_IMAGE:-}" ]]; then
    [[ -f "$BEDROCK_BOOT_IMAGE" ]] || { echo "Expected a regular boot image file" >&2; exit 2; }
    disk_args=(-drive "format=raw,snapshot=on,file=$BEDROCK_BOOT_IMAGE")
fi
if [[ -n "${BEDROCK_QWEN:-}" ]]; then
    [[ -r "$BEDROCK_QWEN" ]] || { echo "Cannot read model: $BEDROCK_QWEN" >&2; exit 1; }
    RAM="${RAM:-1536M}"
    case "${BEDROCK_MODEL_TRANSPORT:-fwcfg}" in
        fwcfg) model_args=(-fw_cfg "name=opt/bedrock/qwen,file=$BEDROCK_QWEN") ;;
        esp)
            bash scripts/build_usb.sh "$BEDROCK_QWEN"
            disk_args=(-drive "format=raw,snapshot=on,file=target/model-esp.img")
            ;;
        catalog)
            bash scripts/build_models_usb.sh "$BEDROCK_QWEN"
            disk_args=(-drive "format=raw,snapshot=on,file=target/bedrock-models-x86_64.img")
            ;;
        *) echo "BEDROCK_MODEL_TRANSPORT must be fwcfg, esp or catalog." >&2; exit 2 ;;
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
# No network device unless one is asked for, so every existing test sees the
# same machine it always has. BEDROCK_NIC=e1000 or virtio adds one.
net_args=(-net none)
case "${BEDROCK_NIC:-none}" in
    none) ;;
    e1000) net_args=(-netdev user,id=bedrocknet -device e1000,netdev=bedrocknet) ;;
    virtio) net_args=(-netdev user,id=bedrocknet -device virtio-net-pci,netdev=bedrocknet) ;;
    *) echo "BEDROCK_NIC must be none, e1000 or virtio." >&2; exit 2 ;;
esac
exec "${QEMU:-qemu-system-x86_64}" -machine q35 -m "${RAM:-256M}" \
    "${cpu_args[@]}" "${model_args[@]}" "${hardware_args[@]}" \
    "${firmware[@]}" "${disk_args[@]}" \
    "${terminal[@]}" "${net_args[@]}" -no-reboot
