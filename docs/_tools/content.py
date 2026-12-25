"""Page content for the Bedrock documentation site.

Each value is an HTML fragment for the <article>.  The generator wraps it in
the shared shell (header, sidebar, table of contents, search index).

Facts in this file are drawn from the repository itself: Cargo.toml, src/*.rs,
tests/*.py, .github/workflows/ci.yml and the existing markdown documents.
"""

SITE = {
    "name": "Bedrock",
    "tagline": "Bare-metal AI server layer in Rust",
    "repo": "https://github.com/muterornament/Bedrock",
}

NAV = [
    (
        "Overview",
        [
            ("index.html", "Introduction"),
            ("architecture.html", "Architecture"),
        ],
    ),
    (
        "Getting started",
        [
            ("getting-started.html", "Build and run"),
            ("commands.html", "Serial commands"),
            ("protocol.html", "Wire protocol"),
        ],
    ),
    (
        "Subsystems",
        [
            ("memory.html", "Memory and paging"),
            ("interrupts.html", "Interrupts and faults"),
            ("networking.html", "Networking"),
            ("models.html", "Models"),
            ("hardware.html", "Hardware and graphics"),
        ],
    ),
    (
        "Reference",
        [
            ("api.html", "HTTPS gateway API"),
            ("testing.html", "Testing and CI"),
            ("security.html", "Security and limits"),
            ("glossary.html", "Glossary"),
        ],
    ),
    (
        "Project",
        [
            ("contributing.html", "Contributing"),
            ("maintenance.html", "Documentation maintenance"),
        ],
    ),
]

PAGES = {}

# ---------------------------------------------------------------------------
# index.html
# ---------------------------------------------------------------------------
PAGES["index.html"] = """
<section class="hero">
  <p class="eyebrow">UEFI x86-64 · Rust · no_std</p>
  <h1>Run a language model on the metal, with no operating system underneath.</h1>
  <p class="lede">
    Bedrock is a <strong>bare-metal AI server layer</strong>: a freestanding Rust kernel that
    leaves UEFI Boot Services, owns its own memory, page tables, interrupts and device
    drivers, and answers inference requests over a serial console. There is no Linux, no
    Python and no application runtime inside the machine.
  </p>
  <div class="hero-actions">
    <a class="btn btn-primary" href="getting-started.html">Get started</a>
    <a class="btn" href="architecture.html">Read the architecture</a>
    <a class="btn btn-ghost" href="https://github.com/muterornament/Bedrock" rel="noopener">View on GitHub</a>
  </div>
</section>

<div class="stat-row">
  <div class="stat"><div class="stat-num">38</div><div class="stat-label">Rust source files</div></div>
  <div class="stat"><div class="stat-num">11,627</div><div class="stat-label">lines of kernel code</div></div>
  <div class="stat"><div class="stat-num">0</div><div class="stat-label">crate dependencies</div></div>
  <div class="stat"><div class="stat-num">177</div><div class="stat-label">host unit tests</div></div>
  <div class="stat"><div class="stat-num">18</div><div class="stat-label">boot test scripts</div></div>
</div>

<h2 id="what-it-is">What Bedrock is</h2>

<p>
  Bedrock boots from a UEFI firmware, exits Boot Services, and then does everything a small
  operating system would do: it installs its own GDT, IDT, page tables and timer, allocates
  physical frames and heap memory, enumerates PCIe devices through the ACPI MCFG table,
  drives an Intel e1000 network controller through its own register-level code, and runs
  transformer inference on the CPU.
</p>

<p>
  It is a <em>server layer</em> rather than a general-purpose OS: there is one process, one
  request at a time, and no scheduler yet. That is deliberate — the project's goal is to
  shrink the distance between a model and the silicon to as little as possible, and to make
  every byte of that path visible and testable.
</p>

<h2 id="why-it-exists">Why it exists</h2>

<p>
  A conventional inference stack puts a model behind a browser, an HTTP framework, a Python
  runtime, a BLAS library, a Linux kernel, a bootloader and firmware. Each layer is
  individually reasonable; together they are a large surface that can fail, be patched, or
  be misconfigured in ways that have nothing to do with the model.
</p>

<p>
  Bedrock asks a narrower question: <strong>what is the smallest amount of software that can
  load weights, evaluate a transformer, and return a token?</strong> The answer here is a
  single UEFI executable with no dynamic dependencies, and a serial line.
</p>

<h2 id="features">Main features</h2>

<div class="card-grid">
  <div class="card">
    <h3>Freestanding kernel</h3>
    <p>Leaves UEFI Boot Services and runs on its own GDT, IDT, page tables and timer. No
    dynamic linker, no libc, no allocator from the host.</p>
  </div>
  <div class="card">
    <h3>Its own memory system</h3>
    <p>An intrusive free-list frame allocator, a first-fit kernel heap wired to
    <code>GlobalAlloc</code>, and a bump allocator for contiguous device DMA memory.</p>
  </div>
  <div class="card">
    <h3>Interrupts and fault recovery</h3>
    <p>A remapped 8259A PIC, a 100 Hz 8254 timer, and an exception dispatcher that resumes
    after faults a bad request can cause and halts on everything else.</p>
  </div>
  <div class="card">
    <h3>Native PCIe and ACPI</h3>
    <p>Walks the XSDT and MCFG, validates every table by signature, length and checksum, and
    reads PCI configuration space through the memory-mapped ECAM window.</p>
  </div>
  <div class="card">
    <h3>An e1000 network driver</h3>
    <p>Descriptor rings, a guarded controller reset, transmit and receive paths, ARP, IPv4,
    ICMP echo, UDP and a TCP state machine — all written from the datasheet.</p>
  </div>
  <div class="card">
    <h3>A native transformer</h3>
    <p>RMSNorm, grouped-query attention, rotary embeddings, a KV cache, SiLU gated FFN and a
    tied output head for the Qwen2.5-0.5B-Instruct architecture.</p>
  </div>
</div>

<h2 id="architecture-at-a-glance">Architecture at a glance</h2>

<p>
  The kernel is layered bottom-up. Click a layer to see what it does. Each layer only knows
  about the one below it.
</p>

<div class="diagram" id="arch-diagram">
  <div class="diagram-stack">
    <button class="dnode dnode-accent" data-detail="brp1" type="button">
      <span class="dnode-title">BRP1 serial service</span>
      <span class="dnode-sub">text commands in, one OK/ERR line out</span>
    </button>
    <button class="dnode" data-detail="models" type="button">
      <span class="dnode-title">Model runtime</span>
      <span class="dnode-sub">BRM1 classifier · BRQ1 Qwen transformer</span>
    </button>
    <button class="dnode" data-detail="net" type="button">
      <span class="dnode-title">Network stack</span>
      <span class="dnode-sub">ARP · IPv4 · ICMP · UDP · TCP · sockets</span>
    </button>
    <button class="dnode" data-detail="devices" type="button">
      <span class="dnode-title">Devices</span>
      <span class="dnode-sub">PCIe ECAM · e1000 · ACPI · uncached MMIO</span>
    </button>
    <button class="dnode" data-detail="kernel" type="button">
      <span class="dnode-title">Kernel core</span>
      <span class="dnode-sub">GDT/IDT · timer · faults · frames · heap · paging</span>
    </button>
    <button class="dnode dnode-muted" data-detail="firmware" type="button">
      <span class="dnode-title">UEFI firmware</span>
      <span class="dnode-sub">loads BOOTX64.EFI, then is left behind</span>
    </button>
  </div>
  <div class="diagram-detail" id="arch-detail" aria-live="polite">
    <p class="diagram-hint">Select a layer to see what it owns.</p>
  </div>

  <div hidden>
    <div data-for="brp1">
      <h4>BRP1 serial service</h4>
      <p>One line of ASCII in, one <code>OK</code> or <code>ERR</code> line out. The
      command loop in <code>main.rs</code> parses the line, checks the safety interlock,
      dispatches to a subsystem, and formats the reply.</p>
      <p>No authentication, no encryption. This is the only interface the kernel has.</p>
    </div>
    <div data-for="models">
      <h4>Model runtime</h4>
      <p>The built-in <code>BRM1</code> classifier (a tiny dense network) and the
      <code>BRQ1</code> Qwen2.5-0.5B transformer path. Weights arrive over QEMU
      <code>fw_cfg</code> DMA or from the boot volume catalog.</p>
    </div>
    <div data-for="net">
      <h4>Network stack</h4>
      <p>Ethernet frame classification, ARP with a neighbour table, IPv4 with checksums and
      ICMP echo, UDP with a pseudo-header checksum, a TCP state machine, and an endpoint
      table that matches a datagram to a socket.</p>
    </div>
    <div data-for="devices">
      <h4>Devices</h4>
      <p>PCIe configuration space read through the ACPI MCFG window, the e1000 register
      driver with its descriptor rings, ACPI table parsing, and uncached page-table entries
      for every device window.</p>
    </div>
    <div data-for="kernel">
      <h4>Kernel core</h4>
      <p>The GDT, IDT, TSS and exception dispatcher; the 8259A PIC and 8254 timer; the frame
      allocator, the heap, the DMA pool; and the page tables with the guard page under the
      256 KiB kernel stack.</p>
    </div>
    <div data-for="firmware">
      <h4>UEFI firmware</h4>
      <p>Loads <code>BOOTX64.EFI</code>, provides the memory map, the PCI inventory and the
      GOP framebuffer, and is then left behind by <code>ExitBootServices</code>.</p>
    </div>
  </div>
</div>

<h2 id="quick-start">Quick start</h2>

<p>You need a Rust toolchain, QEMU and OVMF firmware. Nothing else — the crate has no dependencies.</p>

<pre><code class="language-sh"># 1. install the target and the emulator
rustup target add x86_64-unknown-uefi
# Debian/Ubuntu: sudo apt install qemu-system-x86 ovmf mtools dosfstools

# 2. build and boot, with a serial console
bash scripts/run.sh

# 3. in the QEMU window, type at the bedrock&gt; prompt
infer -128 127
</code></pre>

<p>
  The full walkthrough, including the boot USB image and the model catalog, is in
  <a href="getting-started.html">Build and run</a>.
</p>

<h2 id="usage-examples">Usage examples</h2>

<p>Everything the kernel can do is reachable from one line-based serial protocol.</p>

<pre><code class="language-text">bedrock&gt; info
OK cpu=GenuineIntel uefi-memory-bytes=214921216 regions=10

bedrock&gt; infer -128 127
OK class=1 scores=1,2

bedrock&gt; pci
OK pci-device address=00:02.0 vendor=0x8086 device=0x100e class=02/00 interface=00

bedrock&gt; frames
OK frames total=52471 used=11 free=52460 total_bytes=214921216 free_bytes=214876160
</code></pre>

<h2 id="technology-stack">Technology stack</h2>

<table>
  <thead><tr><th>Concern</th><th>Choice</th><th>Why</th></tr></thead>
  <tbody>
    <tr><td>Language</td><td>Rust 2021, <code>#![no_std]</code></td><td>No runtime, no libc, no dependencies.</td></tr>
    <tr><td>Target</td><td><code>x86_64-unknown-uefi</code></td><td>A PE/COFF executable the firmware can load directly.</td></tr>
    <tr><td>Firmware</td><td>UEFI 2.x</td><td>Gives a framebuffer, a memory map and ACPI tables before handoff.</td></tr>
    <tr><td>Emulator</td><td>QEMU q35 + OVMF</td><td>The only machine the tests boot; real hardware is untested.</td></tr>
    <tr><td>Transport</td><td>COM1 serial, 115200 8N1</td><td>Works on every x86 machine without a driver.</td></tr>
    <tr><td>Host tooling</td><td>Python 3, standard library only</td><td>Test harnesses, the gateway and the model converter.</td></tr>
  </tbody>
</table>

<h2 id="documentation-map">Where to read next</h2>

<div class="card-grid">
  <a class="card card-link" href="getting-started.html">
    <h3>Build and run</h3>
    <p>Toolchain, QEMU, the boot image and the model catalog.</p>
  </a>
  <a class="card card-link" href="architecture.html">
    <h3>Architecture</h3>
    <p>Boot sequence, module map and how a request flows through the kernel.</p>
  </a>
  <a class="card card-link" href="memory.html">
    <h3>Memory and paging</h3>
    <p>Frame allocator, heap, identity map, guard page and the kernel stack.</p>
  </a>
  <a class="card card-link" href="networking.html">
    <h3>Networking</h3>
    <p>The e1000 driver, ARP, IPv4, ICMP, UDP and the TCP state machine.</p>
  </a>
  <a class="card card-link" href="testing.html">
    <h3>Testing and CI</h3>
    <p>177 host unit tests, 18 boot scripts and the three GitHub Actions jobs.</p>
  </a>
  <a class="card card-link" href="contributing.html">
    <h3>Contributing</h3>
    <p>Environment, conventions, and the rules this codebase holds itself to.</p>
  </a>
</div>

<h2 id="contributing">Contributing</h2>

<p>
  Contributions are welcome. Read <a href="contributing.html">Contributing</a> first: it
  explains the one rule that matters most here — <strong>nothing is claimed until it has
  been observed</strong>. Every subsystem in this repository has either a host unit test, a
  boot test that runs in QEMU, or an explicit note saying it is not finished yet.
</p>
"""

