# Bedrock hardware and acceleration support

Bedrock discovers PCI controllers from the firmware's EFI PCI I/O protocol,
including multiple PCI segments. It copies read-only configuration headers into
kernel-owned storage and frees the handle buffer before ExitBootServices.
The kernel exposes the saved snapshot through its serial shell.

## Hardware commands

| Command | Meaning |
| --- | --- |
| `hardware` | PCI device IDs, vendors, bus locations, classes, raw BAR registers |
| `gpu` | Display/3D and processing-accelerator devices, graphics/compute capability |
| `display` | Firmware GOP resolution, pixel format, stride, framebuffer and BLT probe |
| `cpu` | Hardware CPUID features (SSE2, SSE4, XSAVE, AVX, AVX2, AVX-512F) |
| `backend` / `backend cpu` | Report the actual CPU inference backend |
| `backend gpu` | Reject unavailable GPU compute rather than silently fall back |

The inventory identifies NVIDIA, AMD, Intel, VirtIO, QEMU, VMware, Qualcomm,
Arm, Apple, Microsoft and other PCI vendor IDs. Device classes include VGA,
3D/display accelerators, NVMe, AHCI, IDE, Ethernet, USB host controllers,
audio and PCI bridges. Identification is not equivalent to native driver
support. A bounded 128-device snapshot is retained; the total firmware handle
count and read-error count remain visible.

## Firmware graphics driver

Before leaving firmware, the kernel locates the Graphics Output Protocol
(GOP) on the console handle or another initialized display. It queries the
mode and uses the actual loaded firmware driver's BLT functions to read a
pixel, draw a different color, read it back and restore the original pixel.
The result is retained as `blt-probe=passed` or an explicit error status.
No GPU option ROM is updated, flashed or replaced. Bedrock uses the
driver already supplied by the platform/vendor firmware.

UEFI GOP provides display modes and pixel blitting, not shader programs,
tensor execution, CUDA, HIP/ROCm, or Level Zero. Even where a vendor GOP
driver works perfectly, that does not imply a GPU compute driver exists.
Firmware BLT may itself be implemented in software, so a passing BLT probe
does not prove GPU hardware acceleration. The CPU runs the transformer;
Bedrock never pretends that the firmware graphics path is an inference engine.

All firmware calls stop at ExitBootServices. We retain only data snapshots
after the handoff. PCI BARs are not sized by configuration writes; no MMIO,
DMA or bus-mastering is enabled on the enumerated devices.

## Native GPU compute requirements

Real GPU inference needs hardware-generation-specific kernel drivers and a
device-memory/command submission runtime. Planned work:

1. Own kernel page tables, physical page allocation, interrupt handling,
   PCI resource ownership, MMIO mapping and DMA/IOMMU isolation.
2. Define a tested quantized matrix-vector backend contract with explicit
   CPU fallback or failure policy, device buffer management, fencing, and
   numerical parity tests.
3. Implement a documented hardware target first, with real command submission,
   then separate NVIDIA, AMD and Intel GPU backends for specific supported
   generations. Respect the required GPU firmware and redistribution licenses.
4. Validate actual GPU execution, correctness against the CPU result,
   device utilization and speed on attached physical GPUs before claiming
   GPU inference support.

There is no vendor-neutral firmware GPU compute protocol that permits using
the default GOP driver for this purpose. GPU compute is **not yet implemented**.

## Test in QEMU

```bash
python3 tests/hardware_boot.py
```

The test starts separate guests with standard VGA and VirtIO graphics, plus
an NVMe controller and xHCI USB controller. It requires PCI enumeration,
GOP pixel read/write/restore where supported, explicit rejection of GPU
compute selection, and successful CPU inference. The workflow uploads
`bedrock-hardware-results` as JSON. Virtual adapters are not physical
NVIDIA/AMD/Intel GPUs; the vendor identification paths for those IDs are
covered by Rust unit tests, not hardware passthrough.

For manual testing, choose the virtual display with
`BEDROCK_VGA=virtio bash scripts/run.sh`. To attach additional test-only
storage and USB devices use `BEDROCK_TEST_HARDWARE=1`.

## Native firmware model storage

A BRQ1 Qwen model can be stored beside the EFI executable as
`/EFI/BOOT/QWEN.BRQ` on the same FAT EFI boot volume. Bedrock opens the
loaded image's device through EFI Simple File System, uses the firmware's
existing storage driver to read the pinned-format model into loader-owned
RAM, validates the fixed size/header, closes the file handles, then exits
Boot Services and performs real inference. QEMU's fw_cfg DMA is optional
and only probed for recognized QEMU/KVM hypervisors.

The ESP is read-only from Bedrock's perspective. It never formats, partitions,
or flashes physical storage. This path removes QEMU-specific model injection
for machines with a compatible x86-64 UEFI implementation and COM1-compatible
serial console. Native physical hardware still requires validation.

CI creates a disposable GPT/FAT32 image, copies the EFI binary and model
onto it, boots from it, and verifies inference with no fw_cfg model payload.
A successful boot logs `source=uefi-filesystem`.
