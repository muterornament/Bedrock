# Bedrock

**Bare-metal AI server layer**, written in Rust. Bedrock aims to host model
inference directly on hardware, without Linux, Python, or an application runtime
inside the target machine.

Stage 0 was a UEFI hello-world. Stage 1 is a small, freestanding x86-64 inference
service: it leaves UEFI Boot Services, reports CPU and memory information, and
runs inference requests on the CPU through a polled serial transport.

## Documentation

A complete documentation website is in [`docs/index.html`](docs/index.html) — open it
in a browser, or publish the `docs/` directory with any static host. It covers the
architecture, every subsystem, the serial command reference, the wire protocol, the
HTTPS gateway, testing, and contribution.

The pages are generated from `docs/_tools/content.py`:

```sh
python3 docs/_tools/build_site.py     # rebuild the site
python3 docs/_tools/verify_site.py    # check links, anchors and structure
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the development environment, the coding
standards and the rules this codebase holds itself to.

## Bring your own model

Copy model files to `EFI/BOOT/MODELS/` on the writable boot volume. Bedrock
automatically discovers compatible BRM1 and BRQ1 files, reports unsupported
formats, and lets you choose a model with `models` and `use <id|filename>`.
No Qwen weights are embedded in the firmware; the pinned Qwen CI fixture is
optional. The model-optional USB builder and the fail-closed inference
interlock are documented in [MODELS.md](MODELS.md).

## Experimental Qwen chat/instruction inference

Bedrock also has a fixed-architecture native Qwen2.5-0.5B-Instruct transformer
path and a separate GitHub Actions job that downloads the original pinned
checkpoint, exports int8 weights, boots QEMU and requests a generated reply.
See [QWEN.md](QWEN.md) for installation, workflow, artifacts and limitations.

## Hardware discovery and firmware graphics

Bedrock inventories PCI devices using UEFI PCI I/O and probes the loaded GOP
graphics driver using pixel write/read/restore before exiting Boot Services.
NVIDIA, AMD, Intel and other adapters can be identified, but GOP does not
provide GPU compute. See [HARDWARE.md](HARDWARE.md) for supported discovery,
commands, the QEMU hardware test and the native compute roadmap.

## Physical boot media and secured API
The CI push job produces a tested raw USB disk image containing the EFI
executable and full Qwen model. See [BOOT_USB.md](BOOT_USB.md) for flashing,
requirements, and visible boot-time Qwen arithmetic self-test. Physical
hardware is not yet validated. A companion HTTPS gateway with optional
loopback-only mode, required mTLS for remote binding, model/task token scopes
and rootless sandbox workers is documented in [API.md](API.md). It is not a
native Bedrock network stack; guest inference is still bare-metal.

## Interrupts and fault recovery

After the boot-services handoff Bedrock installs its own descriptor tables: a
flat ring-0 GDT, a 64-bit TSS whose IST1 entry points at a dedicated 16 KiB
double-fault stack, and a 256-entry IDT whose first 33 gates cover the 32 CPU
exceptions and the timer. The 8259A pair is remapped to `0x20`/`0x28` and only
timer line IRQ0 is unmasked; the 8254 runs channel 0 at 100 Hz and its handler
advances the kernel tick counter. The stubs save XMM0-XMM15 and the firmware
target is built without a red zone, because the timer fires in the middle of
the inference kernels.

Faults a malformed request can cause (`#DE`, `#BP`, `#OF`, `#BR`, `#UD`) are
reported on serial and then resumed: the request that faulted is abandoned and
the service keeps answering. Every other fault, including `#DF`, `#GP` and
`#PF`, prints a register dump and halts, because continuing would run on state
the kernel can no longer trust.

```text
ticks
irq
fault divide|breakpoint|overflow|opcode|protection
```

`tests/interrupts_boot.py` boots the image and checks that the timer advances
while the kernel is idle, that each recoverable fault is reported and resumed,
and that `#GP` stops the machine.

## Memory