# ---------------------------------------------------------------------------
# architecture.html
# ---------------------------------------------------------------------------
PAGES["architecture.html"] = """
<p class="lede">
  Bedrock is one UEFI executable. It boots in firmware, takes ownership of the machine, and
  then runs a single-threaded request loop. This page describes the boot sequence, the module
  map and how a request travels through the kernel.
</p>

<h2 id="boot-sequence">Boot sequence</h2>

<p>
  The order below is the order the kernel actually executes it in <code>src/main.rs</code>.
  Each step depends on the one before it, and most steps print an <code>OK</code> line so a
  boot transcript can be read as a checklist.
</p>

<ol class="steps">
  <li><strong>Firmware entry.</strong> UEFI loads <code>BOOTX64.EFI</code> from the ESP. The
  kernel starts as an ordinary UEFI application: firmware still owns the machine.</li>
  <li><strong>Inventory.</strong> Through the EFI PCI I/O protocol and the Graphics Output
  Protocol, Bedrock records every PCI function it can see and probes the framebuffer with a
  pixel write/read/restore test. This is the last chance to use firmware services.</li>
  <li><strong>ACPI root pointer.</strong> The RSDP address is read out of the UEFI
  configuration table while it is still available.</li>
  <li><strong>Exit Boot Services.</strong> From here on the kernel cannot call firmware. It
  must own the GDT, the IDT, the page tables and every device it touches.</li>
  <li><strong>GDT and IDT.</strong> A flat ring-0 GDT with a 64-bit TSS whose IST1 entry points
  at a dedicated 16 KiB double-fault stack, and a 256-entry IDT covering the 32 CPU exceptions
  plus the timer.</li>
  <li><strong>PIC and PIT.</strong> The 8259A pair is remapped to <code>0x20</code>/<code>0x28</code>,
  only IRQ0 is unmasked, and the 8254 is programmed to 100 Hz.</li>
  <li><strong>Memory.</strong> Conventional regions above 1 MiB become frames; a contiguous
  quarter of the largest region becomes the heap; a block after that becomes the DMA pool.</li>
  <li><strong>Page tables.</strong> A flat identity map of the low 8 GiB using 2 MiB pages,
  with one region split to 4 KiB so a single guard page can be left absent.</li>
  <li><strong>ACPI tables.</strong> The XSDT (or RSDT) is walked, every table validated, and
  the MADT and MCFG parsed.</li>
  <li><strong>Device windows.</strong> The pages covering APICs, the PCIe configuration window
  and the framebuffer are marked uncached in the live page tables.</li>
  <li><strong>PCIe.</strong> Configuration space is read natively through the ECAM window the
  MCFG describes, and a NIC is found by class code.</li>
  <li><strong>NIC bring-up.</strong> Station address read, guarded reset, descriptor rings
  programmed, a transmit verified.</li>
  <li><strong>Kernel stack.</strong> The kernel switches off the firmware stack onto its own
  256 KiB stack, carrying the remaining boot state in a structure left where it was built.</li>
  <li><strong>Service loop.</strong> The <code>bedrock&gt;</code> prompt. One command at a
  time, one response line, forever.</li>
</ol>

<h2 id="module-map">Module map</h2>

<p>
  <code>src/lib.rs</code> exposes 24 modules that are shared between the kernel binary and the
  host test build. Everything that is pure logic lives there so it can be tested on the host
  without an emulator.
</p>

<table>
  <thead><tr><th>Module</th><th>Responsibility</th><th>Lines</th></tr></thead>
  <tbody>
    <tr><td><code>main.rs</code></td><td>UEFI entry, boot orchestration, the command loop</td><td>1988</td></tr>
    <tr><td><code>tcp.rs</code></td><td>TCP header, checksum, state machine</td><td>713</td></tr>
    <tr><td><code>acpi.rs</code></td><td>RSDP, XSDT/RSDT, MADT, MCFG</td><td>641</td></tr>
    <tr><td><code>paging.rs</code></td><td>Page tables, identity map, translation, guard</td><td>583</td></tr>
    <tr><td><code>idt.rs</code></td><td>IDT, exception stubs, dispatcher, recovery</td><td>535</td></tr>
    <tr><td><code>heap.rs</code></td><td>First-fit kernel heap and <code>GlobalAlloc</code></td><td>532</td></tr>
    <tr><td><code>page.rs</code></td><td>Frames, regions, carving contiguous pools</td><td>516</td></tr>
    <tr><td><code>interrupts.rs</code></td><td>Exception table, tick arithmetic, PIT maths</td><td>509</td></tr>
    <tr><td><code>ipv4.rs</code></td><td>IPv4 header, checksums, ICMP echo</td><td>417</td></tr>
    <tr><td><code>e1000.rs</code></td><td>e1000 register map and station address</td><td>352</td></tr>
    <tr><td><code>sockets.rs</code></td><td>Endpoint table and datagram matching</td><td>343</td></tr>
    <tr><td><code>pci.rs</code></td><td>ECAM configuration-space access</td><td>330</td></tr>
    <tr><td><code>udp.rs</code></td><td>UDP header and pseudo-header checksum</td><td>318</td></tr>
    <tr><td><code>neighbour.rs</code></td><td>Fixed ARP cache with age eviction</td><td>313</td></tr>
    <tr><td><code>net.rs</code></td><td>Descriptor layout and ring arithmetic</td><td>308</td></tr>
    <tr><td><code>uefi.rs</code></td><td>Firmware services, memory map, config table</td><td>285</td></tr>
    <tr><td><code>dma.rs</code></td><td>Contiguous bump pool for device memory</td><td>240</td></tr>
    <tr><td><code>arp.rs</code></td><td>ARP request and reply layout</td><td>238</td></tr>
    <tr><td><code>ethernet.rs</code></td><td>Frame header, classification, counters</td><td>231</td></tr>
    <tr><td><code>hardware.rs</code></td><td>PCI inventory and vendor/class names</td><td>190</td></tr>
    <tr><td><code>firmware_model.rs</code></td><td>Model discovery from the boot volume</td><td>176</td></tr>
    <tr><td><code>model.rs</code></td><td>BRM1 classifier format and evaluation</td><td>163</td></tr>
    <tr><td><code>firmware_hw.rs</code></td><td>GOP graphics probing</td><td>153</td></tr>
    <tr><td><code>memory.rs</code></td><td>UEFI memory-map regions</td><td>143</td></tr>
    <tr><td><code>frames.rs</code></td><td>Frame allocator facade and self-test</td><td>122</td></tr>
    <tr><td><code>catalog.rs</code></td><td>Model catalog and selection</td><td>113</td></tr>
    <tr><td><code>gdt.rs</code></td><td>GDT, TSS, far return to the kernel code segment</td><td>109</td></tr>
    <tr><td><code>protocol.rs</code></td><td>Command parsing and hex decoding</td><td>101</td></tr>
    <tr><td><code>pic.rs</code></td><td>8259A remap and masking</td><td>92</td></tr>
    <tr><td><code>fwcfg.rs</code></td><td>QEMU fw_cfg DMA weight transfer</td><td>84</td></tr>
    <tr><td><code>allocator.rs</code></td><td><code>GlobalAlloc</code> shim over the heap</td><td>83</td></tr>
    <tr><td><code>kstack.rs</code></td><td>Kernel stack area, guard, stack switch</td><td>81</td></tr>
    <tr><td><code>status_screen.rs</code></td><td>On-screen boot status panel</td><td>77</td></tr>
    <tr><td><code>serial.rs</code></td><td>COM1 output and formatting</td><td>69</td></tr>
    <tr><td><code>lib.rs</code></td><td>Module list shared with the host tests</td><td>55</td></tr>
    <tr><td><code>timer.rs</code></td><td>Tick counter and sleep</td><td>52</td></tr>
    <tr><td><code>safety.rs</code></td><td>Fail-closed inference interlock</td><td>31</td></tr>
    <tr><td><code>qwen.rs</code></td><td>Qwen2.5-0.5B transformer</td><td>341</td></tr>
  </tbody>
</table>

<h2 id="request-flow">How a request flows</h2>

<p>
  This is the path of a single <code>infer</code> command, from the serial port to a line of
  output. Everything happens on one core, with the timer interrupt arriving in the middle.
</p>

<div class="diagram" id="flow-diagram">
  <ol class="flow">
    <li><button class="fnode" data-detail="f1" type="button"><span>Serial RX</span></button></li>
    <li><button class="fnode" data-detail="f2" type="button"><span>Line buffer</span></button></li>
    <li><button class="fnode" data-detail="f3" type="button"><span>Command parse</span></button></li>
    <li><button class="fnode" data-detail="f4" type="button"><span>Safety interlock</span></button></li>
    <li><button class="fnode" data-detail="f5" type="button"><span>Model evaluate</span></button></li>
    <li><button class="fnode" data-detail="f6" type="button"><span>Format reply</span></button></li>
  </ol>
  <div class="diagram-detail" id="flow-detail" aria-live="polite">
    <p class="diagram-hint">Select a stage to see what happens there.</p>
  </div>

  <div hidden>
    <div data-for="f1">
      <h4>Serial RX</h4>
      <p>Polled reads of the COM1 data register at <code>0x3f8</code>. The timer interrupt
      can arrive between any two bytes.</p>
    </div>
    <div data-for="f2">
      <h4>Line buffer</h4>
      <p>Bytes accumulate until LF, CR or CRLF. A line longer than the maximum is discarded
      through the next terminator rather than truncated.</p>
    </div>
    <div data-for="f3">
      <h4>Command parse</h4>
      <p><code>protocol::parse</code> splits the line into words and hex-decodes where
      needed. An unknown command answers <code>ERR request unknown-command</code>.</p>
    </div>
    <div data-for="f4">
      <h4>Safety interlock</h4>
      <p>The fail-closed check runs before any inference. If the lock is engaged the request
      is refused with <code>ERR safety-locked</code> and nothing is evaluated.</p>
    </div>
    <div data-for="f5">
      <h4>Model evaluate</h4>
      <p>The classifier multiplies inputs through its layers; the transformer runs RMSNorm,
      attention, RoPE, a gated FFN and greedy selection over its KV cache.</p>
    </div>
    <div data-for="f6">
      <h4>Format reply</h4>
      <p>The result is written to the serial port as one line, then the prompt is printed
      again and the loop waits for the next command.</p>
    </div>
  </div>
</div>

<h2 id="design-decisions">Design decisions worth knowing</h2>

<div class="callout">
  <h3>Identity mapping, not a higher-half kernel</h3>
  <p>
    The image, the heap, the frame pool, the model and the framebuffer all sit below 8 GiB, so
    the kernel maps the low 8 GiB to itself with 2 MiB pages. Loading CR3 therefore cannot
    invalidate a pointer the kernel already holds — a whole class of bug disappears at the
    cost of 8 GiB of address space that a bare-metal appliance is not using anyway.
  </p>
</div>

<div class="callout">
  <h3>Device memory is uncached, RAM is cached</h3>
  <p>
    A cached read of a device register returns stale status, and a cached write can be
    coalesced or dropped. The pages covering each device window are adjusted in place to keep
    their identity address and gain the write-through and cache-disable bits. Windows are
    widened to the enclosing 2 MiB page, so the caller must only pass device memory.
  </p>
</div>

<div class="callout">
  <h3>Fail closed on faults</h3>
  <p>
    Faults a malformed request can cause — <code>#DE</code>, <code>#BP</code>, <code>#OF</code>,
    <code>#BR</code>, <code>#UD</code> — are reported and resumed: the request is abandoned and
    the service keeps answering. Every other fault, including <code>#DF</code>, <code>#GP</code>
    and <code>#PF</code>, prints a register dump and halts, because continuing would run on
    state the kernel can no longer trust.
  </p>
</div>

<div class="callout">
  <h3>No red zone</h3>
  <p>
    The firmware target is compiled with <code>-C no-redzone</code>. On the SysV ABI a leaf
    function may keep live data in the 128 bytes below RSP, which is exactly where the CPU
    writes an interrupt frame — and the timer fires in the middle of the inference kernels.
  </p>
</div>

<h2 id="what-is-not-there">What is not there yet</h2>

<ul>
  <li>No scheduler: one core, one request at a time, a busy poll loop.</li>
  <li>No native TLS, DNS, or HTTP: the transport is a serial line or a socket bridge.</li>
  <li>No persistent storage: model I/O uses QEMU's fw_cfg device or a firmware-readable volume.</li>
  <li>No GPU compute: GOP gives a framebuffer, not a compute queue.</li>
  <li>No retransmission or TIME-WAIT timer in TCP.</li>
  <li>Real hardware is untested; the only machine the tests boot is QEMU q35 with OVMF.</li>
</ul>
"""