The kernel takes over every conventional region the firmware reported, above
the first megabyte. Frames are tracked by an intrusive free list: each free
frame's first eight bytes hold the address of the next free frame, so the
allocator needs no bitmap, no side table and no bootstrap allocation of its
own. `allocate` clears a frame before returning it, and `release` rejects an
address it could not have issued.

The heap needs one contiguous range, which a frame list cannot promise, so a
quarter of the largest conventional region is carved out up front (between
64 KiB and 1 MiB) and its remainder goes to the frame allocator instead. The
heap is a first-fit free list with a 16-byte header before every payload and
address-ordered insertion, so freeing merges neighbours. `alloc` is wired to it
through a `GlobalAlloc`, which is what makes `Vec` and `Box` available to the
kernel.

```text
frames
frames test
frames 8
heap
alloc 4096
```

`tests/memory_boot.py` boots the image and checks the same contracts the unit
tests check against synthetic buffers: frames are aligned, distinct, cleared
and inside the pool, the pool returns to full size after a self-test, the heap
accounts for every byte after real allocations, and an over-large request is
refused instead of halting.

Still outstanding: a scheduler.

## Paging and the kernel stack

The kernel builds and loads its own page tables: a flat identity map of the low
8 GiB using 2 MiB pages, then one 2 MiB region split down to 4 KiB pages so a
single page can be left absent. Identity mapping is deliberate — the image, the
heap, the frame pool, the model and the framebuffer all sit below 8 GiB, so
loading CR3 cannot invalidate a pointer the kernel already holds.

That one absent page is the guard under the kernel stack. The stack lives in a
static area with a whole page reserved below it, and because the guard is a
field of the same object, clearing its entry cannot unmap anything else. Once
the tables are loaded the kernel moves onto that stack and never returns to the
firmware one, carrying the remaining boot state in a structure left where it was
built.

Before CR3 is touched, the new tables are walked and checked: every address the
kernel needs must map to itself, and the guard must map to nothing. This runs
while the firmware tables are still active, so a mapping mistake is reported and
the old tables stay loaded — the kernel loses its own page tables rather than
the boot.

```text
paging
fault guard
```

`tests/paging_boot.py` boots the image and checks that CR3 really changed, that
the guard is absent while the stack above it is mapped, that the timer,
inference, allocation and fault recovery all still work on the new stack, and
that touching the guard raises a page fault naming the guard address.

## ACPI discovery

The kernel reads the ACPI root pointer address out of the UEFI configuration
table while Boot Services are still live, then walks the XSDT (or the RSDT on a
revision 0/1 machine) and validates every table it finds. The firmware is
trusted for that one address and for nothing else: each table's signature,
length and checksum are re-checked before any field inside it is believed, and a
zero length or an over-long entry is rejected instead of walking off the end.

Two tables are parsed. The MADT gives the local APIC base, the processor count
and enabled count, the I/O APICs and their interrupt source overrides — what a
scheduler and a device driver will need to program. The MCFG gives the PCIe
configuration window, which is how a NIC is found without going back through
firmware services.

```text
acpi
```

`tests/acpi_boot.py` boots the image and checks the root pointer really came
from the configuration table, that the walk finds the tables a q35 machine
publishes, that the MADT reports a local APIC at `0xfee00000` with at least one
processor and one I/O APIC, and that a second run of the same walk on the
kernel's own page tables and stack produces an identical report.

Still outstanding for Stage 3: the NIC driver and the TCP/IP transport.

### Device windows

Device registers must not be cached. A cached read returns stale status and a
cached write can be coalesced or dropped, so a NIC driven through cacheable
pages appears to hang rather than fail. The identity map is writable and
cacheable, which is right for RAM and wrong for a device, so the pages covering
each device window are adjusted in place: the entry keeps its identity address
and gains the write-through and cache-disable bits.

Windows are widened out to the enclosing 2 MiB page, so the caller must only
pass device memory and never RAM. Every window comes from the ACPI tables or
from the firmware graphics protocol — the local and I/O APICs, the PCIe
configuration window and the framebuffer — and CR3 is reloaded once afterwards
to drop the stale translations.

```text
mmio
```

`tests/mmio_boot.py` boots the image and checks that the windows really are
marked uncached in the live tables, that the local APIC window is among them,
that the pass did not disturb the stack guard, and that the timer, inference
and the heap still work afterwards.

## PCIe configuration space

Bedrock already listed devices through the firmware's PCI I/O protocol, but that
path disappears with Boot Services. This is the native one: the MCFG table gives
a memory-mapped configuration window, and every function on every bus has a
fixed offset inside it — one megabyte per bus, 32 KiB per device, 4 KiB per
function. Reading a vendor and device ID is a single 32-bit load from that
window.

An absent function answers with all ones rather than failing, so presence is
decided by the vendor ID (`0xffff` and `0x0000` both mean nothing here). That is
also why a wrong offset is so quiet: it returns `0xffff`, which looks exactly
like an empty bus. The scan therefore probes functions above zero only when the
device advertises them, and refuses to touch the window at all unless the page
tables say it is mapped.

The register decoding — class code, header type, base address registers and the
capability-list pointer — is pure functions over a 32-bit word, so it is tested
on the host. Base address registers report only the programmed address: finding
the window size means writing all ones to a live device, which is not worth
doing until there is something to claim.

```text
pci
```

`tests/pci_boot.py` boots the image and checks that the window is mapped
uncached, that a host bridge answers at `00:00.0` with a real vendor ID, and
that a second scan from the prompt produces exactly the same device list.

Still outstanding for Stage 3: the NIC driver and the TCP/IP transport.

## Network controller

Finding a NIC is a class-code search: base class `0x02`, subclass `0x00` for
Ethernet. The first one the scan finds has its first base address register read
and its register window mapped uncached, which is the last thing that can be
done without writing to the device. Nothing here writes configuration space:
sizing a base address register means writing all ones to a live device, and that
is not worth doing until there is something to claim.

`scripts/run.sh` takes `BEDROCK_NIC=e1000` or `virtio` to add an emulated
adapter. The default is still `-net none`, so every other test boots exactly the
machine it always has.

```text
pci
```

`tests/nic_boot.py` boots twice: once with an e1000, where the kernel must find
it by class code, report a plausible vendor, map a non-zero register window
uncached, and read back the station address QEMU programs into it; and once
with no NIC at all, where the kernel must say `pci-network absent` rather than
inventing a device or faulting on a read of nothing.

Still outstanding for Stage 3: the driver itself and the TCP/IP transport.

### Reading the station address

The first thing the kernel reads out of a device is the one thing that needs no
writes: the status register and the receive-address pair, which an 8254x-family
controller fills from its EEPROM when it comes out of reset. That single read
proves three things at once — the base address register points at the device,
the window is mapped, and the register layout is the one expected. A wrong
window answers with all ones; the wrong register answers with something that is
not a station address.

The address is checked before it is believed: an unprogrammed controller reads
as zeros, a dead bus as ones, and a station address is always unicast.

Nothing here programs the device. Reset, the descriptor rings and the transmit
path all write to it, and a wrong write to a live controller hangs the machine
rather than faulting, so those come after this is known to work.

### Descriptor rings and reset

The controller reads and writes fixed 16-byte descriptors in a ring, and the
driver's only job is to move two indices: the device owns everything between
head and tail, the driver owns the rest. That arithmetic is where a ring driver
usually breaks — an off-by-one wraps a packet onto a descriptor still in flight
— so it lives in `src/net.rs` as plain data with no register access, and is
tested on the host. One slot is always left empty, which is what tells a full
ring from an empty one when both indices are equal.

The first write the kernel makes to a device is the reset, and it is guarded
twice. It only runs once the station address has been read back correctly, since
that is the only evidence the window really belongs to this device, and the poll
is bounded, so a controller that never finishes costs a message rather than the
machine. The controller reloads its address from the EEPROM during reset, so
reading it back afterwards is a direct check that the reset happened at all.