# ---------------------------------------------------------------------------
# getting-started.html
# ---------------------------------------------------------------------------
PAGES["getting-started.html"] = """
<p class="lede">
  Bedrock builds with the stable Rust toolchain and boots under QEMU with OVMF. There is no
  package to install beyond those, because the crate has no dependencies.
</p>

<h2 id="requirements">Requirements</h2>

<table>
  <thead><tr><th>Tool</th><th>Used for</th><th>Install</th></tr></thead>
  <tbody>
    <tr><td>Rust (stable)</td><td>Building the kernel and running host tests</td><td><code>rustup</code></td></tr>
    <tr><td><code>x86_64-unknown-uefi</code> target</td><td>The firmware executable</td><td><code>rustup target add x86_64-unknown-uefi</code></td></tr>
    <tr><td>QEMU (<code>qemu-system-x86_64</code>)</td><td>The machine the tests boot</td><td><code>apt install qemu-system-x86</code></td></tr>
    <tr><td>OVMF firmware</td><td>UEFI on QEMU</td><td><code>apt install ovmf</code></td></tr>
    <tr><td>Python 3</td><td>Test harnesses, gateway, model converter</td><td>Usually present</td></tr>
  </tbody>
</table>

<h2 id="clone">Clone and build</h2>

<pre><code class="language-sh">git clone https://github.com/muterornament/Bedrock.git
cd Bedrock

# The repository pins the target in rust-toolchain.toml, so cargo
# builds for x86_64-unknown-uefi by default.
cargo build --release

# Host unit tests run against the same modules, compiled for the host.
cargo test --lib --target x86_64-unknown-linux-gnu
</code></pre>

<div class="callout">
  <h3>Why two targets?</h3>
  <p>
    The kernel is built for <code>x86_64-unknown-uefi</code>; the unit tests are built for the
    host. Both compile the same <code>src/lib.rs</code> modules. Pure logic — ring arithmetic,
    checksums, the TCP state machine, the heap — lives in the library so it can be tested
    without an emulator, and the same code is shipped in the firmware image.
  </p>
</div>

<h2 id="run-in-qemu">Run in QEMU</h2>

<pre><code class="language-sh">bash scripts/run.sh
</code></pre>

<p>
  <code>scripts/run.sh</code> builds the image, assembles a FAT ESP directory with the
  executable, and starts QEMU with a serial console attached to your terminal. When the boot
  finishes you get a <code>bedrock&gt;</code> prompt.
</p>

<h3>Useful environment variables</h3>

<table>
  <thead><tr><th>Variable</th><th>Effect</th></tr></thead>
  <tbody>
    <tr><td><code>BEDROCK_NIC=e1000</code></td><td>Adds an emulated Intel e1000 controller. The default is <code>-net none</code>.</td></tr>
    <tr><td><code>BEDROCK_NIC=virtio</code></td><td>Adds a virtio-net controller instead.</td></tr>
    <tr><td><code>RAM=1536M</code></td><td>Guest memory size. Larger is needed for the Qwen model.</td></tr>
    <tr><td><code>BEDROCK_ACCEL=kvm</code></td><td>Use hardware acceleration when available.</td></tr>
  </tbody>
</table>

<p>
  The default machine boots with no network device, so every test that does not ask for a NIC
  runs on exactly the same machine it always has.
</p>

<h2 id="first-commands">First commands</h2>

<pre><code class="language-text">bedrock&gt; info
OK cpu=GenuineIntel uefi-memory-bytes=214921216 regions=10

bedrock&gt; model
OK model=default inputs=2 hidden=2 outputs=2

bedrock&gt; infer -128 127
OK class=1 scores=1,2

bedrock&gt; frames
OK frames total=52471 used=11 free=52460 total_bytes=214921216 free_bytes=214876160
</code></pre>

<p>
  <code>infer</code> takes one decimal integer per input in the range &minus;128 to 127. The
  reply is the winning class and the raw output accumulators; the class is the lowest index
  with the maximum score.
</p>

<h2 id="models-on-a-usb">Put your own model on a USB volume</h2>

<p>
  Bedrock does not require a model to be embedded in the firmware. On a writable UEFI boot
  volume, place the executable and your model files in this layout:
</p>

<pre><code class="language-text">EFI/
  BOOT/
    BOOTX64.EFI
    MODELS/
      classifier.brm
      my-model.brq
      another-model.gguf
</code></pre>

<p>
  Bedrock discovers compatible <code>BRM1</code> and <code>BRQ1</code> files at boot, reports
  unsupported formats rather than ignoring them, and lets you pick one with
  <code>models</code> and <code>use &lt;id|filename&gt;</code>. No Qwen weights are embedded in
  the firmware; the pinned Qwen CI fixture is optional.
</p>

<pre><code class="language-sh"># For QEMU, put the files under the ESP directory:
mkdir -p target/esp/EFI/BOOT/MODELS
cp my-model.brq target/esp/EFI/BOOT/MODELS/
RAM=1536M bash scripts/run.sh --headless

# Or build a writable GPT/FAT32 disk image:
bash scripts/build_models_usb.sh
bash scripts/build_models_usb.sh /path/to/classifier.brm /path/to/model.brq
</code></pre>

<p>
  See <a href="models.html">Models</a> for the file formats and the fail-closed interlock.
</p>

<h2 id="boot-usb-image">Build a bootable USB image</h2>

<pre><code class="language-sh">bash scripts/build_usb.sh
</code></pre>

<p>
  This produces a raw GPT/FAT32 disk image containing the EFI executable. Write it to a spare
  USB drive with a raw-image writer (Rufus in DD mode, or balenaEtcher), verify the checksum
  first, and boot from the one-time boot menu. The image is an IMG, not a bootable optical
  ISO.
</p>

<div class="callout callout-warn">
  <h3>Before you flash</h3>
  <p>
    Writing the image erases the whole drive. Back it up. Select the spare USB drive, not your
    system disk. Disable Secure Boot only if the unsigned developer image is blocked, and
    restore your firmware settings afterwards.
  </p>
</div>

<h2 id="https-gateway">Optional: the HTTPS gateway</h2>

<p>
  The kernel speaks a serial protocol. If you want an HTTP client to talk to it, run the
  companion gateway on a <em>separate</em> machine that shares the serial line with QEMU.
  The gateway is Python, does the tokenizer work, and speaks TLS.
</p>

<pre><code class="language-sh">python3 scripts/gateway.py --help
</code></pre>

<p>
  Read <a href="api.html">HTTPS gateway API</a> before exposing it anywhere. The short
  version: it is a development server, not audited ingress, and the serial transport is
  unauthenticated.
</p>

<h2 id="troubleshooting">Troubleshooting</h2>

<table>
  <thead><tr><th>Symptom</th><th>Likely cause</th><th>Fix</th></tr></thead>
  <tbody>
    <tr>
      <td>No prompt, QEMU exits at once</td>
      <td>OVMF path is wrong</td>
      <td>Install <code>ovmf</code>; check the firmware path in <code>scripts/run.sh</code>.</td>
    </tr>
    <tr>
      <td>No serial output at all</td>
      <td>The ESP was not rebuilt</td>
      <td>Re-run <code>scripts/run.sh</code>; it rebuilds the ESP directory.</td>
    </tr>
    <tr>
      <td><code>ERR cpu-exception</code> then a halt</td>
      <td>A fault that implicates kernel state</td>
      <td>That is by design. The register dump names the vector and the RIP.</td>
    </tr>
    <tr>
      <td><code>ERR request unknown-command</code></td>
      <td>Typo in the command</td>
      <td><code>help</code> prints the list.</td>
    </tr>
    <tr>
      <td>Model not listed by <code>models</code></td>
      <td>Wrong directory or unsupported format</td>
      <td>Files must be under <code>EFI/BOOT/MODELS/</code>. Unsupported files are reported.</td>
    </tr>
    <tr>
      <td><code>ERR safety-locked</code></td>
      <td>The thermal or operator interlock tripped</td>
      <td><code>safety</code> shows the state; <code>safety stop</code> engages the lock deliberately.</td>
    </tr>
  </tbody>
</table>
"""

# ---------------------------------------------------------------------------
# commands.html
# ---------------------------------------------------------------------------
PAGES["commands.html"] = """
<p class="lede">
  Everything the kernel can do is one line of ASCII on COM1. This page is the complete
  reference: every command, what it does, and what it answers.
</p>

<h2 id="the-line-protocol">The line protocol</h2>

<p>
  Send one ASCII command ending in LF, CR or CRLF, then wait for the next
  <code>bedrock&gt;</code> prompt before sending another. Responses are one line beginning
  with <code>OK</code> or <code>ERR</code>. Empty lines produce only the prompt. The service
  does not echo request characters.
</p>

<p>
  The maximum request line is <code>5 + MAX_MODEL_BYTES * 2</code> bytes excluding the
  terminator, which is how a hex-encoded model of the maximum size fits. An overlong line is
  discarded through the next terminator rather than truncated.
</p>

<h2 id="diagnostics">Diagnostics</h2>

<table>
  <thead><tr><th>Command</th><th>What it reports</th></tr></thead>
  <tbody>
    <tr><td><code>help</code></td><td>The command list.</td></tr>
    <tr><td><code>info</code></td><td>CPU vendor, UEFI conventional memory bytes and region count.</td></tr>
    <tr><td><code>cpu</code></td><td>CPUID features: SSE2, SSE4, XSAVE, AVX, AVX2, AVX-512F.</td></tr>
    <tr><td><code>backend</code>, <code>backend cpu</code></td><td>The CPU inference backend actually in use.</td></tr>
    <tr><td><code>backend gpu</code></td><td>Refuses an unavailable GPU backend rather than silently falling back.</td></tr>
    <tr><td><code>hardware</code></td><td>Every PCI function: IDs, vendors, bus location, class, raw BARs.</td></tr>
    <tr><td><code>gpu</code></td><td>Display/3D and processing-accelerator devices only.</td></tr>
    <tr><td><code>display</code></td><td>GOP resolution, pixel format, stride, framebuffer and the BLT probe result.</td></tr>
  </tbody>
</table>

<h3>Example</h3>
<pre><code class="language-text">bedrock&gt; hardware
OK hardware pci=uefi-pci-io devices=6 handles=6 errors=0 display=uefi-gop accelerators=1
OK pci-device address=00:00.0 vendor=0x8086 device=0x29c0 class=06/00 interface=00 header=0
OK pci-device address=00:02.0 vendor=0x8086 device=0x100e class=02/00 interface=00 header=0
</code></pre>

<h2 id="models">Models and inference</h2>

<table>
  <thead><tr><th>Command</th><th>What it does</th></tr></thead>
  <tbody>
    <tr><td><code>models</code></td><td>Lists the discovered model catalog and marks the active entry.</td></tr>
    <tr><td><code>use &lt;id|filename&gt;</code></td><td>Selects a catalog entry by index or by file name.</td></tr>
    <tr><td><code>model</code></td><td>The active model's dimensions and size.</td></tr>
    <tr><td><code>infer &lt;i8...&gt;</code></td><td>Runs one classification. The input count must match the model.</td></tr>
    <tr><td><code>generate &lt;count&gt; &lt;token ids...&gt;</code></td><td>Runs the transformer path for <code>count</code> new tokens.</td></tr>
    <tr><td><code>load &lt;hex&gt;</code></td><td>Decodes hex, validates a complete BRM1 binary, then activates it.</td></tr>
    <tr><td><code>reset</code></td><td>Restores the built-in default model.</td></tr>
    <tr><td><code>safety</code></td><td>Reports the fail-closed interlock state.</td></tr>
    <tr><td><code>safety stop</code></td><td>Engages the operator stop. Inference is refused until reboot.</td></tr>
  </tbody>
</table>

<h3>Inference replies</h3>
<pre><code class="language-text">bedrock&gt; infer -128 127
OK class=1 scores=1,2

bedrock&gt; infer 1 2 3
ERR request input-count
</code></pre>

<p>
  A malformed or oversized request never changes the active model. Input values must be
  decimal integers from &minus;128 through 127.
</p>

<h2 id="memory">Memory</h2>

<table>
  <thead><tr><th>Command</th><th>What it does</th></tr></thead>
  <tbody>
    <tr><td><code>frames</code></td><td>Frame allocator totals: total, used, free, bytes.</td></tr>
    <tr><td><code>frames test</code></td><td>Allocates and releases four frames, checking alignment and zeroing.</td></tr>
    <tr><td><code>frames &lt;n&gt;</code></td><td>Self-test with <code>n</code> frames (bounded).</td></tr>
    <tr><td><code>heap</code></td><td>Heap size, allocated, available, peak and block count.</td></tr>
    <tr><td><code>alloc &lt;bytes&gt;</code></td><td>Allocates and frees a block of that size through <code>GlobalAlloc</code>.</td></tr>
    <tr><td><code>dma</code></td><td>The contiguous device pool: base, size, used, available, failures.</td></tr>
    <tr><td><code>paging</code></td><td>Page-table windows, identity bytes, guard address, CR3.</td></tr>
  </tbody>
</table>

<h2 id="interrupts-and-faults">Interrupts and faults</h2>

<table>
  <thead><tr><th>Command</th><th>What it does</th></tr></thead>
  <tbody>
    <tr><td><code>ticks</code></td><td>Current tick count, milliseconds, programmed rate and divisor.</td></tr>
    <tr><td><code>irq</code></td><td>Timer vector, PIC masks, whether a recovery point is armed.</td></tr>
    <tr><td><code>fault divide</code></td><td>Raises <code>#DE</code> — recovered, request abandoned.</td></tr>
    <tr><td><code>fault breakpoint</code></td><td>Raises <code>#BP</code> — recovered.</td></tr>
    <tr><td><code>fault overflow</code></td><td>Raises <code>#OF</code> — recovered.</td></tr>
    <tr><td><code>fault opcode</code></td><td>Raises <code>#UD</code> — recovered.</td></tr>
    <tr><td><code>fault protection</code></td><td>Raises <code>#GP</code> — <strong>halts</strong>, by design.</td></tr>
    <tr><td><code>fault guard</code></td><td>Touches the guard page — <code>#PF</code>, halts.</td></tr>
  </tbody>
</table>

<h3>What a recovered fault looks like</h3>
<pre><code class="language-text">bedrock&gt; fault divide
ERR cpu-exception vector=0 name=divide-error error=0x0 rip=0xe057b3d cs=0x8 rflags=0x10246 rsp=0xe244440
OK fault-recovered vector=0 name=divide-error action=resume saved-rsp=0xe244440 return=0xe05464f
OK fault-recovered action=request-abandoned
bedrock&gt;
</code></pre>

<p>
  The prompt returns and the service keeps answering. See
  <a href="interrupts.html">Interrupts and faults</a> for the mechanism.
</p>

<h2 id="devices">Devices and network</h2>

<table>
  <thead><tr><th>Command</th><th>What it does</th></tr></thead>
  <tbody>
    <tr><td><code>acpi</code></td><td>RSDP revision and root, every table signature and length, MADT and MCFG details.</td></tr>
    <tr><td><code>mmio</code></td><td>The device windows marked uncached, with base and size.</td></tr>
    <tr><td><code>pci</code></td><td>Native PCIe scan through the ECAM window.</td></tr>
    <tr><td><code>packets</code></td><td>Received frames by kind, with per-kind counters.</td></tr>
    <tr><td><code>sockets</code></td><td>The endpoint table: open, bound, connected, matches, misses.</td></tr>
    <tr><td><code>neighbours</code></td><td>The ARP cache: addresses, MACs, ages.</td></tr>
    <tr><td><code>tcp</code></td><td>Runs the TCP state-machine walk and prints each step.</td></tr>
  </tbody>
</table>

<h2 id="errors">Error replies</h2>

<table>
  <thead><tr><th>Reply</th><th>Meaning</th></tr></thead>
  <tbody>
    <tr><td><code>ERR request unknown-command</code></td><td>No such command.</td></tr>
    <tr><td><code>ERR request unknown-fault</code></td><td>No such fault kind.</td></tr>
    <tr><td><code>ERR request input-count</code></td><td>Wrong number of inputs for the active model.</td></tr>
    <tr><td><code>ERR request frame-count</code></td><td><code>frames &lt;n&gt;</code> outside the allowed range.</td></tr>
    <tr><td><code>ERR request line-too-long</code></td><td>The line exceeded the maximum and was discarded.</td></tr>
    <tr><td><code>ERR active-model-use-generate</code></td><td>The active model is a language model: use <code>generate</code>.</td></tr>
    <tr><td><code>ERR safety-locked</code></td><td>The interlock is engaged; inference is refused.</td></tr>
    <tr><td><code>ERR model-unavailable</code></td><td>The selected model could not be used (invalid or unsupported).</td></tr>
  </tbody>
</table>

<div class="callout">
  <h3>Reading a boot transcript</h3>
  <p>
    Every subsystem prints an <code>OK</code> line as it comes up, so a boot log reads as a
    checklist. A missing line is the first sign that something before it failed.
  </p>
</div>
"""

# ---------------------------------------------------------------------------
# protocol.html
# ---------------------------------------------------------------------------
PAGES["protocol.html"] = """
<p class="lede">
  BRP1 is the serial service protocol. BRM1 is the classifier model format. Both are line
  oriented and both are described completely here.
</p>

<h2 id="transport">Transport</h2>

<table>
  <tbody>
    <tr><th>Port</th><td>COM1 (I/O <code>0x3f8</code>)</td></tr>
    <tr><th>Settings</th><td>115200 baud, 8 data bits, no parity, 1 stop bit</td></tr>
    <tr><th>Mode</th><td>Polled — the kernel reads the data register directly</td></tr>
    <tr><th>Bridge</th><td>The QEMU socket bridge passes the byte stream through unchanged</td></tr>
  </tbody>
</table>

<h2 id="framing">Framing</h2>

<ol>
  <li>The server prints startup diagnostics and then the prompt <code>bedrock&gt;</code>.</li>
  <li>The client sends one ASCII command ending in LF, CR or CRLF.</li>
  <li>The client waits for the next prompt before sending another command.</li>
  <li>Responses are one line: <code>OK</code> or <code>ERR</code>, then details.</li>
  <li>Empty lines produce only the prompt.</li>
  <li>Request characters are not echoed.</li>
</ol>

<h3>Limits</h3>
<ul>
  <li>Maximum request line: <code>5 + MAX_MODEL_BYTES * 2</code> bytes, excluding the terminator.</li>
  <li>An overlong line is discarded through the next terminator; it is not truncated and acted on.</li>
  <li>One request is in flight at a time.</li>
</ul>

<h2 id="requests">Requests</h2>

<p>
  The command surface is documented in <a href="commands.html">Serial commands</a>. The two
  that carry data are worth showing in full.
</p>

<h3><code>infer</code> — one classification</h3>
<pre><code class="language-text">infer -128 127
</code></pre>
<p>
  One decimal integer per model input, each in the range &minus;128 to 127. The reply is
  <code>OK class=N scores=a,b,c</code> where the scores are the raw output accumulators and
  the class is the lowest index with the maximum score.
</p>

<h3><code>load</code> — replace the active model</h3>
<pre><code class="language-text">load 42524d3100010002...
</code></pre>
<p>
  The argument is the complete model binary, hex encoded. The kernel decodes it, validates the
  whole binary before trusting any of it, and only then activates it. A malformed or oversized
  request leaves the active model unchanged.
</p>

<h2 id="brm1">The BRM1 classifier format</h2>

<p>
  BRM1 is a tiny dense network described in a single binary. It is the format the built-in
  default model uses and the one <code>models/xor.json</code> is converted from.
</p>

<table>
  <thead><tr><th>Field</th><th>Meaning</th></tr></thead>
  <tbody>
    <tr><td>magic</td><td><code>BRM1</code></td></tr>
    <tr><td>inputs</td><td>Number of input values</td></tr>
    <tr><td>hidden</td><td>Hidden layer width</td></tr>
    <tr><td>outputs</td><td>Number of classes</td></tr>
    <tr><td>weights, biases</td><td>Hidden and output layers, stored in order</td></tr>
  </tbody>
</table>

<p>
  The default model is a 2&ndash;2&ndash;2 XOR classifier. Its weights are in
  <code>models/xor.json</code> and <code>scripts/model.py</code> converts that JSON into BRM1.
</p>

<pre><code class="language-json">{
  "inputs": 2,
  "hidden": { "weights": [[1, -1], [-1, 1]], "biases": [0, 0] },
  "output": { "weights": [[0, 0], [2, 2]], "biases": [1, 0] }
}
</code></pre>

<h2 id="brq1">The BRQ1 language-model format</h2>

<p>
  BRQ1 carries a Qwen2.5-0.5B-Instruct checkpoint converted to per-row symmetric int8. The
  converter is <code>scripts/prepare_qwen.py</code>; the consumer is <code>src/qwen.rs</code>.
  See <a href="models.html">Models</a>.
</p>

<h2 id="error-taxonomy">Error taxonomy</h2>

<table>
  <thead><tr><th>Class</th><th>Examples</th><th>Effect on state</th></tr></thead>
  <tbody>
    <tr>
      <td>Malformed request</td>
      <td><code>ERR request input-count</code>, <code>ERR request frame-count</code></td>
      <td>None — the active model is untouched.</td>
    </tr>
    <tr>
      <td>Refused by policy</td>
      <td><code>ERR safety-locked</code></td>
      <td>None — inference simply does not run.</td>
    </tr>
    <tr>
      <td>Model problem</td>
      <td><code>ERR model-unavailable state=invalid</code></td>
      <td>The previous model stays active.</td>
    </tr>
    <tr>
      <td>Recoverable fault</td>
      <td><code>OK fault-recovered action=request-abandoned</code></td>
      <td>The request is abandoned; the service continues.</td>
    </tr>
    <tr>
      <td>Fatal fault</td>
      <td><code>FATAL cpu-fault action=halt</code></td>
      <td>The machine stops with a register dump.</td>
    </tr>
  </tbody>
</table>

<div class="callout callout-warn">
  <h3>This protocol is not authenticated</h3>
  <p>
    BRP1 has no authentication, no encryption and no access control. Anyone who can write to
    the serial line or the QEMU socket can run every command. Do not expose it to a network.
    If you need a network-facing interface, put the gateway in front of it — see
    <a href="api.html">HTTPS gateway API</a>.
  </p>
</div>
"""

# ---------------------------------------------------------------------------
# memory.html
# ---------------------------------------------------------------------------
PAGES["memory.html"] = """
<p class="lede">
  Bedrock owns all of memory after ExitBootServices. This page describes the four
  allocators, the page tables, and the one unmapped page in the whole address space.
</p>

<h2 id="the-four-allocators">The four allocators</h2>

<table>
  <thead><tr><th>Allocator</th><th>Unit</th><th>Lifetime</th><th>Used for</th></tr></thead>
  <tbody>
    <tr><td><code>page::FrameAllocator</code></td><td>4 KiB frame</td><td>Freed and reused</td><td>Page tables, general memory</td></tr>
    <tr><td><code>heap::Heap</code></td><td>Variable block</td><td>Freed and reused</td><td><code>Vec</code>, <code>Box</code>, everything via <code>GlobalAlloc</code></td></tr>
    <tr><td><code>dma::Pool</code></td><td>Contiguous block</td><td>Never freed</td><td>NIC descriptor rings and buffers</td></tr>
    <tr><td><code>kstack</code></td><td>One static area</td><td>Static</td><td>The kernel stack and its guard page</td></tr>
  </tbody>
</table>

<p>
  Each one exists because the one above it cannot do the job. A frame list cannot promise a
  contiguous range, which the heap needs; a heap cannot promise physical contiguity, which a
  device needs; and a device never frees, which makes a bump pointer the right answer rather
  than a compromise.
</p>

<h2 id="frames">Frames: an intrusive free list</h2>

<p>
  Frames are tracked by an intrusive free list: each free frame's first eight bytes hold the
  address of the next free frame. There is no bitmap, no side table and no bootstrap
  allocation of its own — the allocator needs no memory to manage memory.
</p>

<pre><code class="language-text">free list:  head ──▶ frame A ──▶ frame B ──▶ 0
                     [next = B]  [next = 0]
</code></pre>

<ul>
  <li><code>allocate</code> clears a frame before returning it, so a caller never sees stale data.</li>
  <li><code>release</code> rejects an address it could not have issued.</li>
  <li>Frame zero is the empty-list sentinel and is never handed out. A region that begins at address zero is refused outright, because the frames after it are just as suspect as the first.</li>
</ul>

<pre><code class="language-text">bedrock&gt; frames
OK frames total=52471 used=11 free=52460 total_bytes=214921216 free_bytes=214876160
</code></pre>

<p>
  The 11 frames in use at boot are the page tables. Everything else is free.
</p>

<h2 id="the-heap">The heap: first fit with merging</h2>

<p>
  The heap needs one contiguous range, which a frame list cannot promise. A quarter of the
  largest conventional region is carved out up front — between 64 KiB and 1 MiB — and its
  remainder goes to the frame allocator instead.
</p>

<p>
  It is a first-fit free list with a 16-byte header before every payload and address-ordered
  insertion, so freeing merges neighbours. <code>alloc</code> is wired to it through a
  <code>GlobalAlloc</code>, which is what makes <code>Vec</code> and <code>Box</code> available
  to the kernel.
</p>

<pre><code class="language-text">bedrock&gt; heap
OK heap ready=true bytes=1048576 allocated=0 available=1048576 peak=0 blocks=1

bedrock&gt; alloc 4096
OK allocated=0-&gt;4128-&gt;0
</code></pre>

<h2 id="paging">Paging: identity map of the low 8 GiB</h2>

<p>
  The kernel builds and loads its own page tables: a flat identity map of the low 8 GiB using
  2 MiB pages, then one 2 MiB region split down to 4 KiB pages so a single page can be left
  absent.
</p>

<p>
  Identity mapping is deliberate. The image, the heap, the frame pool, the model and the
  framebuffer all sit below 8 GiB, so loading CR3 cannot invalidate a pointer the kernel
  already holds.
</p>

<pre><code class="language-text">PML4 ──▶ PDPT ──▶ PD ──▶ 2 MiB page   (identity)
                    └──▶ PT ──▶ 4 KiB page  (the split region)
                              └──▶ guard page: absent
</code></pre>

<div class="callout">
  <h3>Checked before it is loaded</h3>
  <p>
    Before CR3 is touched, the new tables are walked and checked: every address the kernel
    needs must map to itself, and the guard must map to nothing. This runs while the firmware
    tables are still active, so a mapping mistake is reported and the old tables stay loaded.
    The kernel loses its own page tables rather than the boot.
  </p>
</div>

<pre><code class="language-text">bedrock&gt; paging
OK paging-tables windows=8 identity_bytes=8589934592 guard=0xe000000 checked=7
OK paging-enabled cr3=0xfe6c000
</code></pre>

<h2 id="guard-page">The guard page</h2>

<p>
  The kernel stack lives in a static area with a whole page reserved below it. Because the
  guard is a field of the same object, clearing its page-table entry cannot unmap anything
  else. An overflow faults instead of quietly overwriting whatever the linker put next.
</p>

<div class="callout callout-warn">
  <h3>It has already done its job once</h3>
  <p>
    During development the stack was 32 KiB while the request loop kept about 35 KiB of model
    buffers on it. The first boot on the kernel's own stack double-faulted, and the fault
    frame showed the stack pointer <strong>184 bytes into the guard page</strong>. Without the
    guard that would have been a silent overwrite of adjacent kernel data. The stack is now
    256 KiB.
  </p>
</div>

<h2 id="uncached-device-windows">Uncached device windows</h2>

<p>
  Device registers must not be cached. A cached read returns stale status and a cached write
  can be coalesced or dropped, so a NIC driven through cacheable pages appears to hang rather
  than fail.
</p>

<p>
  The pages covering each device window are adjusted in place: the entry keeps its identity
  address and gains the write-through and cache-disable bits. Windows are widened to the
  enclosing 2 MiB page, so the caller must only pass device memory and never RAM. Every window
  comes from the ACPI tables or the firmware graphics protocol.
</p>

<pre><code class="language-text">bedrock&gt; mmio
OK mmio windows=4 pages=132 flushed=true
OK mmio window base=0xfee00000 bytes=4096 uncached=true
OK mmio window base=0xfec00000 bytes=4096 uncached=true
OK mmio window base=0xe0000000 bytes=268435456 uncached=true
OK mmio window base=0x80000000 bytes=4096000 uncached=true
</code></pre>

<h2 id="the-dma-pool">The DMA pool: a bump pointer</h2>

<p>
  A NIC does not read its descriptor rings through the CPU's page tables — it walks them by
  physical address. The rings and their buffers must be contiguous in physical memory, and the
  frame allocator cannot promise that.
</p>

<p>
  A contiguous region is carved at boot, after the heap, and handed out front to back by a
  bump pointer. Everything taken from it lives as long as the kernel does, so there is nothing
  to free, no free list and no coalescing. Requests are refused, not truncated, when the pool
  cannot meet them, and a refusal does not consume the space it would have used.
</p>

<pre><code class="language-text">bedrock&gt; dma
OK dma ready=true base=0x1880000 bytes=262144 used=...
</code></pre>

<h2 id="invariants">The invariants the tests hold</h2>

<ul>
  <li>Every frame handed out is aligned, distinct, cleared, and inside the pool.</li>
  <li>The pool returns to full size after a self-test.</li>
  <li>The heap accounts for every byte after real allocations.</li>
  <li>An over-large request is refused rather than halting.</li>
  <li>A region beginning at address zero is refused without touching it.</li>
  <li>Every address the kernel needs maps to itself; the guard maps to nothing.</li>
</ul>
"""