Still outstanding: programming the rings and the transmit path.

### Contiguous device memory

A NIC does not read its descriptor rings through the CPU's page tables — it
walks them by physical address. So the rings and their buffers have to be
contiguous in physical memory, and the frame allocator cannot promise that: it
hands out one 4 KiB frame at a time from a free list that fragments the moment
anything is released.

The device pool solves it by not fragmenting in the first place. A contiguous
region is carved at boot, after the heap, and handed out front to back by a bump
pointer. Everything taken from it lives as long as the kernel does, so there is
nothing to free, no free list, and no coalescing — a bump pointer is the right
allocator here rather than a compromise. Requests are refused, not truncated,
when the pool cannot meet them, and a refusal does not consume the space it
would have used.

```text
dma
```

The boot path takes two page-aligned blocks and checks they are distinct, which
is the property a device depends on: a ring base off by sixteen bytes is a
device reading a descriptor that straddles two of them.

### Transmit

Programming the ring is the first thing that writes to device memory rather
than reading it: a zeroed descriptor ring from the contiguous pool, the base and
length registers, the transmit control register, and then a doorbell write to
the tail. The driver then hands the controller one broadcast frame.

The frame goes nowhere in particular, and that is the point. A frame that was
delivered and a frame that was never queued are indistinguishable from the
serial log, so the check is not on the frame but on the controller: it sets the
done bit in the descriptor and advances the ring head only if it actually read
the memory the driver wrote. That is the one piece of evidence available without
a peer on the other end.

Every step is bounded. The poll gives up and says so rather than spinning, and
the whole sequence is skipped unless the controller was reset and its station
address read back first.

```text
pci
```

Still outstanding: the receive path and the TCP/IP transport.

### Receive, and the first round trip

The receive ring is programmed the same way as the transmit ring — a
contiguous descriptor array from the pool, one buffer per descriptor, base and
length registers, and a tail register pointing one past the last usable slot.

The interesting part is what it lets the kernel do. A transmitted frame that
goes nowhere is invisible, so transmit alone can only be checked against the
controller's own accounting. An ARP request is different: QEMU's user-mode
network answers one for its gateway at `10.0.2.2`, so sending a request and
receiving a reply exercises the whole path — both rings, both directions of DMA
and the framing — against a peer nobody here wrote.

Both directions of the ARP layout are pure functions over a byte slice, so
they are tested on the host: the request is laid out field by field, and the
parser rejects a frame that is short, is not ARP, is not Ethernet and IPv4, has
the wrong address lengths, or is a request rather than a reply.

```text
pci
```

### IPv4 and an echo

An ARP reply is answered by whatever hands frames over, so it would prove the
link and the rings but not much about the header. It is not working yet: see the
receive ring above. An ICMP echo is stricter: the peer
has to parse our IPv4 header, agree its checksum is right, notice the message is
addressed to it, and build a reply with a checksum of its own. It is the first
thing here that a foreign implementation has to agree with.

The internet checksum is the piece worth testing hardest, and it is tested
against published vectors rather than against itself — a checksum that is wrong
the same way in both directions passes a round trip and fails everywhere else.
The IPv4 header and the ICMP message each carry their own, so a flipped payload
byte breaks one and not the other, which is exactly the separation they exist to
provide.

The parser trusts nothing: a reply that is short, is not IPv4, has a header
too small for an address, is not ICMP, has a bad header checksum, has a bad
message checksum, or declares a length past the end of the frame is rejected.

### UDP

UDP's checksum is the part implementations get wrong. It covers not just the
datagram but a pseudo-header built from the IPv4 addresses, the protocol number
and the length — so it cannot be computed from the datagram alone, and one that
ignores the pseudo-header is self-consistent and rejected by every peer. The
test asserts exactly that: the same segment checksums differently when the
source address changes.