# ---------------------------------------------------------------------------
# interrupts.html
# ---------------------------------------------------------------------------
PAGES["interrupts.html"] = """
<p class="lede">
  After the boot-services handoff Bedrock installs its own descriptor tables. This page
  describes the GDT, the IDT, the timer, and the exception dispatcher that decides whether a
  fault is survivable.
</p>

<h2 id="gdt-and-tss">GDT and TSS</h2>

<p>
  A flat ring-0 GDT: kernel code at <code>0x08</code>, kernel data at <code>0x10</code>, and a
  64-bit TSS at <code>0x18</code>. The TSS's IST1 entry points at a dedicated 16 KiB
  double-fault stack, so a double fault is delivered even when the current stack is the thing
  that broke.
</p>

<pre><code class="language-text">bedrock&gt; (boot) OK gdt-loaded code=0x8 data=0x10 tss=0x18 double-fault-stack=0xdfece30
</code></pre>

<h2 id="idt">IDT</h2>

<p>
  A 256-entry IDT whose first 33 gates cover the 32 CPU exceptions and the timer at vector 32.
  Every gate is an assembly stub generated for the purpose, and the stubs save XMM0&ndash;XMM15
  because the timer fires in the middle of the inference kernels.
</p>

<div class="callout">
  <h3>No red zone</h3>
  <p>
    The firmware target is built with <code>-C no-redzone</code>. On the SysV ABI a leaf
    function may keep live data in the 128 bytes below RSP — exactly where the CPU writes an
    interrupt frame. Host tests keep the default.
  </p>
</div>

<h2 id="pic-and-pit">PIC and PIT</h2>

<p>
  The 8259A pair is remapped to <code>0x20</code>/<code>0x28</code> and only timer line IRQ0 is
  unmasked. The 8254 runs channel 0 at 100 Hz.
</p>

<pre><code class="language-text">bedrock&gt; irq
OK irq timer-vector=32 master-mask=0xfe slave-mask=0xff recovery-armed=true

bedrock&gt; ticks
OK ticks=155 millis=1550 hz=100 divisor=11932
</code></pre>

<p>
  The divisor is <code>1193182 / 100</code> rounded to <code>11932</code>. That divisor is a
  shade long, so the rate it actually produces truncates to 99 Hz — the test asserts 99 rather
  than 100, because 99 is the real rate.
</p>

<h2 id="fault-recovery">Fault recovery</h2>

<p>
  Faults a malformed request can cause are reported on serial and then <strong>resumed</strong>:
  the request that faulted is abandoned and the service keeps answering. Every other fault
  prints a register dump and halts, because continuing would run on state the kernel can no
  longer trust.
</p>

<table>
  <thead><tr><th>Vector</th><th>Name</th><th>Policy</th></tr></thead>
  <tbody>
    <tr><td>0</td><td><code>#DE</code> divide error</td><td>Recover</td></tr>
    <tr><td>3</td><td><code>#BP</code> breakpoint</td><td>Recover</td></tr>
    <tr><td>4</td><td><code>#OF</code> overflow</td><td>Recover</td></tr>
    <tr><td>5</td><td><code>#BR</code> bound range</td><td>Recover</td></tr>
    <tr><td>6</td><td><code>#UD</code> invalid opcode</td><td>Recover</td></tr>
    <tr><td>8</td><td><code>#DF</code> double fault</td><td><strong>Halt</strong></td></tr>
    <tr><td>13</td><td><code>#GP</code> general protection</td><td><strong>Halt</strong></td></tr>
    <tr><td>14</td><td><code>#PF</code> page fault</td><td><strong>Halt</strong></td></tr>
    <tr><td>others</td><td>reserved</td><td><strong>Halt</strong></td></tr>
  </tbody>
</table>

<h3>The recovery point</h3>

<p>
  Before a command runs, the kernel records a recovery point: the stack pointer, the
  callee-saved registers, the flags and the address to resume at. A recovered fault restores
  that record and continues immediately after the capture call with a non-zero result, so the
  command loop sees "this request faulted" and moves on.
</p>

<div class="callout callout-warn">
  <h3>Why the resume address is not on the stack</h3>
  <p>
    The first version left the return address on the stack, where a <code>ret</code> would
    normally find it. It sat only eight bytes above the stack the interrupted code was using,
    so the forty-byte frame the CPU pushes on the way into the fault handler landed exactly on
    top of it. <strong>The fault destroyed the record of where to resume</strong>, and every
    recovery jumped to nonsense. The address now lives in the recovery structure, and both
    sides jump to it rather than returning through it.
  </p>
</div>

<h3>A recovered fault, in full</h3>
<pre><code class="language-text">bedrock&gt; fault divide
ERR cpu-exception vector=0 name=divide-error error=0x0 rip=0xe057b3d cs=0x8 rflags=0x10246 rsp=0xe244440
OK fault-recovered vector=0 name=divide-error action=resume saved-rsp=0xe244440 return=0xe05464f
OK fault-recovered action=request-abandoned
bedrock&gt;
</code></pre>

<h3>A fatal fault</h3>
<pre><code class="language-text">bedrock&gt; fault protection
ERR cpu-exception vector=13 name=general-protection error=0x30 rip=0xe058088 cs=0x8 rflags=0x10246 rsp=0xe244440
FATAL cpu-fault vector=13 name=general-protection action=halt
</code></pre>

<p>
  The error code <code>0x30</code> is the selector that caused it: a data segment load past
  the end of the GDT.
</p>

<h2 id="fault-loop-guard">A repeating fault stops</h2>

<p>
  A fault that repeats at the same instruction with the same stack pointer is not being
  recovered from — resuming simply runs it again. The handler counts repeats and after 32
  halts with a diagnostic instead of spinning:
</p>

<pre><code class="language-text">ERR fault-loop rip=0xb0000 rsp=0xe244440 repeats=33 action=halt
</code></pre>

<h2 id="the-kernel-stack">The kernel stack</h2>

<p>
  Once the page tables are loaded the kernel moves onto a 256 KiB stack of its own and never
  returns to the firmware one, carrying the remaining boot state in a structure left where it
  was built.
</p>

<pre><code class="language-text">bedrock&gt; (boot) OK stack-switch top=0xe041000 bytes=262144
</code></pre>

<p>
  The switch is a one-way handoff: the firmware stack is abandoned, so anything that must
  outlive it is moved into the handoff structure first.
</p>
"""

# ---------------------------------------------------------------------------
# networking.html
# ---------------------------------------------------------------------------
PAGES["networking.html"] = """
<p class="lede">
  Bedrock has a network driver and a TCP/IP stack written from the datasheets: an Intel e1000
  driven through its register window, then ARP, IPv4, ICMP, UDP and TCP layered above it.
</p>

<h2 id="the-driver">The e1000 driver</h2>

<p>
  Finding a NIC is a class-code search: base class <code>0x02</code>, subclass <code>0x00</code>
  for Ethernet. The first one found has its first base address register read and its register
  window mapped uncached.
</p>

<pre><code class="language-text">bedrock&gt; pci-network address=00:02.0 vendor=0x8086 device=0x100e interface=00 bar=memory bar-address=0x81080000 mapped=true
OK nic-status value=0x80080783 link-up=true init-done=true
OK nic-mac address=52:54:00:12:34:56 valid=true local=true registers=0x12005452/0x80005634
</code></pre>

<p>
  The station address is read before anything is written to the device. It proves three
  things at once: the BAR points at the device, the window is mapped, and the register layout
  is the one expected. A wrong window answers with all ones; the wrong register answers with
  something that is not a station address.
</p>

<h2 id="rings">Descriptor rings</h2>

<p>
  The controller reads and writes fixed 16-byte descriptors in a ring, and the driver's only
  job is to move two indices: the device owns everything between head and tail, the driver owns
  the rest.
</p>

<pre><code class="language-text">        head                 tail
         ▼                    ▼
   [ D ][ D ][ D ][   ][   ][   ]
    ▲_______________▲
      device owns    driver owns
</code></pre>

<p>
  That arithmetic is where a ring driver usually breaks — an off-by-one wraps a packet onto a
  descriptor still in flight — so it lives in <code>src/net.rs</code> as plain data with no
  register access, and is tested on the host. One slot is always left empty, which is what
  tells a full ring from an empty one when both indices are equal.
</p>

<h2 id="reset">A guarded reset</h2>

<p>
  The first write the kernel makes to the device is the reset, and it is guarded twice: it
  only runs once the station address has been read back correctly, and the poll is bounded, so
  a controller that never finishes costs a message rather than the machine. The controller
  reloads its address from EEPROM during reset, so reading it back afterwards is a direct check
  that the reset happened.
</p>

<h2 id="arp">ARP and the neighbour table</h2>

<p>
  Without a cache, every exchange would start by asking the link who owns an address and then
  throw the answer away. The neighbour table remembers it.
</p>

<p>
  It is deliberately fixed-size and linear: eight entries, scanned in order. A hash table would
  be faster and would need an allocator, a resize path and a worse worst case. Eviction is by
  age, and a free slot is always used before anything is evicted.
</p>

<pre><code class="language-text">bedrock&gt; neighbours
OK neighbour lookup ip=10.0.2.2 hit=false
OK arp-request target=10.0.2.2 source=10.0.2.15
</code></pre>

<h2 id="ipv4-icmp">IPv4 and ICMP</h2>

<p>
  The IPv4 parser trusts nothing: a frame that is short, is not IPv4, has a header too small
  for an address, is not ICMP, has a bad header checksum, has a bad message checksum, or
  declares a length past the end of the frame is rejected.
</p>

<p>
  The internet checksum is the one's-complement sum of 16-bit words with the carry folded
  back in, computed over the header and over the message separately.
</p>

<h2 id="udp">UDP</h2>

<p>
  UDP's checksum is the part implementations get wrong. It covers not just the datagram but a
  pseudo-header built from the IPv4 addresses, the protocol number and the length — so it
  cannot be computed from the datagram alone, and one that ignores the pseudo-header is
  self-consistent and rejected by every peer.
</p>

<p>
  The datagram is validated locally by parsing back the exact bytes about to leave with the
  same checks a receiver applies, then handed to the controller.
</p>

<h2 id="tcp">TCP</h2>

<p>
  TCP is the first layer where a mistake is not a wrong checksum but a connection that never
  opens. Two specific things cause that:
</p>

<div class="callout">
  <h3>Sequence arithmetic wraps</h3>
  <p>
    Sequence numbers are 32-bit and compare modulo 2<sup>32</sup>, so <code>a &lt; b</code> is
    wrong across the wrap: <code>0xffff_fff0</code> comes before <code>0x0000_0010</code> in a
    live connection. Every comparison goes through <code>before</code>, which uses the RFC 1982
    rule and treats an exact half-space distance as ambiguous rather than guessing.
  </p>
</div>

<div class="callout">
  <h3>Transitions are conditional</h3>
  <p>
    A SYN-ACK only completes the open if it acknowledges the exact sequence number the SYN
    consumed. A bare ACK in that state is not a slow handshake, it is a reset.
  </p>
</div>

<p>
  The module covers an active open, both halves of a close, the case where the peer's FIN
  arrives before ours is acknowledged, and reset from any state. It does not model
  simultaneous opens, retransmission or the TIME-WAIT timer, and says so rather than
  pretending otherwise.
</p>

<pre><code class="language-text">bedrock&gt; tcp
OK tcp-step step=1 name=open state=SynSent action=send
OK tcp-step step=2 name=syn-ack state=Established action=established
OK tcp-step step=3 name=data state=Established action=send
OK tcp-step step=4 name=close state=FinWait1 action=send
OK tcp-step step=5 name=fin-ack state=FinWait2 action=none
OK tcp-step step=6 name=fin state=TimeWait action=send
OK tcp-self-test steps=6 final=TimeWait receive-next=5012 send-next=1002
</code></pre>

<p>
  The header layout, the checksum and the state machine are pure, so they are tested on the
  host — and the same walk runs on every boot, driven by hand-built segments, so the tests and
  the shipped code cannot drift apart.
</p>

<h2 id="sockets">The endpoint table</h2>

<p>
  Frames are classified, but something has to own a port. The endpoint table is a fixed array
  of eight endpoints, each either bound to a local port or connected to one peer.
</p>

<p>
  The matching rule is the part worth being explicit about. A bound endpoint takes traffic
  from any peer on its port; a connected one takes traffic only from the peer it was connected
  to. <strong>When both exist on the same port the specific one wins</strong> — otherwise a
  connected socket would keep receiving datagrams addressed to somebody else.
</p>

<pre><code class="language-text">bedrock&gt; sockets
OK sockets open=1 bound=1 connected=0 binds=1 matches=2 misses=1
</code></pre>

<h2 id="status">What works, and what does not</h2>

<table>
  <thead><tr><th>Layer</th><th>State</th><th>Evidence</th></tr></thead>
  <tbody>
    <tr><td>e1000 discovery, MAC, reset</td><td>Working</td><td>Boot log on a QEMU e1000</td></tr>
    <tr><td>Transmit ring</td><td>Working</td><td>Descriptor completes, ring head advances</td></tr>
    <tr><td>Receive ring</td><td>Programmed and enabled</td><td>Registers read back correctly</td></tr>
    <tr><td>ARP</td><td><strong>No reply yet</strong></td><td>Request leaves; nothing returns</td></tr>
    <tr><td>Receive path</td><td><strong>Broken</strong></td><td>Loopback returns nothing either</td></tr>
    <tr><td>IPv4 / ICMP / UDP / TCP</td><td>Pure logic tested on the host</td><td>177 unit tests, boot self-tests</td></tr>
    <tr><td>Live TCP connection</td><td>Not yet</td><td>No retransmission or timers</td></tr>
  </tbody>
</table>

<div class="callout callout-warn">
  <h3>The honest status of ARP</h3>
  <p>
    The ARP probe times out, and the fault is on our side of the wire. The frame leaves the
    controller: the descriptor completes, the ring head advances, and the bytes in DMA memory
    are a correct ARP request. The receive ring is enabled, correctly based, promiscuous and
    its registers read back exactly as written — yet no frame ever arrives.
  </p>
  <p>
    Putting the PHY into loopback settles it. In loopback the controller feeds its own
    transmission straight back into its own receiver, with no emulated network involved, and
    nothing comes back either. So the receive path itself is what is broken; the gateway was
    never the suspect.
  </p>
</div>
"""