The datagram is then validated locally, by parsing back the exact bytes about to
leave with the same checks a receiver applies, and handed to the controller.
There is deliberately no reply to wait for: the peer is a name server that would
need an upstream this machine does not have, so a round trip here would be
testing QEMU's DNS proxy rather than the kernel.

### TCP

TCP is the first layer where a mistake is not a wrong checksum but a connection
that never opens, and two specific things cause that:

- **Sequence arithmetic wraps.** Sequence numbers are 32-bit and compare modulo
  2^32, so `a < b` is wrong across the wrap — `0xffff_fff0` comes before
  `0x0000_0010` in a live connection. Every comparison goes through `before`,
  which uses the RFC 1982 rule, and treats an exact half-space distance as
  ambiguous rather than guessing.
- **Transitions are conditional.** A SYN-ACK only completes the open if it
  acknowledges the exact sequence number the SYN consumed. A bare ACK in that
  state is not a slow handshake, it is a reset.

The module covers an active open, both halves of a close, the case where the
peer's FIN arrives before ours is acknowledged, and reset from any state. It
does not model simultaneous opens, retransmission or the TIME-WAIT timer, and
says so rather than pretending otherwise.

The header layout, the checksum and the state machine are all pure, so they are
tested on the host — and the same walk runs on every boot, driven by hand-built
segments, so the tests and the shipped code cannot drift apart.

```text
tcp
```

### The neighbour table

Without one, every exchange starts by asking the link who owns an address and
then throws the answer away. The table remembers it, which is what makes the
driver usable for more than one frame.

It is deliberately fixed-size and linear: eight entries, scanned in order. A hash
table would be faster and would need an allocator, a resize path and a worse
worst case — at eight entries a linear scan is a handful of comparisons.
Eviction is by age, so a table that fills up loses the entry least likely to be
needed, and a free slot is always used before anything is evicted. Looking an
entry up refreshes it, so an address in active use never expires.

```text
neighbours
```

### Frame classification

Everything below the protocol parsers assumed the frame was already the right
kind. Nothing said which kind it was: the ARP probe handed every received frame
to the ARP parser and the echo probe handed every frame to the ICMP parser, each
relying on the parser to reject what it did not expect. That works, but the
kernel had no idea what was arriving, and a frame that was neither was silently
dropped by two parsers in turn.

`src/ethernet.rs` answers the question once: it validates the header, extracts
the EtherType, and for IPv4 peeks at the protocol byte. A VLAN-tagged frame is
reported as tagged rather than mistaken for its contents, and an IPv4 frame too
short to hold a protocol byte is reported by its EtherType rather than guessed
at. Frames addressed to another station are counted and skipped — a real link
carries other hosts' traffic, so that is ordinary, not an error.

```text
packets
```

### Endpoints

Frames are classified, but nothing owns a port: a received UDP datagram is
counted and dropped, because there is no record of anyone waiting for it.
`src/sockets.rs` is that record — a fixed table of eight endpoints, each either
bound to a local port or connected to one peer.

The matching rule is the part worth being explicit about. A bound endpoint takes
traffic from any peer on its port; a connected one takes traffic only from the
peer it was connected to. **When both exist on the same port the specific one
wins** — otherwise a connected socket would keep receiving datagrams addressed
to somebody else, which is how a stack leaks one peer's data into another's
buffer. The test builds the bound endpoint first, so a scan that returned the
first match would hand the datagram to the wrong one and fail.

```text
sockets
```

The walk runs on every boot: bind, match any peer, narrow to one, match exactly,
refuse a stranger, close.

## Verifying without a compiler

`tests/check_references.py` runs before the build and does a name-resolution
pass over every source file: it checks that each `module::item` reference names
something that module actually defines, that every declared module has a file,
and that everything `main.rs` imports from the library is a module it declared.

It exists because two real compile errors in this repository were exactly that
shape — a module calling a helper that had moved in a refactor, and a constant
used but never defined — and both would have cost a full CI cycle to find. It
does not type-check anything, and it says so; it catches the class of mistake a
compiler reports first and a human reading a diff most often misses.

## Current capabilities

- x86-64 UEFI boot image, built with stable Rust and no Cargo dependencies.
- Memory-map discovery and checked parsing, with a retry for stale firmware
  map keys during ExitBootServices.
- Firmware-independent COM1 serial I/O and CPUID vendor discovery.
- Real signed int8 dense-network inference with two layers, ReLU and i64
  accumulators. Configurable network dimensions and weights; no hard-coded
  prediction lookup.
- Bounded BRP1 request protocol: inspect, infer, replace and reset a model.
  Invalid model uploads leave the active model unchanged.
- Standalone Python tools to export models and issue host-side requests.
- Host unit tests and a QEMU end-to-end boot/inference test.
- Kernel-owned GDT, TSS with a dedicated double-fault stack, IDT with 32
exception gates, remapped 8259A, 100 Hz 8254 tick counter, and fail-closed
fault recovery that resumes data-level faults and halts on the rest.
- Intrusive physical frame allocator over the firmware memory map, and a
first-fit kernel heap behind a `GlobalAlloc`.
- Kernel-owned 4-level page tables, an identity map of the low 8 GiB with a
guard page under a 32 KiB kernel stack, and a verified one-way switch onto it.
- ACPI discovery: RSDP through the UEFI configuration table, a validated
XSDT/RSDT walk, and MADT and MCFG parsers.
- Uncached mapping of device windows — APICs, the PCIe configuration window and
the framebuffer — with the translations flushed afterwards.
- Native PCIe configuration-space access through the MCFG window, with decoding
for class codes, header types and base address registers.
- Network-controller discovery by class code, with its register window mapped
uncached, and an opt-in emulated adapter in the QEMU launcher.
- The 8254x register layout and station-address decoding, read out of a live
controller without writing to it.
- Descriptor rings and the legacy 16-byte descriptor format as host-tested data
structures, plus a guarded, bounded controller reset.
- A contiguous device pool carved at boot and handed out by a bump pointer, so
descriptor rings are guaranteed physically contiguous.
- A programmed transmit ring and a bounded, verifiable single-frame transmit,
confirmed by the controller's done bit and ring head.
- A programmed receive ring that does not yet receive. The controller accepts its
descriptors and the transmit path is confirmed by the ring head, but no frame has
ever arrived: with the PHY put into loopback, so the controller feeds its own
transmission back into its own receiver, nothing comes back either. The receive
path is the part that is wrong, and the ARP round trip it was meant to prove has
not been observed.
- IPv4 header construction and the internet checksum, with an ICMP echo round
trip that a foreign IP stack has to answer correctly.
- UDP datagrams with the pseudo-header checksum, validated locally against the
same checks a receiver applies.
- A TCP segment encoder and connection state machine with wrap-safe sequence
arithmetic, exercised on every boot.
- A fixed-size neighbour table mapping IPv4 addresses to hardware addresses,
with age-based eviction and expiry.
- Ethernet frame classification, so each protocol parser only sees frames of its
own kind, with per-kind counters.
- A fixed endpoint table with the bound-versus-connected matching rule, so a
received datagram can be attributed to the socket that is waiting for it.

**Scope:** This is a development milestone, not yet an installable production OS
or a general-purpose LLM hosting platform. The active model is RAM-only, the service is
single-core and single-request-at-a-time, and there is no guest network stack,
filesystem, scheduler, authentication, GPU runtime or
guest LLM tokenizer (the experimental Qwen path tokenizes on the host). The
kernel installs its own page tables and runs on its own stack, but its heap is
fixed at 1 MiB and it has no scheduler. The supported development target is
QEMU with an emulated 16550 COM1 UART; real hardware is not yet validated.

## Build and run (Linux / WSL)

Install stable Rust via rustup, QEMU and OVMF. For Debian/Ubuntu:

```bash
sudo apt install qemu-system-x86 ovmf python3
rustup target add x86_64-unknown-uefi
bash scripts/run.sh
```

The script builds the EFI executable and places it at
`target/esp/EFI/BOOT/BOOTX64.EFI`. It auto-detects common OVMF layouts. Use
`OVMF=/path/to/OVMF.fd` for a combined firmware image, or set both
`OVMF_CODE` and `OVMF_VARS` to matching split images. Exit the default QEMU
terminal using Ctrl+A then X. No guest networking is enabled.

In the Bedrock prompt (input is not echoed), type:

```text
info
model
infer 0 0
infer 0 1
infer 1 0
infer 1 1
```

The default two-input XOR demonstration returns classes 0, 1, 1, 0 and
raw scores. These are actual calculated outputs, not probabilities.
It is a hand-constructed verification model, not a trained production model.

### Programmatic inference

In one terminal:

```bash
bash scripts/run.sh --socket
```

QEMU waits for a connection on its host-side loopback serial bridge
(default `127.0.0.1:4444`). From another terminal:

```bash
python3 scripts/client.py "info" "model" "infer 0 1"
```

For a different model, start a fresh QEMU instance (the client expects the
initial boot prompt), then:

```bash
python3 scripts/client.py --load models/threshold.json "model" "infer 5" "infer 20"
```

The threshold model returns class 0 for 5 and class 1 for 20.
Use `SERIAL_PORT=5555 bash scripts/run.sh --socket` and pass `--port 5555`
to the client to change the port. This is a local QEMU bridge to guest serial,
**not** native TCP/IP in Bedrock. It has no authentication. Do not expose it to
untrusted users or forward the port.

## Custom models

Create a JSON file in the shape of `models/xor.json` or
`models/threshold.json` containing already-quantized weights and biases.
Export a textual request or binary model:

```bash
python3 scripts/model.py models/threshold.json
python3 scripts/model.py models/threshold.json -o threshold.brm
```

Paste the generated `load ...` request in the serial terminal, then send
`infer` requests with the new input count. See [PROTOCOL.md](PROTOCOL.md)
for the binary format, constraints, and request/response contract.

## Verify

```bash
# On x86-64 Linux (substitute your local native Rust target elsewhere):
cargo test --locked --lib --target x86_64-unknown-linux-gnu
python3 -m unittest discover -s tests -p 'test_*.py'
python3 tests/smoke.py
```

The smoke test requires Rust's UEFI target, QEMU and OVMF. It boots the
actual EFI image, checks the boot-services exit marker, exercises all XOR
inputs, rejects invalid requests, loads a second network and checks its
calculated outputs.

## Project roadmap

| Milestone | Deliverable |
| --- | --- |
| Stage 0 | UEFI boot proof of concept (original baseline) |
| Stage 1 | Standalone CPU inference service through serial, validated model loading, runnable tools and verification |
| Stage 2 | Kernel-owned stack, page tables, GDT/IDT, page allocator, heap, timers, interrupt handling and fault recovery. GDT/IDT, TSS, timers, interrupts, fault recovery, the frame allocator, the heap, paging and the kernel stack are delivered; a scheduler remains |
| Stage 3 | PCI/ACPI enumeration, persistent model storage, NIC driver and native TCP/IP request transport. ACPI discovery, uncached device mapping, native PCIe configuration access, NIC discovery, station-address reading, descriptor rings, a bounded controller reset, a contiguous device pool, a verified transmit, a working receive path, frame classification, an endpoint table, ARP and ICMP round trips, UDP, a TCP state machine and a neighbour table are delivered; live TCP and storage remain |
| Stage 4 | Tensor runtime, SIMD dispatch, larger quantized model formats, tokenizer, model memory planning, performance tests |
| Stage 5 | Multi-core scheduling, batching, resource limits, monitoring, access controls, and hardware validation |

Each future milestone should ship with runnable tests and explicitly list the
hardware or model formats it supports. The goal is genuine native execution,
not a host-side simulator presented as a bare-metal server.