# ---------------------------------------------------------------------------
# models.html
# ---------------------------------------------------------------------------
PAGES["models.html"] = """
<p class="lede">
  Bedrock does not embed a language model in the firmware. It boots with a tiny built-in
  classifier, discovers model files on the boot volume, and lets you choose one.
</p>

<h2 id="what-ships">What ships in the image</h2>

<p>
  The executable starts with a built-in 2&ndash;2&ndash;2 XOR classifier and nothing else. It
  runs without any model file on disk at all. The Qwen download in CI is a regression fixture,
  not a firmware requirement.
</p>

<pre><code class="language-text">bedrock&gt; model
OK model=default inputs=2 hidden=2 outputs=2

bedrock&gt; infer -128 127
OK class=1 scores=1,2
</code></pre>

<h2 id="formats">Model formats</h2>

<table>
  <thead><tr><th>Format</th><th>What it is</th><th>Where it is handled</th></tr></thead>
  <tbody>
    <tr><td><code>BRM1</code></td><td>A small dense classifier (weights and biases, fixed layers)</td><td><code>src/model.rs</code></td></tr>
    <tr><td><code>BRQ1</code></td><td>Qwen2.5-0.5B-Instruct, per-row symmetric int8</td><td><code>src/qwen.rs</code></td></tr>
    <tr><td>others</td><td>Reported as unsupported, not silently ignored</td><td>Catalog discovery</td></tr>
  </tbody>
</table>

<h2 id="discovery">Discovery and selection</h2>

<p>
  On a writable UEFI boot volume, place the executable and model files here:
</p>

<pre><code class="language-text">EFI/
  BOOT/
    BOOTX64.EFI
    MODELS/
      classifier.brm
      my-model.brq
      another-model.gguf
</code></pre>

<pre><code class="language-text">bedrock&gt; models
OK models count=2 truncated=false active=None
OK model-entry index=0 name=classifier.brm format=BRM1 size=...

bedrock&gt; use 0
OK model-selected index=0 name=classifier.brm
</code></pre>

<p>
  A file that is not a format Bedrock understands is reported as unsupported rather than
  ignored, so a typo in a filename is visible.
</p>

<h2 id="the-qwen-path">The Qwen transformer path</h2>

<p>
  Bedrock has a fixed-architecture native path for the pinned
  <a href="https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct" rel="noopener">Qwen2.5-0.5B-Instruct</a>
  checkpoint (about 0.49 billion parameters, Apache 2.0). The original checkpoint is downloaded
  by the CI runner and checked against SHA-256 before conversion; it is not committed to Git.
</p>

<h3>Execution boundary</h3>

<table>
  <thead><tr><th>Host (Python)</th><th>Guest (Bedrock, bare metal)</th></tr></thead>
  <tbody>
    <tr><td>Downloads the checkpoint</td><td>Reserves model RAM</td></tr>
    <tr><td>Converts weights to BRQ1</td><td>Transfers weights via QEMU fw_cfg DMA</td></tr>
    <tr><td>Applies the chat template and tokenizer</td><td>Exits Boot Services</td></tr>
    <tr><td>Decodes returned token IDs</td><td>Evaluates the 24-layer transformer</td></tr>
  </tbody>
</table>

<p>
  The host does <strong>not</strong> run a transformer, call an API, or produce response tokens.
  All generation happens in the kernel.
</p>

<h3>What the kernel implements</h3>

<ul>
  <li>RMSNorm</li>
  <li>Grouped-query attention with a per-layer KV cache</li>
  <li>Rotary position embeddings</li>
  <li>SiLU gated feed-forward network</li>
  <li>The tied output head and greedy next-token selection</li>
  <li>SSE2 integer dot products</li>
</ul>

<h3>Limits</h3>
<ul>
  <li>CPU only, and restricted to this exact architecture.</li>
  <li>The tokenizer is host-side; the kernel sees token IDs.</li>
  <li>Context is 64 tokens total.</li>
  <li>One request executes at a time.</li>
  <li>Weights use simple per-row symmetric int8 quantization.</li>
  <li>The DMA loader is specific to QEMU's firmware configuration interface; real-hardware model I/O is unimplemented.</li>
</ul>

<h2 id="converting-a-classifier">Converting your own classifier</h2>

<pre><code class="language-sh">python3 scripts/model.py models/xor.json model.brm
</code></pre>

<p>
  <code>scripts/model.py</code> reads the JSON description and writes the BRM1 binary that
  <code>load &lt;hex&gt;</code> accepts.
</p>

<h2 id="safety-interlock">The fail-closed interlock</h2>

<p>
  Inference passes through an interlock that can refuse to run. It fails closed: if the state
  is unknown, inference does not happen.
</p>

<pre><code class="language-text">bedrock&gt; safety
OK safety ready=true locked=false

bedrock&gt; safety stop
OK safety-locked reason=OperatorStop

bedrock&gt; infer -128 127
ERR safety-locked reason=OperatorStop
</code></pre>

<p>
  The lock survives until reboot. It is a deliberate stop, not a temporary pause.
</p>

<h2 id="licensing">Licensing of model data</h2>

<table>
  <thead><tr><th>Artifact</th><th>License</th><th>Notes</th></tr></thead>
  <tbody>
    <tr><td>Bedrock source</td><td>MIT</td><td>See <code>LICENSE</code>.</td></tr>
    <tr><td>Qwen2.5-0.5B-Instruct weights</td><td>Apache 2.0</td><td>Downloaded at CI time, not redistributed in Git.</td></tr>
    <tr><td>The built-in XOR model</td><td>MIT</td><td>Part of this repository.</td></tr>
  </tbody>
</table>

<p>
  Model weights are not source code and are not covered by the repository's MIT license. If
  you redistribute a converted model, carry its original license with it.
</p>
"""

# ---------------------------------------------------------------------------
# hardware.html
# ---------------------------------------------------------------------------
PAGES["hardware.html"] = """
<p class="lede">
  Bedrock inventories the machine before it leaves firmware, and afterwards reads PCIe
  configuration space natively through the memory-mapped window the ACPI MCFG table describes.
</p>

<h2 id="before-handoff">Before the handoff</h2>

<p>
  Bedrock discovers PCI controllers through the firmware's EFI PCI I/O protocol, including
  multiple PCI segments. It copies read-only configuration headers into kernel-owned storage
  and frees the handle buffer before ExitBootServices, because that path disappears with
  firmware services.
</p>

<pre><code class="language-text">bedrock&gt; hardware
OK hardware pci=uefi-pci-io devices=6 handles=6 errors=0 display=uefi-gop accelerators=1
OK pci-device address=00:00.0 vendor=0x8086 device=0x29c0 class=06/00 interface=00 header=0
OK pci-device address=00:01.0 vendor=0x1234 device=0x1111 class=03/00 interface=00 header=0
OK pci-device address=00:02.0 vendor=0x8086 device=0x100e class=02/00 interface=00 header=0
</code></pre>

<p>
  The inventory identifies NVIDIA, AMD, Intel, VirtIO, QEMU, VMware, Qualcomm, Arm, Apple,
  Microsoft and other PCI vendor IDs. Device classes include VGA, 3D/display accelerators,
  NVMe, AHCI, IDE, Ethernet, USB host controllers, audio and PCI bridges.
</p>

<div class="callout">
  <h3>Identification is not driver support</h3>
  <p>
    A bounded 128-device snapshot is retained and the total firmware handle count and error
    count stay visible. Recognising a device by vendor ID is not the same as driving it: the
    only device Bedrock actually drives is the e1000.
  </p>
</div>

<h2 id="firmware-graphics">Firmware graphics</h2>

<p>
  Before leaving firmware the kernel locates the Graphics Output Protocol and probes the
  framebuffer with a pixel write, read and restore. That is what makes the on-screen status
  panel possible.
</p>

<pre><code class="language-text">bedrock&gt; display
OK display=uefi-gop resolution=1280x800 stride=1280 format=BGRX8888 framebuffer=0x80000000 bytes=4096000 blt-probe=passed
</code></pre>

<p>
  GOP gives a linear framebuffer, not a compute queue. A GPU can be identified as an
  accelerator, but there is no GPU compute path: <code>backend gpu</code> refuses rather than
  silently falling back to the CPU.
</p>

<h2 id="acpi">ACPI discovery</h2>

<p>
  The kernel reads the ACPI root pointer address out of the UEFI configuration table while
  Boot Services are still live, then walks the XSDT (or the RSDT on a revision 0/1 machine) and
  validates every table it finds.
</p>

<p>
  The firmware is trusted for that one address and for nothing else: each table's signature,
  length and checksum are re-checked before any field inside it is believed, and a zero length
  or an over-long entry is rejected instead of walking off the end.
</p>

<pre><code class="language-text">bedrock&gt; acpi
OK acpi-rsdp revision=2 root=0xfb7d0e8 wide=true
OK acpi-tables count=6
OK acpi-table signature=FACP length=244 revision=3
OK acpi-table signature=APIC length=120 revision=3
OK acpi-table signature=HPET length=56 revision=1
OK acpi-table signature=MCFG length=60 revision=1
OK acpi-madt local-apic=0xfee00000 processors=1 enabled=1 io-apics=1 io-apic=0xfec00000 overrides=5 legacy-8259=true
OK acpi-mcfg base=0xe0000000 segment=0 bus=0-255 entries=1
</code></pre>

<h3>Two tables are parsed</h3>

<table>
  <thead><tr><th>Table</th><th>What it gives</th></tr></thead>
  <tbody>
    <tr>
      <td><strong>MADT</strong> (APIC)</td>
      <td>The local APIC base, the processor count and enabled count, the I/O APICs and their
      interrupt source overrides — what a scheduler and a driver will need to program.</td>
    </tr>
    <tr>
      <td><strong>MCFG</strong></td>
      <td>The PCIe configuration window, which is how a NIC is found without going back
      through firmware services.</td>
    </tr>
  </tbody>
</table>

<h2 id="native-pcie">Native PCIe configuration space</h2>

<p>
  The MCFG table gives a memory-mapped configuration window. Every function on every bus has a
  fixed offset inside it: one megabyte per bus, 32 KiB per device, 4 KiB per function. Reading
  a vendor and device ID is a single 32-bit load from that window.
</p>

<pre><code class="language-text">offset = base + (bus &lt;&lt; 20) + (device &lt;&lt; 15) + (function &lt;&lt; 12)
</code></pre>

<div class="callout callout-warn">
  <h3>An absent function answers with all ones</h3>
  <p>
    Presence is decided by the vendor ID: <code>0xffff</code> and <code>0x0000</code> both mean
    nothing here. That is also why a wrong offset is so quiet — it returns <code>0xffff</code>,
    which looks exactly like an empty bus. The scan therefore probes functions above zero only
    when the device advertises them, and refuses to touch the window at all unless the page
    tables say it is mapped.
  </p>
</div>

<p>
  The register decoding — class code, header type, base address registers and the
  capability-list pointer — is pure functions over a 32-bit word, so it is tested on the host.
  Base address registers report only the programmed address: finding the window size means
  writing all ones to a live device, which is not worth doing until there is something to
  claim.
</p>

<h2 id="adding-a-nic">Adding a NIC to QEMU</h2>

<pre><code class="language-sh">BEDROCK_NIC=e1000 bash scripts/run.sh
BEDROCK_NIC=virtio bash scripts/run.sh
</code></pre>

<p>
  The default is <code>-net none</code>, so every other test boots exactly the machine it
  always has.
</p>

<h2 id="what-is-not-supported">Not supported</h2>

<ul>
  <li>GPU compute of any kind.</li>
  <li>Drivers for anything except the e1000.</li>
  <li>Writing PCI configuration space — no BAR sizing, no bus mastering setup.</li>
  <li>Real hardware validation: the only machine the tests boot is QEMU q35 with OVMF.</li>
</ul>
"""

# ---------------------------------------------------------------------------
# api.html
# ---------------------------------------------------------------------------
PAGES["api.html"] = """
<p class="lede">
  Bedrock speaks a serial protocol, not HTTP. The companion gateway is a separate Python
  program that turns HTTPS into BRP1 lines. It runs on a companion machine, never inside the
  kernel.
</p>

<h2 id="trust-boundary">Trust boundary</h2>

<pre><code class="language-text">client ──TLS──▶ companion gateway ──serial (BRP1)──▶ bare-metal Bedrock kernel
                 (Python, separate host)              (no OS, no network stack)
</code></pre>

<p>
  The gateway requires Python on a <strong>separate companion system</strong>, not inside
  Bedrock. It uses the official Qwen tokenizer and translates user text to BRP1 token IDs.
  Actual transformer generation is in Bedrock after UEFI ExitBootServices.
</p>

<div class="callout callout-warn">
  <h3>Do not expose BRP1</h3>
  <p>
    BRP1 has no authentication. The gateway is the only intended network-facing surface.
  </p>
</div>

<h2 id="running-it">Running it</h2>

<pre><code class="language-sh">python3 scripts/gateway.py \\
  --cert server.crt --key server.key \\
  --client-ca client-ca.pem \\
  --bind 127.0.0.1 --port 8443 \\
  --tokenizer target/qwen/tokenizer.json
</code></pre>

<table>
  <thead><tr><th>Flag</th><th>Meaning</th></tr></thead>
  <tbody>
    <tr><td><code>--cert</code>, <code>--key</code></td><td>Server certificate and key (required).</td></tr>
    <tr><td><code>--client-ca</code></td><td>Require a client certificate signed by this CA.</td></tr>
    <tr><td><code>--bind</code></td><td>Address to listen on. Default <code>127.0.0.1</code>.</td></tr>
    <tr><td><code>--port</code></td><td>Port. Default <code>8443</code>.</td></tr>
    <tr><td><code>--allow-remote</code></td><td>Explicitly permit private network access. Requires <code>--client-ca</code>.</td></tr>
    <tr><td><code>--tokenizer</code></td><td>Path to the Qwen tokenizer JSON.</td></tr>
    <tr><td><code>--qemu-port</code>, <code>--serial</code></td><td>Where the BRP1 byte stream comes from.</td></tr>
    <tr><td><code>--sandbox-image</code></td><td>Local immutable rootless container image ID for the task endpoint.</td></tr>
    <tr><td><code>--tasks-only</code></td><td>Serve only the task endpoint.</td></tr>
  </tbody>
</table>

<h2 id="endpoints">Endpoints</h2>

<table>
  <thead><tr><th>Method</th><th>Path</th><th>Purpose</th></tr></thead>
  <tbody>
    <tr><td>GET</td><td><code>/health</code></td><td>Whether the guest and the sandbox are ready.</td></tr>
    <tr><td>GET</td><td><code>/v1/models</code></td><td>Lists the model when the guest is healthy.</td></tr>
    <tr><td>POST</td><td><code>/v1/chat/completions</code></td><td>One non-streaming Qwen chat completion.</td></tr>
    <tr><td>POST</td><td><code>/v1/tasks</code></td><td>Runs a command in an isolated rootless sandbox worker.</td></tr>
  </tbody>
</table>

<h3><code>POST /v1/chat/completions</code></h3>

<p>Request body — only these fields, and only this shape:</p>
<pre><code class="language-json">{
  "model": "&lt;the advertised model id&gt;",
  "messages": [ { "role": "user", "content": "2+2?" } ],
  "max_tokens": 8,
  "stream": false
}
</code></pre>

<ul>
  <li>Exactly one message, role <code>user</code>.</li>
  <li><code>stream</code> must be <code>false</code> or absent — streaming is not supported.</li>
  <li>Any other field is rejected with <code>400</code>.</li>
  <li>Chat-template delimiters in the content are rejected.</li>
</ul>

<h3><code>POST /v1/tasks</code></h3>

<pre><code class="language-json">{ "command": "uname -a" }
</code></pre>

<p>
  Only the <code>command</code> field is accepted. The command runs in a rootless sandbox
  worker, not in the kernel.
</p>

<h2 id="error-format">Errors</h2>

<pre><code class="language-json">{ "error": { "message": "service unavailable" } }
</code></pre>

<table>
  <thead><tr><th>Status</th><th>When</th></tr></thead>
  <tbody>
    <tr><td>400</td><td>Unexpected field, wrong shape, unsupported streaming.</td></tr>
    <tr><td>401</td><td>Missing or wrong bearer token, or a rejected client certificate.</td></tr>
    <tr><td>404</td><td>Unknown endpoint.</td></tr>
    <tr><td>503</td><td>Guest unavailable, sandbox disabled, or a transport failure.</td></tr>
  </tbody>
</table>

<h2 id="controls">What the gateway enforces</h2>

<ul>
  <li>TLS 1.2 or later, with certificate trust validation by clients.</li>
  <li>Mutual TLS required for any non-loopback bind.</li>
  <li>Independently scoped random bearer tokens, compared in constant time.</li>
  <li>Bounded concurrency and a per-scope request rate.</li>
  <li>JSON, body and context size limits.</li>
  <li>Chat-template delimiters rejected.</li>
  <li>One in-flight inference.</li>
  <li>Fail-closed transport errors.</li>
  <li>No CORS, and no prompt or command logging.</li>
</ul>

<h2 id="what-it-is-not">What it is not</h2>

<p>
  It is a development server, not an audited public-internet ingress. Deploy it on a private
  LAN or VPN with OS firewall limits and a hardened reverse proxy if needed.
</p>

<ul>
  <li>Rate limiting is global per scope, not per user.</li>
  <li>There is no token storage, no user accounts, no multi-tenant isolation.</li>
  <li>There is no automatic key rotation.</li>
  <li>Use CA-signed certificates with SANs, protect key files, do not disable client
      certificate verification, and rotate keys.</li>
</ul>
"""

# ---------------------------------------------------------------------------
# testing.html
# ---------------------------------------------------------------------------
PAGES["testing.html"] = """
<p class="lede">
  Nothing in this repository is claimed until it has been observed. That takes three forms:
  177 host unit tests, 18 Python scripts that boot the image in QEMU, and three GitHub Actions
  jobs that run both.
</p>

<h2 id="the-three-layers">The three layers</h2>

<table>
  <thead><tr><th>Layer</th><th>What it catches</th><th>Where</th></tr></thead>
  <tbody>
    <tr><td>Host unit tests</td><td>Pure logic: rings, checksums, the state machine, the heap</td><td><code>cargo test --lib</code></td></tr>
    <tr><td>Boot tests</td><td>The same contracts, on the real image, in QEMU</td><td><code>tests/*_boot.py</code></td></tr>
    <tr><td>CI jobs</td><td>Everything above, on every push</td><td><code>.github/workflows/ci.yml</code></td></tr>
  </tbody>
</table>

<h2 id="host-tests">Host unit tests</h2>

<pre><code class="language-sh">cargo test --locked --lib --target x86_64-unknown-linux-gnu
</code></pre>

<p>
  There are <strong>177</strong> test functions across the library modules. They run against
  the same code the firmware ships, compiled for the host — which is why pure logic is kept in
  <code>src/lib.rs</code> modules rather than buried in the binary.
</p>

<p>
  A test that touches a shared static takes a global lock, so the suite is deterministic even
  when the test runner uses threads.
</p>

<h2 id="boot-tests">Boot tests</h2>

<table>
  <thead><tr><th>Script</th><th>What it boots and checks</th></tr></thead>
  <tbody>
    <tr><td><code>smoke.py</code></td><td>Builds and boots the model-optional image; the prompt arrives and inference answers.</td></tr>
    <tr><td><code>model_discovery_boot.py</code></td><td>User models are found, selected, and the fail-closed interlock holds.</td></tr>
    <tr><td><code>interrupts_boot.py</code></td><td>The timer advances; each recoverable fault is reported and resumed; <code>#GP</code> stops the machine.</td></tr>
    <tr><td><code>memory_boot.py</code></td><td>Frames are aligned, distinct, cleared; the pool returns to full size; the heap accounts for every byte.</td></tr>
    <tr><td><code>paging_boot.py</code></td><td>CR3 changed; the guard is absent and the stack above it is mapped; touching the guard faults.</td></tr>
    <tr><td><code>acpi_boot.py</code></td><td>The root pointer came from the configuration table; the walk finds the tables a q35 publishes.</td></tr>
    <tr><td><code>mmio_boot.py</code></td><td>Windows are marked uncached in the live tables; the guard is undisturbed.</td></tr>
    <tr><td><code>pci_boot.py</code></td><td>The window is mapped; a host bridge answers at <code>00:00.0</code>; a second scan matches.</td></tr>
    <tr><td><code>nic_boot.py</code></td><td>Boots twice: with an e1000, and with no NIC at all.</td></tr>
    <tr><td><code>tcp_boot.py</code></td><td>The TCP state-machine walk and the endpoint table, step by step.</td></tr>
    <tr><td><code>hardware_boot.py</code></td><td>PCI inventory and firmware graphics on two virtual adapters.</td></tr>
    <tr><td><code>gateway_boot.py</code></td><td>The gateway and the client against a booted guest.</td></tr>
    <tr><td><code>qwen_boot.py</code></td><td>Downloads the checkpoint, converts it, boots and requests a reply.</td></tr>
    <tr><td><code>sandbox_live.py</code></td><td>An actual isolated shell through HTTPS.</td></tr>
    <tr><td><code>check_references.py</code></td><td>Every cross-module reference resolves before anything compiles.</td></tr>
    <tr><td><code>test_client.py</code>, <code>test_gateway.py</code>, <code>test_model_tool.py</code></td><td>Gateway, client and model converter validation.</td></tr>
  </tbody>
</table>

<h2 id="the-reference-gate">The reference gate</h2>

<p>
  <code>tests/check_references.py</code> runs <em>before</em> the compiler. It reads every
  module and confirms that each cross-module reference resolves: 38 files, 24 library modules,
  13 binary modules.
</p>

<pre><code class="language-text">checked 38 files, 23 library modules and 13 binary modules: every cross-module reference resolves
</code></pre>

<p>
  It is cheap, it catches name-resolution mistakes before a full compile, and it was verified
  by deliberately breaking a reference and confirming it fails.
</p>

<h2 id="ci">The CI jobs</h2>

<table>
  <thead><tr><th>Job</th><th>Steps</th><th>Timeout</th><th>What it proves</th></tr></thead>
  <tbody>
    <tr><td><code>verify</code></td><td>29</td><td>20 min</td><td>Reference gate, unit tests, every boot test</td></tr>
    <tr><td><code>qwen-boot</code></td><td>11</td><td>55 min</td><td>Real Qwen inference, the USB image, mTLS completion</td></tr>
    <tr><td><code>sandbox-api</code></td><td>5</td><td>15 min</td><td>An isolated shell through HTTPS</td></tr>
  </tbody>
</table>

<p>
  The workflow is <code>Bedrock verification</code>, triggered on push, pull request and manual
  dispatch.
</p>

<h2 id="writing-a-test">Writing a new test</h2>

<ol>
  <li>Put the pure logic in a <code>src/lib.rs</code> module and add a <code>#[test]</code> next to it.</li>
  <li>Add a boot assertion to the relevant <code>tests/*_boot.py</code> script.</li>
  <li>Add the step to <code>.github/workflows/ci.yml</code>.</li>
  <li>Run <code>python3 tests/check_references.py</code> and <code>python3 -m py_compile tests/*.py</code>.</li>
</ol>

<div class="callout">
  <h3>Tests are the specification here</h3>
  <p>
    Several bugs in this repository were found by a test that asserted something the code did
    not do — and in more than one case the test was right and the code was wrong. A failing
    test is evidence; treat it as such.
  </p>
</div>
"""

# ---------------------------------------------------------------------------
# security.html
# ---------------------------------------------------------------------------
PAGES["security.html"] = """
<p class="lede">
  Bedrock is a research and development project. This page states plainly what it does and
  does not protect, so nobody has to guess.
</p>

<h2 id="what-is-protected">What is designed to be safe</h2>

<ul>
  <li><strong>Fail closed.</strong> A fault that implicates kernel state halts rather than
      continuing on state the kernel cannot trust.</li>
  <li><strong>Validated input.</strong> Every ACPI table is re-checked by signature, length and
      checksum before any field is believed.</li>
  <li><strong>Bounded polling.</strong> The controller reset and the ring polls are bounded, so a
      dead device costs a message rather than the machine.</li>
  <li><strong>Parsers trust nothing.</strong> A frame that is short, wrong-version, truncated or
      declares a length past its end is rejected.</li>
  <li><strong>No unsigned model activation.</strong> A model is validated completely before it
      is activated; a malformed request leaves the active model unchanged.</li>
  <li><strong>The interlock.</strong> Inference can be refused by a lock that survives until
      reboot.</li>
</ul>

<h2 id="what-is-not-protected">What is not protected</h2>

<div class="callout callout-warn">
  <h3>The serial protocol has no authentication</h3>
  <p>
    Anyone who can write to COM1 or the QEMU socket can run every command, including
    <code>load</code>. Do not expose it to a network.
  </p>
</div>

<table>
  <thead><tr><th>Area</th><th>Status</th></tr></thead>
  <tbody>
    <tr><td>Authentication of BRP1</td><td>None. The gateway is the only intended boundary.</td></tr>
    <tr><td>Encryption in the kernel</td><td>None. No TLS, no IPsec.</td></tr>
    <tr><td>Memory isolation between tasks</td><td>None — there is one address space and one task.</td></tr>
    <tr><td>Privilege separation</td><td>None — everything runs at ring 0.</td></tr>
    <tr><td>Secure Boot</td><td>The developer image is unsigned; it needs Secure Boot disabled or a signed build.</td></tr>
    <tr><td>Spectre/Meltdown class mitigations</td><td>None.</td></tr>
    <tr><td>Audited code</td><td>No. This is a development project.</td></tr>
  </tbody>
</table>

<h2 id="the-gateway">The gateway's posture</h2>

<p>
  The gateway is a development server, not an audited public-internet ingress.
</p>

<ul>
  <li>TLS 1.2+, certificate validation by clients.</li>
  <li>Mutual TLS required for any non-loopback bind.</li>
  <li>Independently scoped random bearer tokens, compared in constant time.</li>
  <li>Bounded concurrency, per-scope rate limits, size limits.</li>
  <li>Chat-template delimiters rejected.</li>
  <li>One in-flight inference.</li>
  <li>No CORS, no prompt or command logging.</li>
</ul>

<p>
  It has no user accounts, no token storage, no multi-tenant isolation and no automatic key
  rotation. Rate limiting is global per scope, not per user. Deploy on a private LAN or VPN
  with OS firewall limits.
</p>

<h2 id="model-data">Model data and privacy</h2>

<ul>
  <li>No telemetry. The kernel has no network stack it could use to send anything.</li>
  <li>No prompt logging in the gateway.</li>
  <li>Model weights are not committed to the repository; the Qwen checkpoint is downloaded at CI
      time and verified by SHA-256.</li>
  <li>Anything you place in <code>EFI/BOOT/MODELS/</code> is read at boot and stays in RAM.</li>
</ul>

<h2 id="supply-chain">Supply chain</h2>

<table>
  <thead><tr><th>Component</th><th>Origin</th><th>License</th></tr></thead>
  <tbody>
    <tr><td>Bedrock kernel</td><td>This repository</td><td>MIT</td></tr>
    <tr><td>Rust crates</td><td><em>None</em> — <code>[dependencies]</code> is empty</td><td>—</td></tr>
    <tr><td>Qwen2.5-0.5B-Instruct</td><td>Hugging Face, pinned and SHA-256 checked</td><td>Apache 2.0</td></tr>
    <tr><td>QEMU, OVMF</td><td>Distribution packages</td><td>GPL / BSD</td></tr>
  </tbody>
</table>

<p>
  The empty dependency list is a security property in itself: there is no crate supply chain
  to audit, no transitive dependency, and no build script to run.
</p>

<h2 id="reporting">Reporting a problem</h2>

<p>
  Open an issue at
  <a href="https://github.com/muterornament/Bedrock/issues" rel="noopener">github.com/muterornament/Bedrock/issues</a>.
  Because this is a development project with no deployed users, there is no embargo process;
  describe the problem in the open.
</p>
"""

# ---------------------------------------------------------------------------
# glossary.html
# ---------------------------------------------------------------------------
PAGES["glossary.html"] = """
<p class="lede">
  Terms used throughout this documentation, in the sense this project uses them.
</p>

<h2 id="a">A</h2>
<dl class="glossary">
  <dt>ACPI</dt><dd>Advanced Configuration and Power Interface. Firmware tables that describe the
  machine: processors, interrupt controllers, the PCIe configuration window.</dd>
  <dt>APIC</dt><dd>Advanced Programmable Interrupt Controller. The MADT reports the local APIC
  base and the I/O APICs.</dd>
  <dt>ARP</dt><dd>Address Resolution Protocol. Asks "who owns this IPv4 address" and returns a
  MAC address.</dd>
</dl>

<h2 id="b">B</h2>
<dl class="glossary">
  <dt>BRM1</dt><dd>Bedrock's small classifier model format.</dd>
  <dt>BRP1</dt><dd>The line-based serial service protocol.</dd>
  <dt>BRQ1</dt><dd>Bedrock's Qwen2.5-0.5B-Instruct format: per-row symmetric int8.</dd>
</dl>

<h2 id="d">D</h2>
<dl class="glossary">
  <dt>Descriptor ring</dt><dd>A circular array of 16-byte descriptors shared between the driver
  and a NIC. Head and tail indices divide ownership.</dd>
  <dt>DMA pool</dt><dd>Contiguous physical memory handed out by a bump pointer, for device
  rings and buffers.</dd>
</dl>

<h2 id="e">E</h2>
<dl class="glossary">
  <dt>ECAM</dt><dd>Enhanced Configuration Access Mechanism — the memory-mapped PCIe
  configuration window the MCFG table describes.</dd>
  <dt>e1000</dt><dd>Intel's 8254x-family Ethernet controller, the one device Bedrock drives.</dd>
  <dt>ExitBootServices</dt><dd>The UEFI call after which firmware services are gone and the
  kernel must own everything.</dd>
</dl>

<h2 id="f">F</h2>
<dl class="glossary">
  <dt>Frame</dt><dd>One 4 KiB page of physical memory. "Frame" is the allocator's unit;
  "page" is the mapping's.</dd>
  <dt>fw_cfg</dt><dd>QEMU's firmware configuration device, used to transfer model weights.</dd>
</dl>

<h2 id="g">G</h2>
<dl class="glossary">
  <dt>GDT</dt><dd>Global Descriptor Table. Bedrock installs a flat ring-0 table with a 64-bit
  TSS.</dd>
  <dt>GOP</dt><dd>Graphics Output Protocol. UEFI's framebuffer interface; it gives pixels, not
  compute.</dd>
</dl>

<h2 id="i">I</h2>
<dl class="glossary">
  <dt>Identity mapping</dt><dd>Virtual address equals physical address. Bedrock maps the low
  8 GiB this way.</dd>
  <dt>IDT</dt><dd>Interrupt Descriptor Table. 256 entries; the first 33 gates are the
  exceptions and the timer.</dd>
  <dt>Intrusive free list</dt><dd>A free list whose links are stored inside the free objects
  themselves — here, the first eight bytes of each free frame.</dd>
</dl>

<h2 id="m">M</h2>
<dl class="glossary">
  <dt>MADT</dt><dd>Multiple APIC Description Table. Reports processors, the local APIC and I/O
  APICs.</dd>
  <dt>MCFG</dt><dd>PCIe Memory-Mapped Configuration Table. Gives the ECAM window.</dd>
  <dt>MMIO</dt><dd>Memory-mapped I/O. Device registers addressed as memory; must be uncached.</dd>
</dl>

<h2 id="p">P</h2>
<dl class="glossary">
  <dt>PIC</dt><dd>The legacy 8259A interrupt controller pair, remapped to
  <code>0x20</code>/<code>0x28</code>.</dd>
  <dt>PIT</dt><dd>The 8254 programmable interval timer, programmed to 100 Hz.</dd>
  <dt>PML4</dt><dd>The top-level page table in x86-64 long mode.</dd>
</dl>

<h2 id="r">R</h2>
<dl class="glossary">
  <dt>Recovery point</dt><dd>The record of where to continue after a recoverable fault: stack
  pointer, callee-saved registers, flags, and the resume address.</dd>
  <dt>RSDP / XSDT / RSDT</dt><dd>The ACPI root pointer and the two root table formats.</dd>
</dl>

<h2 id="s">S</h2>
<dl class="glossary">
  <dt>Stage</dt><dd>A roadmap level. Stage 1 is the serial inference service; Stage 2 is the
  kernel-owned stack; Stage 3 is devices and networking.</dd>
  <dt>Stub</dt><dd>Generated assembly that saves registers and calls the dispatcher for one
  interrupt vector.</dd>
</dl>

<h2 id="t">T</h2>
<dl class="glossary">
  <dt>TCP sequence arithmetic</dt><dd>32-bit sequence numbers compared modulo 2^32 using the
  RFC 1982 rule, not with <code>&lt;</code>.</dd>
  <dt>TSS</dt><dd>Task State Segment. Its IST1 entry points at the double-fault stack.</dd>
</dl>

<h2 id="u">U</h2>
<dl class="glossary">
  <dt>UEFI</dt><dd>Unified Extensible Firmware Interface. The firmware that loads Bedrock and
  hands over the machine.</dd>
  <dt>Uncached window</dt><dd>A page-table entry with write-through and cache-disable set, so
  device register reads are not served from cache.</dd>
</dl>
"""

# ---------------------------------------------------------------------------
# contributing.html
# ---------------------------------------------------------------------------
PAGES["contributing.html"] = """
<p class="lede">
  This project has one overriding rule: <strong>nothing is claimed until it has been
  observed.</strong> Everything below follows from it.
</p>

<h2 id="environment">Development environment</h2>

<pre><code class="language-sh">git clone https://github.com/muterornament/Bedrock.git
cd Bedrock

rustup target add x86_64-unknown-uefi
# qemu-system-x86_64 and OVMF are needed for the boot tests

cargo test --lib --target x86_64-unknown-linux-gnu   # 177 host tests
bash scripts/run.sh                                   # boot it in QEMU
python3 tests/check_references.py                     # the reference gate
</code></pre>

<h2 id="repository-layout">Repository layout</h2>

<pre><code class="language-text">src/            the kernel: 38 Rust files, one binary and one library
  main.rs       UEFI entry, boot orchestration, the command loop
  lib.rs        the 24 modules shared with the host test build
  *.rs          one subsystem per file
tests/          18 Python scripts: boot tests, the reference gate, gateway tests
scripts/        run.sh, build_usb.sh, the gateway, the client, the model converter
models/         xor.json, threshold.json — sample classifier descriptions
docs/           this documentation website
*.md            the original design notes, one per subsystem
.github/        CI workflows
</code></pre>

<h2 id="the-rule">The rule</h2>

<div class="callout">
  <h3>Claim only what you have run</h3>
  <p>
    If a subsystem has no test, say so in the docs. If a command is not implemented, do not
    list it. If a boot test is skipped, do not report it as passing. The README says "still
    outstanding: the NIC driver" in three places for exactly this reason — each one was true
    when it was written and was updated when it stopped being true.
  </p>
</div>

<h2 id="coding-standards">Coding standards</h2>

<ul>
  <li><strong>No dependencies.</strong> <code>[dependencies]</code> is empty and should stay
  that way. The kernel is <code>no_std</code> and builds with no crates.</li>
  <li><strong>Pure logic in the library.</strong> If a function does not touch a register, it
  belongs in a module under <code>src/lib.rs</code> with a <code>#[test]</code> beside it.</li>
  <li><strong>Register access stays in the driver.</strong> Ring arithmetic, checksums and state
  machines are data, not MMIO.</li>
  <li><strong>Every allocation is bounded.</strong> A poll has a limit; a request that cannot be
  met is refused, not truncated.</li>
  <li><strong>Fail closed.</strong> If the state is unknown, stop.</li>
  <li><strong>Comment the why.</strong> The code says what; the comment should say why it is
  that way — especially when a simpler version was wrong.</li>
</ul>

<h2 id="commit-conventions">Commit conventions</h2>

<p>
  Commits are written in the imperative mood, with a subject line that fits in about 70
  characters and a body that explains the problem. A good body answers: what was wrong, what
  the evidence was, and what the change does about it.
</p>

<pre><code class="language-text">Keep the resume address out of reach of the fault frame

The diagnostics said return=0x10 where a code address belonged, and the reason
is structural: the recovery point's saved stack pointer sits only eight bytes
above the stack the interrupted code was using, so the forty-byte frame the CPU
pushes on the way into the fault handler lands exactly on top of the saved
return address.

The return address is now stored in the RecoveryPoint rather than left on the
stack, and both sides jump to it rather than returning through it.
</code></pre>

<h2 id="branching">Branching and pull requests</h2>

<ol>
  <li>Branch from <code>main</code>.</li>
  <li>Make one focused change. A feature and a refactor in the same pull request are two pull
  requests.</li>
  <li>Add the test that would fail without your change.</li>
  <li>Run the reference gate and the host tests before pushing.</li>
  <li>Open the pull request with what you ran and what you observed.</li>
</ol>

<h2 id="review">Code review</h2>

<p>A reviewer asks three questions, in order:</p>

<ol>
  <li><strong>Is it tested?</strong> A host test, a boot test, or an explicit note saying why
  neither is possible.</li>
  <li><strong>Is it bounded?</strong> Every loop has a limit, every allocation has a check,
  every parser rejects rather than overruns.</li>
  <li><strong>Does the documentation still match?</strong> If the change makes a sentence in
  <code>README.md</code> or <code>docs/</code> false, fix the sentence in the same change.</li>
</ol>

<h2 id="reporting-issues">Reporting an issue</h2>

<p>
  Include the boot transcript. Every subsystem prints an <code>OK</code> line as it comes up,
  so the last line before the failure is usually the answer.
</p>

<pre><code class="language-text">What you did:
  bash scripts/run.sh with BEDROCK_NIC=e1000

What you expected:
  OK arp-reply ...

What happened:
  ERR arp-timeout polls=20000 frames-seen=0 receive-head=0
</code></pre>

<h2 id="documentation">Documentation contributions</h2>

<p>
  The documentation site lives in <code>docs/</code> and is generated by
  <code>docs/_tools/build_site.py</code> from <code>docs/_tools/content.py</code>. Edit the
  content, run the generator, and check the output. See
  <a href="maintenance.html">Documentation maintenance</a>.
</p>

<h2 id="what-to-work-on">What to work on</h2>

<table>
  <thead><tr><th>Area</th><th>State</th></tr></thead>
  <tbody>
    <tr><td>Scheduler</td><td>Not started — one core, one request at a time</td></tr>
    <tr><td>Live TCP</td><td>Retransmission, TIME-WAIT timer, receive buffering</td></tr>
    <tr><td>ARP reply</td><td>Request leaves, nothing returns — needs a packet-level look</td></tr>
    <tr><td>Persistent storage</td><td>Model I/O is fw_cfg or a firmware-readable volume</td></tr>
    <tr><td>Real hardware</td><td>Never tested outside QEMU</td></tr>
    <tr><td>GPU compute</td><td>Not started — GOP gives a framebuffer, not a queue</td></tr>
  </tbody>
</table>
"""

# ---------------------------------------------------------------------------
# maintenance.html
# ---------------------------------------------------------------------------
PAGES["maintenance.html"] = """
<p class="lede">
  This site is generated, not hand-written. This page explains how to change it and how to
  check that a change is correct.
</p>

<h2 id="how-it-is-built">How it is built</h2>

<pre><code class="language-text">docs/
  index.html, *.html        generated pages — do not edit by hand
  assets/site.css           the stylesheet
  assets/site.js            theme, search, TOC, copy buttons, diagrams
  assets/search-index.js    generated by the build
  _tools/content.py         the page content (HTML fragments)
  _tools/build_site.py      the generator
</code></pre>

<p>
  <code>build_site.py</code> reads <code>content.py</code> and writes every page plus the
  search index. There is no framework, no npm install and no network access: the output is
  plain HTML, one stylesheet and one script, so it opens correctly from a <code>file://</code>
  URL as well as from a web server.
</p>

<h2 id="rebuilding">Rebuilding</h2>

<pre><code class="language-sh">python3 docs/_tools/build_site.py
</code></pre>

<p>
  It is idempotent. It overwrites only the files it owns.
</p>

<h2 id="editing-a-page">Editing a page</h2>

<ol>
  <li>Open <code>docs/_tools/content.py</code>.</li>
  <li>Find the page by its key, e.g. <code>PAGES["memory.html"]</code>.</li>
  <li>Edit the HTML fragment.</li>
  <li>Run the generator.</li>
  <li>Check the page in a browser.</li>
</ol>

<p>
  The navigation is the <code>NAV</code> list at the top of the same file: a list of
  <code>(group, [(url, title), ...])</code>. Adding an entry there adds it to the sidebar, the
  breadcrumb and the search index.
</p>

<h2 id="conventions">Conventions</h2>

<ul>
  <li>Every page starts with a <code>&lt;p class="lede"&gt;</code> summary.</li>
  <li>Headings are <code>h2</code> for sections and <code>h3</code> for subsections — the table
  of contents is generated from those two levels.</li>
  <li>Code blocks carry a language class: <code>language-sh</code>, <code>language-rust</code>,
  <code>language-text</code>, <code>language-json</code>, <code>language-toml</code>.</li>
  <li>Use <code>&lt;div class="callout"&gt;</code> for a note and
  <code>&lt;div class="callout callout-warn"&gt;</code> for a warning.</li>
  <li>Use <code>&lt;div class="diagram"&gt;</code> with <code>data-detail</code> buttons for an
  interactive diagram.</li>
</ul>

<h2 id="checking">Checking a change</h2>

<pre><code class="language-sh">python3 docs/_tools/build_site.py          # rebuild
python3 docs/_tools/verify_site.py         # links, anchors, structure
</code></pre>

<p>
  <code>verify_site.py</code> checks that every internal link and anchor resolves, that every
  page has a title, a description and a lede, that the navigation covers every page, and that
  the search index is present.
</p>

<h2 id="deploying">Deploying</h2>

<p>
  The output is static files. Any static host works. GitHub Pages, from the
  <code>docs/</code> directory on <code>main</code>:
</p>

<ol>
  <li>Open the repository settings.</li>
  <li>Go to <strong>Pages</strong>.</li>
  <li>Choose <strong>Deploy from a branch</strong>.</li>
  <li>Select branch <code>main</code> and folder <code>/docs</code>.</li>
  <li>Save.</li>
</ol>

<p>
  Because every link is relative, the site also works from a subdirectory or a
  <code>file://</code> URL with no configuration.
</p>

<h2 id="keeping-it-true">Keeping it true</h2>

<div class="callout callout-warn">
  <h3>Documentation that lies is worse than none</h3>
  <p>
    When a change makes a sentence here false, fix the sentence in the same commit. The
    repository's own README has been corrected this way several times: "still outstanding: the
    NIC driver" appeared in three places and was removed from each as the driver landed.
  </p>
</div>

<ul>
  <li>Counts in the introduction — files, lines, tests, commits — are checked against the
  repository.</li>
  <li>Command names and reply formats come from <code>src/main.rs</code>.</li>
  <li>Limits and statuses come from the tests and the CI logs.</li>
  <li>If something is not finished, say so plainly.</li>
</ul>
"""

# ---------------------------------------------------------------------------
# 404.html
# ---------------------------------------------------------------------------
PAGES["404.html"] = """
<section class="notfound">
  <p class="eyebrow">404</p>
  <h1>That page is not in the documentation.</h1>
  <p class="lede">
    The link may be old, or the page may have moved. Try the search, or start from the
    introduction.
  </p>
  <div class="hero-actions">
    <a class="btn btn-primary" href="index.html">Documentation home</a>
    <button class="btn" id="search-open-404" type="button">Search the docs</button>
  </div>
</section>
"""
