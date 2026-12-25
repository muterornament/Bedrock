#![no_std]
#![no_main]

extern crate alloc;

mod allocator;
mod frames;
mod kstack;
mod serial;
mod fwcfg;
mod firmware_hw;
mod firmware_model;
mod gdt;
mod idt;
mod pic;
mod status_screen;
mod timer;
mod uefi;

use bedrock::{
    acpi,
    catalog::{self, Catalog, Entry, Kind, State},
    arp,
    dma,
    e1000,
    ethernet,
    ipv4,
    neighbour,
    net,
    sockets,
    tcp,
    udp,
    safety::{Guard, Fault},
    memory::MemorySummary,
    hardware::Inventory,
    interrupts,
    page,
    paging,
    pci,
    model::{Model, DEFAULT_MODEL, MAX_MODEL_BYTES},
    protocol::{decode_hex, parse, Command, MAX_LINE},
    qwen::{self, Qwen, Scratch},
};
use core::{alloc::Layout, arch::x86_64::{__cpuid,__cpuid_count}, ffi::c_void, fmt::Write, ptr, slice};

static mut LLM_SCRATCH: Scratch = Scratch::new();
use serial::Serial;

/// Conventional-memory regions the frame allocator will consider.
const MAX_REGIONS: usize = 64;
/// Largest single `alloc` probe the service will run.
const MAX_ALLOC_PROBE: usize = 64 * 1024;
/// PML4 the kernel installed, or 0 if it kept the firmware tables.
static mut KERNEL_CR3: u64 = 0;
/// Physical address of the ACPI root pointer, captured before the handoff.
static mut ACPI_RSDP: u64 = 0;

#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image: uefi::Handle, table: *mut uefi::SystemTable) -> usize {
    let mut uart = Serial::init();
    let _ = writeln!(uart, "Bedrock: boot stage 1");
    // Snapshot firmware driver capabilities while UEFI Boot Services are live.
    let hw = firmware_hw::survey(table);
    firmware_hw::summary(&mut uart,&hw);
    firmware_hw::display(&mut uart,&hw);
    // The configuration table belongs to firmware: read it while Boot Services
    // are still live. The ACPI tables it points at stay readable afterwards.
    ACPI_RSDP = uefi::acpi_rsdp(table).unwrap_or(0);
    let _ = writeln!(uart,"OK acpi-rsdp-source address={:#x} present={}",
        ACPI_RSDP,ACPI_RSDP != 0);
    let mut catalog = match firmware_model::discover(image,table) {
        Ok(catalog) => catalog,
        Err(error) => {
            let _ = writeln!(uart,"ERR filesystem-model {:?}",error);
            let mut c = Catalog::new(); c.truncated = true; c
        }
    };
    if catalog.len == 0 && !catalog.truncated && fwcfg_available() {
        if let Some(data) = load_fwcfg(&mut uart,table) {
            let mut e = Entry::new("FWCFG.BRQ",Kind::Transformer,data.len() as u64).unwrap();
            e.legacy = true; e.data = Some(data); e.state = State::Ready;
            catalog.push(e);
        }
    }
    let memory = match uefi::exit_boot_services(image, table) {
        Ok(memory) => memory,
        Err(status) => {
            let _ = writeln!(uart, "FATAL boot handoff status={:#x}", status);
            // Firmware may be partially shut down after a failed ExitBootServices.
            // Do not attempt any further firmware calls.
            halt();
        }
    };
    let _ = writeln!(uart, "OK boot-services-exited");
    // The firmware's descriptor tables went away with Boot Services, and only a
    // kernel-owned GDT can carry the double-fault stack the IDT refers to.
    unsafe { gdt::init() };
    let _ = writeln!(uart,"OK gdt-loaded code={:#x} data={:#x} tss={:#x} double-fault-stack={:#x}",
        interrupts::KERNEL_CODE,interrupts::KERNEL_DATA,interrupts::TSS_SELECTOR,gdt::double_fault_stack_top());
    unsafe { idt::init() };
    let _ = writeln!(uart,"OK idt-loaded stubs={} exceptions=32 timer-vector={} double-fault-ist={}",
        idt::handlers(),interrupts::TIMER_VECTOR,interrupts::DOUBLE_FAULT_IST);
    unsafe { pic::remap(interrupts::IRQ_BASE,interrupts::IRQ_BASE + 8) };
    let _ = writeln!(uart,"OK pic-remapped master={:#x} slave={:#x}",interrupts::IRQ_BASE,interrupts::IRQ_BASE + 8);
    match unsafe { timer::program(timer::FREQUENCY) } {
        Some(divisor) => {
            unsafe { pic::unmask_only(0) };
            let _ = writeln!(uart,"OK pit-programmed hz={} divisor={} irq0=unmasked master-mask={:#x}",
                timer::FREQUENCY,divisor,unsafe { pic::mask(true) });
        }
        None => { let _ = writeln!(uart,"ERR pit-rate-unsupported hz={}",timer::FREQUENCY); }
    }
    unsafe { core::arch::asm!("sti", options(nostack)) };
    let _ = writeln!(uart,"OK interrupts-enabled timer-vector={}",interrupts::TIMER_VECTOR);
    // Take over the conventional memory the firmware reported. The heap needs
    // one contiguous range, which the intrusive frame list cannot promise, so
    // it is carved out first and its region is added as a remainder instead.
    let mut regions = [page::Region::empty(); MAX_REGIONS];
    let mut region_count = 0;
    let visited = uefi::conventional_regions(|start,bytes| {
        if region_count < MAX_REGIONS {
            let region = page::clamp_region(page::Region::new(start,bytes),page::FRAME_FLOOR);
            if !region.is_empty() {
                regions[region_count] = region;
                region_count += 1;
            }
        }
    }).unwrap_or(0);
    // Carve the two contiguous pools first, each taking a bite out of the
    // largest region left, then hand everything else to the frame allocator.
    let mut final_regions = regions;
    let mut heap_region = page::Region::empty();
    let mut dma_region = page::Region::empty();
    if let Some((index,heap,rest)) = page::carve_heap(&final_regions[..region_count]) {
        heap_region = heap;
        final_regions[index] = rest;
    }
    if let Some((index,pool,rest)) = page::carve_dma(&final_regions[..region_count]) {
        dma_region = pool;
        final_regions[index] = rest;
    }
    let added = unsafe { frames::init(&final_regions[..region_count]) };
    let _ = writeln!(uart,"OK frames-ready regions={} visited={} frames={} bytes={}",
        region_count,visited,added,added * page::FRAME_BYTES);
    if heap_region.is_empty() {
        let _ = writeln!(uart,"ERR heap-unavailable reason=no-conventional-region");
    } else if unsafe { allocator::init(heap_region.start as usize,heap_region.bytes as usize) } {
        let _ = writeln!(uart,"OK heap-ready base={:#x} bytes={}",heap_region.start,heap_region.bytes);
    } else {
        let _ = writeln!(uart,"ERR heap-init-rejected bytes={}",heap_region.bytes);
    }
    if dma_region.is_empty() {
        let _ = writeln!(uart,"ERR dma-unavailable reason=no-conventional-region");
    } else if unsafe { DMA_POOL.init(dma_region.start,dma_region.bytes) } {
        let _ = writeln!(uart,"OK dma-ready base={:#x} bytes={}",dma_region.start,dma_region.bytes);
    } else {
        let _ = writeln!(uart,"ERR dma-init-rejected bytes={}",dma_region.bytes);
    }
    match unsafe { dma_self_test() } {
        Ok(report) => { let _ = writeln!(uart,"OK dma-self-test first={:#x} second={:#x} aligned=true",report.0,report.1); }
        Err(reason) => { let _ = writeln!(uart,"ERR dma-self-test reason={}",reason); }
    }
    tcp_self_test(&mut uart);
    sockets_self_test(&mut uart);
    match unsafe { frames::self_test(4) } {
        Ok(count) => { let _ = writeln!(uart,"OK frames-self-test frames={}",count); }
        Err(reason) => { let _ = writeln!(uart,"ERR frames-self-test reason={}",reason); }
    }
    match unsafe { allocator::report() } {
        Ok(report) => { let _ = writeln!(uart,"OK heap-self-test blocks={} free_bytes={}",report.blocks,report.free_bytes); }
        Err(error) => { let _ = writeln!(uart,"ERR heap-self-test reason={:?}",error); }
    }
    // Build the kernel's own page tables and load them. Everything so far ran on
    // the firmware tables, so a bad map is reported here rather than becoming a
    // triple fault; on any failure the firmware tables stay in place.
    let paging_ready = match unsafe { install_paging(&mut uart,&hw,heap_region) } {
        Some(pml4) => { KERNEL_CR3 = pml4; true }
        None => false,
    };
    let devices = report_acpi(&mut uart);
    DEVICES = devices;
    if paging_ready {
        map_devices(&mut uart,unsafe { KERNEL_CR3 },&devices,&hw);
        scan_pci(&mut uart,unsafe { KERNEL_CR3 },&devices);
        if let Some(network) = unsafe { NIC_DEVICE } {
            if let pci::Bar::Memory { address, .. } = network.bar {
                program_transmit(&mut uart,address);
                if program_receive(&mut uart,address) {
                    // Read the address once, after the reset, and use it for
                    // both the report and the request's source field.
                    let mac = e1000::MacAddress::from_registers(
                        unsafe { read_register(address,e1000::REGISTER_RAL0) },
                        unsafe { read_register(address,e1000::REGISTER_RAH0) },
                    );
                    let mut text = [0u8; 17];
                    let _ = writeln!(uart,"OK nic-mac-final address={}",mac.to_text(&mut text));
                    nic_loopback_probe(&mut uart,address,mac);
                    if let Some(peer) = arp_probe(&mut uart,address,mac) {
                        icmp_probe(&mut uart,address,mac,peer);
                        udp_probe(&mut uart,address,mac,peer);
                    }
                }
            }
        }
    }
    let mut guard = Guard::new();
    let thermal = thermal_supported();
    if !simd_supported() { guard.latch(Fault::CpuUnsupported); }
    let _ = writeln!(uart,"OK thermal-monitor={}",if thermal {"intel-dts-read-only"} else {"unavailable"});
    poll_safety(&mut uart,&mut guard,thermal);
    // SSE is initialized only on a CPU advertising the required instructions.
    if guard.allowed() && catalog.entries[..catalog.len].iter().flatten().any(|e| e.kind == Kind::Transformer && e.data.is_some()) {
        init_simd();
    }
    for e in catalog.entries[..catalog.len].iter_mut().flatten() {
        check_thermal(&mut uart,&mut guard,thermal);
        if e.kind == Kind::Transformer && e.state == State::Ready {
            if !guard.allowed() || e.data.and_then(|data| Qwen::parse(data).ok()).is_none() {
                e.state = State::Invalid; e.data = None;
            } else if e.legacy && e.name() != "FWCFG.BRQ" {
                let _ = writeln!(uart,"OK llm-transfer source=uefi-filesystem bytes={}",e.bytes);
            }
        }
    }
    for e in catalog.entries[..catalog.len].iter().flatten() {
        if e.state == State::Ready && e.name() != "FWCFG.BRQ" {
            let _ = writeln!(uart,"OK model-transfer source=uefi-filesystem name={} bytes={}",e.name(),e.bytes);
        }
    }
    let selected = catalog.first_ready();
    let mut self_test = None;
    if let Some(index) = selected {
        let e = catalog.get(index).unwrap();
        if e.kind == Kind::Transformer {
            let _ = writeln!(uart,"OK llm-ready model={} format=BRQ1 context={}",
                if e.legacy {"Qwen2.5-0.5B-Instruct"} else {e.name()},qwen::CONTEXT);
            // Only the legacy pinned-model route has the known-answer test.
            if e.legacy {
                let model = Qwen::parse(e.data.unwrap()).unwrap();
                let passed = qwen_boot_self_test(&model,&mut uart,&mut guard,thermal);
                let _ = writeln!(uart,"OK qwen-boot-self-test={}",if passed {"passed"} else {"failed"});
                self_test = Some(passed);
            }
        }
    }
    let visible = status_screen::show(hw.display,self_test,selected.is_some(),guard.allowed());
    let _ = writeln!(uart,"OK status-screen={}",if visible {"drawn"} else {"unavailable"});
    if paging_ready {
        // Hand the boot state to the kernel stack. The firmware stack is
        // abandoned rather than reused, which is what keeps this structure
        // valid for the rest of the run.
        let boot = Boot {
            memory,
            catalog: &catalog as *const Catalog,
            selected,
            hw: &hw as *const Inventory,
            guard,
            thermal,
        };
        let _ = writeln!(uart,"OK stack-switch top={:#x} bytes={}",kstack::stack_top(),kstack::STACK_BYTES);
        unsafe { kstack::switch(kstack::stack_top(),kernel_entry,&boot as *const Boot as *mut c_void) }
    }
    server(uart, memory, &catalog, selected, &hw, guard, thermal)
}

// Tokenized Qwen chat prompt: What is 2 + 2? Answer with a number.
// Run the actual transformer and verify the greedy token for "4" and EOS.
fn qwen_boot_self_test(model: &Qwen<'_>,uart: &mut Serial,guard: &mut Guard,thermal: bool) -> bool {
    let ids = [151644,872,198,3838,374,220,17,488,220,17,30,21806,448,264,1372,13,151645,198,151644,77091,198];
    let scratch = unsafe { &mut *ptr::addr_of_mut!(LLM_SCRATCH) };
    let mut last = None;
    for (pos,token) in ids.iter().enumerate() {
        if !poll_safety(uart,guard,thermal) { return false; }
        match model.forward_guarded(*token,pos,scratch,pos+1==ids.len(),|| poll_safety(uart,guard,thermal)) {
            Ok(t)=>last=t, Err(_)=>{ guard.latch(Fault::Computation); return false; },
        }
    }
    if last != Some(19) {return false;}
    if !poll_safety(uart,guard,thermal) { return false; }
    match model.forward_guarded(19,ids.len(),scratch,true,|| poll_safety(uart,guard,thermal)) {
        Ok(Some(t)) => qwen::is_stop(t),
        _ => { guard.latch(Fault::Computation); false }
    }
}

fn fwcfg_available() -> bool {
    if __cpuid(1).ecx & (1<<31) == 0 { return false; }
    let leaf = __cpuid(0x40000000);
    let mut name = [0u8;12];
    name[..4].copy_from_slice(&leaf.ebx.to_le_bytes());
    name[4..8].copy_from_slice(&leaf.ecx.to_le_bytes());
    name[8..].copy_from_slice(&leaf.edx.to_le_bytes());
    &name == b"TCGTCGTCGTCG" || &name[..9] == b"KVMKVMKVM"
}

unsafe fn load_fwcfg(uart: &mut Serial,table: *mut uefi::SystemTable) -> Option<&'static [u8]> {
    match fwcfg::find(b"opt/bedrock/qwen") {
        Ok(Some(file)) if file.size == qwen::MODEL_BYTES => {
            if catalog::charge(file.size as u64).unwrap_or(u64::MAX) > catalog::budget(uefi::free_memory(table).unwrap_or(0)) {
                let _ = writeln!(uart,"ERR llm-memory-limit"); return None;
            }
            let _ = writeln!(uart,"OK llm-transfer source=fwcfg bytes={}",file.size);
            match uefi::allocate_model(table,file.size) {
                Ok(addr) => match fwcfg::read(file,addr) {
                    Ok(()) => Some(slice::from_raw_parts(addr,file.size)),
                    Err(error) => {
                        uefi::free_model(table,addr,file.size);
                        let _ = writeln!(uart,"ERR llm-transfer {:?}",error);
                        None
                    }
                },
                Err(status) => { let _ = writeln!(uart,"ERR llm-allocation {:#x}",status); None }
            }
        }
        Ok(Some(_)) => { let _ = writeln!(uart,"ERR invalid-model-size"); None }
        Ok(None) => None,
        Err(error) => { let _ = writeln!(uart,"ERR fwcfg {:?}",error); None }
    }
}

fn simd_supported() -> bool {
    __cpuid(0).eax >= 1 && (__cpuid(1).edx & ((1<<24)|(1<<25)|(1<<26))) == ((1<<24)|(1<<25)|(1<<26))
}

// Intel SDM: CPUID.06H:EAX[0] enumerates the digital thermal sensor.
// Never probe unadvertised MSRs, other vendors, or virtual machines.
fn thermal_supported() -> bool {
    let cpu = __cpuid(0);
    cpu.eax >= 6 && cpu.ebx == u32::from_le_bytes(*b"Genu")
        && cpu.edx == u32::from_le_bytes(*b"ineI") && cpu.ecx == u32::from_le_bytes(*b"ntel")
        && __cpuid(1).edx & (1<<5) != 0 && __cpuid(1).ecx & (1<<31) == 0
        && __cpuid(6).eax & 1 != 0
}
fn check_thermal(uart: &mut Serial,guard: &mut Guard,thermal: bool) {
    if thermal {
        let low: u32; let high: u32;
        unsafe { core::arch::asm!("rdmsr",in("ecx") 0x19cu32,out("eax") low,out("edx") high,options(nomem,nostack)); }
        let status = (u64::from(high)<<32)|u64::from(low);
        // Thermal alert stops ALL CPU work, even if an earlier fault was latched.
        if status & ((1<<0)|(1<<2)|(1<<4)) != 0 {
            guard.observe_thermal(status);
            let _ = writeln!(uart,"FATAL safety thermal-alert cpu-halted");
            halt();
        }
    }
}
fn poll_safety(uart: &mut Serial,guard: &mut Guard,thermal: bool) -> bool {
    check_thermal(uart,guard,thermal);
    if let Some(fault) = guard.fault() {
        let _ = writeln!(uart,"ERR safety-locked reason={:?}",fault);
        return false;
    }
    true
}

unsafe fn init_simd() {
    let mut cr0: u64;
    let mut cr4: u64;
    core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
    cr0 = (cr0 & !((1 << 2) | (1 << 3))) | (1 << 1);
    core::arch::asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack));
    core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
    cr4 |= (1 << 9) | (1 << 10);
    core::arch::asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
    let mxcsr = 0x1f80u32;
    core::arch::asm!("fninit", "ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
}

fn info(uart: &mut Serial, memory: MemorySummary) {
    let cpu = __cpuid(0);
    let mut vendor = [0; 12];
    vendor[..4].copy_from_slice(&cpu.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&cpu.edx.to_le_bytes());
    vendor[8..].copy_from_slice(&cpu.ecx.to_le_bytes());
    let vendor = core::str::from_utf8(&vendor).unwrap_or("unknown");
    let _ = writeln!(
        uart,
        "OK arch=x86_64 cpu={} free_bytes={} regions={} largest_free_pages={}",
        vendor, memory.conventional_bytes(), memory.regions, memory.largest_free_region_pages
    );
}

fn cpu_features(uart: &mut Serial) {
    let max = __cpuid(0).eax;
    if max < 1 {
        let _ = writeln!(uart,"OK cpu-features=unavailable");
        return;
    }
    let leaf = __cpuid(1);
    let ext = if max >= 7 { __cpuid_count(7,0).ebx } else { 0 };
    let _ = writeln!(uart,"OK cpu-features sse2={} sse3={} sse41={} sse42={} xsave={} avx={} avx2={} avx512f={} logical-addressable={}",
        (leaf.edx>>26)&1,leaf.ecx&1,(leaf.ecx>>19)&1,(leaf.ecx>>20)&1,
        (leaf.ecx>>26)&1,(leaf.ecx>>28)&1,(ext>>5)&1,(ext>>16)&1,(leaf.ebx>>16)&255);
}

fn server(mut uart: Serial, memory: MemorySummary, catalog: &Catalog, mut selected: Option<usize>, hw: &Inventory, mut guard: Guard, thermal: bool) -> ! {
    let mut active = [0u8; MAX_MODEL_BYTES];
    active[..DEFAULT_MODEL.len()].copy_from_slice(DEFAULT_MODEL);
    let mut active_len = DEFAULT_MODEL.len();
    let mut llm = None;
    if let Some(index) = selected {
        activate(catalog.get(index).unwrap(),&mut active,&mut active_len,&mut llm);
    }
    list_models(&mut uart,catalog,selected);
    let mut candidate = [0u8; MAX_MODEL_BYTES];
    let mut line = [0u8; MAX_LINE];
    let mut len = 0;
    let mut overflow = false;
    let mut previous_cr = false;
    let mut recovery = interrupts::RecoveryPoint::EMPTY;

    let _ = writeln!(uart, "OK inference-ready protocol=BRP1");
    info(&mut uart, memory);
    let _ = write!(uart, "bedrock> ");
    loop {
        let byte = if thermal {
            // Monitor while waiting for input as well as during inference.
            loop {
                check_thermal(&mut uart,&mut guard,thermal);
                let mut received = None;
                for _ in 0..4096 {
                    if let Some(byte) = uart.try_read() { received = Some(byte); break; }
                    core::hint::spin_loop();
                }
                if let Some(byte) = received { break byte; }
            }
        } else { uart.read() };
        // Support both CRLF and LF serial clients, without a duplicate request.
        if previous_cr && byte == b'\n' {
            previous_cr = false;
            continue;
        }
        previous_cr = byte == b'\r';
        match byte {
            b'\r' | b'\n' => {
                let _ = writeln!(uart);
                if overflow {
                    let _ = writeln!(uart, "ERR line-too-long");
                } else if len != 0 {
                    // Only printable ASCII is stored by the input loop.
                    let command = core::str::from_utf8(&line[..len]).unwrap();
                    // Arm recovery for exactly one request. A recoverable fault
                    // returns here instead of halting the machine, and the
                    // request that faulted is abandoned.
                    if unsafe { idt::capture(&mut recovery) } != 0 {
                        len = 0; overflow = false; previous_cr = false;
                        let _ = writeln!(uart,"OK fault-recovered action=request-abandoned");
                        let _ = write!(uart, "bedrock> ");
                        continue;
                    }
                    let mut words = command.split_ascii_whitespace();
                    match (words.next(), words.next()) {
                        (Some("models"), None) => list_models(&mut uart,catalog,selected),
                        (Some("use"), Some(name)) if words.next().is_none() => {
                            if let Some(index) = catalog.find(name) {
                                let e = catalog.get(index).unwrap();
                                if e.state != State::Ready {
                                    let _ = writeln!(uart,"ERR model-unavailable state={}",e.state.label());
                                } else if poll_safety(&mut uart,&mut guard,thermal) {
                                    activate(e,&mut active,&mut active_len,&mut llm);
                                    selected = Some(index);
                                    let _ = writeln!(uart,"OK model-selected id={} name={} format={}",index,e.name(),e.kind.label());
                                }
                            } else { let _ = writeln!(uart,"ERR model-not-found"); }
                        }
                        (Some("safety"), None) => {
                            let _ = writeln!(uart,"OK safety={} fault={:?} thermal={}",
                                if guard.allowed() {"ready"} else {"locked"},guard.fault(),
                                if thermal {"intel-dts-read-only"} else {"unavailable"});
                        }
                        (Some("safety"), Some("stop")) if words.next().is_none() => {
                            guard.latch(Fault::OperatorStop);
                            let _ = writeln!(uart,"OK safety=locked reboot-required");
                        }
                        (Some("generate"), _) => {
                            if poll_safety(&mut uart,&mut guard,thermal) {
                                generate(&mut uart,llm.as_ref(),command,&mut guard,thermal);
                            }
                        }
                        (Some("infer"), _) if !poll_safety(&mut uart,&mut guard,thermal) => {}
                        (Some("infer"), _) if llm.is_some() => { let _ = writeln!(uart,"ERR active-model-use-generate"); }
                        (Some("model"), None) if llm.is_some() => {
                            let name = selected.and_then(|i| catalog.get(i)).map(|e| e.name()).unwrap_or("unknown");
                            let _ = writeln!(uart,"OK format=BRQ1 name={} context={}",name,qwen::CONTEXT);
                        }
                        (Some("reset"), None) => {
                            if poll_safety(&mut uart,&mut guard,thermal) {
                                llm = None; selected = None;
                                handle(&mut uart,memory,command,&mut active,&mut active_len,&mut candidate);
                            }
                        }
                        (Some("load"), _) => {
                            if poll_safety(&mut uart,&mut guard,thermal) {
                                // A malformed upload leaves the existing selection intact.
                                if let Ok(Command::Load(hex)) = parse(command) {
                                    if decode_hex(hex,&mut candidate).ok().is_some_and(|n| Model::parse(&candidate[..n]).is_ok()) {
                                        llm = None; selected = None;
                                    }
                                }
                                handle(&mut uart,memory,command,&mut active,&mut active_len,&mut candidate);
                            }
                        }
                        (Some("acpi"), None) => { report_acpi(&mut uart); }
                        (Some("mmio"), None) => mmio_report(&mut uart),
                        (Some("pci"), None) => pci_report(&mut uart),
                        (Some("paging"), None) => paging_report(&mut uart),
                        (Some("frames"), None) => frames_report(&mut uart),
                        (Some("frames"), Some(count)) => frames_test(&mut uart,count),
                        (Some("heap"), None) => heap_report(&mut uart),
                        (Some("dma"), None) => dma_report(&mut uart),
                        (Some("tcp"), None) => tcp_self_test(&mut uart),
                        (Some("neighbours"), None) => neighbours_report(&mut uart),
                        (Some("packets"), None) => packets_report(&mut uart),
                        (Some("sockets"), None) => sockets_report(&mut uart),
                        (Some("alloc"), Some(size)) if words.next().is_none() => alloc_probe(&mut uart,size),
                        (Some("ticks"), None) => {
                            let _ = writeln!(uart,"OK ticks={} millis={} hz={} divisor={}",
                                timer::ticks(),timer::millis(),timer::FREQUENCY,timer::divisor());
                        }
                        (Some("irq"), None) => {
                            let _ = writeln!(uart,"OK irq timer-vector={} master-mask={:#x} slave-mask={:#x} recovery-armed={}",
                                interrupts::TIMER_VECTOR,unsafe { pic::mask(true) },unsafe { pic::mask(false) },idt::recovery_armed());
                        }
                        (Some("fault"), Some(kind)) if words.next().is_none() => trigger(kind,&mut uart),
                        (Some("hardware"), None) => firmware_hw::devices(&mut uart,hw,false),
                        (Some("gpu"), None) => firmware_hw::devices(&mut uart,hw,true),
                        (Some("display"), None) => firmware_hw::display(&mut uart,hw),
                        (Some("cpu"), None) => cpu_features(&mut uart),
                        (Some("backend"), None | Some("cpu")) if words.next().is_none() => {
                            let _ = writeln!(uart,"OK backend=cpu-sse2 gpu-compute=unavailable");
                        }
                        (Some("backend"), Some("gpu")) if words.next().is_none() => {
                            let _ = writeln!(uart,"ERR gpu-compute-unavailable reason=uefi-gop-is-display-only");
                        }
                        _ => handle(&mut uart, memory, command, &mut active, &mut active_len, &mut candidate),
                    }
                }
                len = 0;
                overflow = false;
                let _ = write!(uart, "bedrock> ");
            }
            8 | 127 if !overflow => len = len.saturating_sub(1),
            32..=126 | 9 if !overflow => {
                if let Some(slot) = line.get_mut(len) {
                    *slot = byte;
                    len += 1;
                } else {
                    overflow = true;
                }
            }
            _ => {}
        }
    }
}

fn list_models(uart: &mut Serial,catalog: &Catalog,selected: Option<usize>) {
    let _ = writeln!(uart,"OK models count={} truncated={} active={:?}",catalog.len,catalog.truncated,selected);
    for (id,e) in catalog.entries[..catalog.len].iter().enumerate() {
        let e = e.as_ref().unwrap();
        let _ = writeln!(uart,"OK model-entry id={} name={} format={} state={} bytes={}",id,e.name(),e.kind.label(),e.state.label(),e.bytes);
    }
}
fn activate(e: &Entry,active: &mut [u8;MAX_MODEL_BYTES],len: &mut usize,llm: &mut Option<Qwen<'static>>) {
    let data = e.data.unwrap();
    match e.kind {
        Kind::Dense => {
            *llm = None; active[..data.len()].copy_from_slice(data); *len = data.len();
        }
        Kind::Transformer => { *llm = Qwen::parse(data).ok(); }
        Kind::Unsupported => {}
    }
}

fn handle(
    uart: &mut Serial,
    memory: MemorySummary,
    line: &str,
    active: &mut [u8; MAX_MODEL_BYTES],
    active_len: &mut usize,
    candidate: &mut [u8; MAX_MODEL_BYTES],
) {
    match parse(line) {
        Ok(Command::Help) => {
            let _ = writeln!(uart, "OK commands=help,info,model,infer <i8...>,load <BRM1 hex>,reset,generate <count> <token ids...>,models,use <id|name>,safety [stop],hardware,gpu,display,cpu,backend [cpu|gpu]");
        }
        Ok(Command::Info) => info(uart, memory),
        Ok(Command::Model) => {
            let model = Model::parse(&active[..*active_len]).unwrap();
            let _ = writeln!(uart, "OK format=BRM1 inputs={} hidden={} outputs={} bytes={}",
                model.inputs(), model.hidden(), model.outputs(), *active_len);
        }
        Ok(Command::Infer { values, len }) => {
            let model = Model::parse(&active[..*active_len]).unwrap();
            match model.predict(&values[..len]) {
                Ok(prediction) => {
                    let _ = write!(uart, "OK class={} scores=", prediction.class);
                    for (i, score) in prediction.scores[..prediction.len].iter().enumerate() {
                        if i != 0 { let _ = write!(uart, ","); }
                        let _ = write!(uart, "{}", score);
                    }
                    let _ = writeln!(uart);
                }
                Err(error) => { let _ = writeln!(uart, "ERR inference {:?}", error); }
            }
        }
        Ok(Command::Load(hex)) => {
            // Validate in a separate buffer. An invalid upload never overwrites
            // the currently running model.
            match decode_hex(hex, candidate) {
                Ok(size) => match Model::parse(&candidate[..size]) {
                    Ok(_) => {
                        active[..size].copy_from_slice(&candidate[..size]);
                        *active_len = size;
                        let _ = writeln!(uart, "OK model-loaded bytes={}", size);
                    }
                    Err(error) => { let _ = writeln!(uart, "ERR model {:?}", error); }
                }
                Err(error) => { let _ = writeln!(uart, "ERR request {:?}", error); }
            }
        }
        Ok(Command::Reset) => {
            active[..DEFAULT_MODEL.len()].copy_from_slice(DEFAULT_MODEL);
            *active_len = DEFAULT_MODEL.len();
            let _ = writeln!(uart, "OK model-reset");
        }
        Err(error) => { let _ = writeln!(uart, "ERR request {:?}", error); }
    }
}

fn generate(uart: &mut Serial, model: Option<&Qwen<'_>>, command: &str,guard: &mut Guard,thermal: bool) {
    let Some(model) = model else { let _ = writeln!(uart, "ERR llm-not-loaded"); return; };
    let mut args = command.split_ascii_whitespace().skip(1);
    let Some(count) = args.next().and_then(|a| a.parse::<usize>().ok()) else {
        let _ = writeln!(uart, "ERR generation-count"); return;
    };
    let mut input = [0u32; qwen::CONTEXT];
    let mut len = 0;
    for arg in args {
        let Some(token) = arg.parse::<u32>().ok().filter(|&t| (t as usize) < qwen::VOCAB) else {
            let _ = writeln!(uart, "ERR generation-token"); return;
        };
        if len == input.len() { let _ = writeln!(uart, "ERR generation-context"); return; }
        input[len] = token;
        len += 1;
    }
    if len == 0 || count == 0 || count > qwen::CONTEXT - len {
        let _ = writeln!(uart, "ERR generation-context"); return;
    }
    // Single-threaded serial server, only one generation at a time. A new
    // request overwrites all KV cache entries it can attend to.
    let scratch = unsafe { &mut *ptr::addr_of_mut!(LLM_SCRATCH) };
    let mut next = 0;
    for (pos, &token) in input[..len].iter().enumerate() {
        match model.forward_guarded(token, pos, scratch, pos + 1 == len,|| poll_safety(uart,guard,thermal)) {
            Ok(Some(t)) => next = t,
            Ok(None) => {}
            Err(error) => { guard.latch(Fault::Computation); let _ = writeln!(uart, "ERR generation {:?}; safety-locked", error); return; }
        }
        let _ = writeln!(uart, "OK prefill {}/{}",pos+1,len);
    }
    let mut generated = 0;
    for i in 0..count {
        if qwen::is_stop(next) { break; }
        let _ = writeln!(uart, "OK token={}", next);
        generated += 1;
        if i + 1 == count { break; }
        match model.forward_guarded(next, len + i, scratch, true,|| poll_safety(uart,guard,thermal)) {
            Ok(Some(t)) => next = t,
            _ => { guard.latch(Fault::Computation); let _ = writeln!(uart, "ERR generation-forward safety-locked"); return; }
        }
    }
    let _ = writeln!(uart, "OK generation-done count={}", generated);
}

fn frames_report(uart: &mut Serial) {
    let stats = frames::stats();
    let _ = writeln!(uart,"OK frames total={} used={} free={} total_bytes={} free_bytes={}",
        stats.total,stats.used,stats.free,stats.total_bytes,stats.free_bytes);
}

/// `frames test` takes four frames; `frames <n>` takes n, between 1 and 16.
fn frames_test(uart: &mut Serial,count: &str) {
    let wanted = if count == "test" {
        4
    } else {
        match count.parse::<u64>() {
            Ok(value) if (1..=frames::MAX_TEST_FRAMES as u64).contains(&value) => value,
            _ => { let _ = writeln!(uart,"ERR request frame-count"); return; }
        }
    };
    match unsafe { frames::self_test(wanted) } {
        Ok(verified) => { let _ = writeln!(uart,"OK frames-test verified={} released={}",verified,verified); }
        Err(reason) => { let _ = writeln!(uart,"ERR frames-test reason={}",reason); }
    }
}

/// Take two aligned chunks from the device pool and check them.
///
/// The pool is the one place a device will read from by physical address, so
/// the property worth proving is that what it hands out is aligned and
/// distinct — a ring whose base is off by sixteen bytes is a device that reads
/// a descriptor straddling two of them.
unsafe fn dma_self_test() -> Result<(u64, u64), &'static str> {
    let pool = &mut *ptr::addr_of_mut!(DMA_POOL);
    if !pool.is_ready() {
        return Err("no-pool");
    }
    let first = pool.allocate(4096,4096).ok_or("first-refused")?;
    let second = pool.allocate(4096,4096).ok_or("second-refused")?;
    if first % 4096 != 0 || second % 4096 != 0 {
        return Err("misaligned");
    }
    if first == second || first + 4096 > second {
        return Err("overlap");
    }
    Ok((first, second))
}

fn packets_report(uart: &mut Serial) {
    let counts = unsafe { PACKETS };
    let _ = writeln!(uart,"OK packets seen={} arp={} icmp={} udp={} tcp={} other={} foreign={}",
        counts.seen,counts.arp,counts.icmp,counts.udp,counts.tcp,counts.other,counts.foreign);
}

/// Walk the endpoint table through bind, match, narrow, miss and close.
///
/// Pure logic: no device and no peer. It runs on every boot because the
/// matching rule is the part of a stack that quietly sends one peer's data to
/// another, and that is worth exercising every time rather than only in a test
/// binary.
fn socket_state_name(state: sockets::State) -> &'static str {
    match state {
        sockets::State::Closed => "Closed",
        sockets::State::Bound => "Bound",
        sockets::State::Connected => "Connected",
    }
}

fn sockets_self_test(uart: &mut Serial) {
    const PEER: [u8; 4] = [10, 0, 2, 2];
    const STRANGER: [u8; 4] = [10, 0, 2, 99];
    let table = unsafe { &mut *ptr::addr_of_mut!(ENDPOINTS) };
    let mut steps = 0;

    let Some(listening) = table.bind(53) else {
        let _ = writeln!(uart,"ERR sockets-self-test reason=bind-refused");
        return;
    };
    steps += 1;
    let _ = writeln!(uart,"OK sockets-step step={} name=bind state={}",steps,
        table.get(listening).map(|e| socket_state_name(e.state)).unwrap_or("Closed"));

    let matched = table.dispatch(PEER,40000,53) == Some(listening);
    steps += 1;
    let _ = writeln!(uart,"OK sockets-step step={} name=dispatch-bound matched={}",steps,matched);

    let Some(connected) = table.bind(49152) else {
        let _ = writeln!(uart,"ERR sockets-self-test reason=second-bind-refused");
        return;
    };
    table.connect(connected,PEER,53);
    steps += 1;
    let _ = writeln!(uart,"OK sockets-step step={} name=connect state={}",steps,
        table.get(connected).map(|e| socket_state_name(e.state)).unwrap_or("Closed"));

    let exact = table.dispatch(PEER,53,49152) == Some(connected);
    steps += 1;
    let _ = writeln!(uart,"OK sockets-step step={} name=dispatch-exact matched={}",steps,exact);

    let refused = table.dispatch(STRANGER,53,49152).is_none();
    steps += 1;
    let _ = writeln!(uart,"OK sockets-step step={} name=dispatch-stranger refused={}",steps,refused);

    table.close(connected);
    steps += 1;
    let report = table.report();
    let _ = writeln!(uart,"OK sockets-step step={} name=close open={}",steps,report.open);

    let _ = writeln!(uart,"OK sockets-self-test steps={} open={} matches={} misses={}",
        steps,report.open,report.matches,report.misses);
}

fn sockets_report(uart: &mut Serial) {
    let table = unsafe { &*ptr::addr_of!(ENDPOINTS) };
    let report = table.report();
    let _ = writeln!(uart,"OK sockets open={} bound={} connected={} binds={} matches={} misses={}",
        report.open,report.bound,report.connected,report.binds,report.matches,report.misses);
    let mut index = 0;
    while index < sockets::ENDPOINTS {
        if let Some(endpoint) = table.get(index) {
            let _ = writeln!(uart,"OK socket index={} local-port={} remote={}.{}.{}.{}:{} state={} received={}",
                index,endpoint.local_port,
                endpoint.remote_ip[0],endpoint.remote_ip[1],endpoint.remote_ip[2],endpoint.remote_ip[3],
                endpoint.remote_port,socket_state_name(endpoint.state),endpoint.received);
        }
        index += 1;
    }
}

fn neighbours_report(uart: &mut Serial) {
    let cache = unsafe { &*ptr::addr_of!(NEIGHBOURS) };
    let report = cache.report();
    let _ = writeln!(uart,"OK neighbours entries={} inserts={} hits={} misses={} evictions={} expiries={}",
        report.entries,report.inserts,report.hits,report.misses,report.evictions,report.expiries);
    let mut index = 0;
    while let Some((ip,mac,age)) = cache.get(index) {
        let mut text = [0u8; 17];
        let _ = writeln!(uart,"OK neighbour ip={}.{}.{}.{} mac={} age={}",
            ip[0],ip[1],ip[2],ip[3],e1000::MacAddress(mac).to_text(&mut text),age);
        index += 1;
    }
}

fn tcp_action_name(action: tcp::Action) -> &'static str {
    match action {
        tcp::Action::None => "none",
        tcp::Action::Send { .. } => "send",
        tcp::Action::Established => "established",
        tcp::Action::Reset => "reset",
        tcp::Action::Closed => "closed",
    }
}

/// Walk a connection through an open, some data and a close.
///
/// This drives the state machine with hand-built segments, so it needs no
/// device and no peer. It is here because the two things that break a TCP
/// implementation are the wrap-around of sequence numbers and the conditions on
/// the transitions, and both are worth exercising on every boot rather than
/// only in a test binary.
fn tcp_self_test(uart: &mut Serial) {
    let mut connection = tcp::Connection::new(49152,80,1000);
    let mut steps = 0;
    let mut record = |uart: &mut Serial, name: &'static str, action: tcp::Action, state: tcp::State| {
        steps += 1;
        let _ = writeln!(uart,"OK tcp-step step={} name={} state={:?} action={}",
            steps,name,state,tcp_action_name(action));
    };

    let action = connection.open();
    record(uart,"open",action,connection.state);

    let syn_ack = tcp::Segment {
        source_port: 80, destination_port: 49152, sequence: 5000, acknowledgement: 1001,
        flags: tcp::FLAG_SYN | tcp::FLAG_ACK, window: 8192, payload_offset: 0, payload_bytes: 0,
    };
    let action = connection.on_segment(&syn_ack);
    record(uart,"syn-ack",action,connection.state);

    let data = tcp::Segment {
        source_port: 80, destination_port: 49152, sequence: 5001, acknowledgement: 1001,
        flags: tcp::FLAG_ACK | tcp::FLAG_PSH, window: 8192, payload_offset: 0, payload_bytes: 10,
    };
    let action = connection.on_segment(&data);
    record(uart,"data",action,connection.state);

    let action = connection.close();
    record(uart,"close",action,connection.state);

    let fin_ack = tcp::Segment {
        source_port: 80, destination_port: 49152, sequence: 5011, acknowledgement: 1002,
        flags: tcp::FLAG_ACK, window: 8192, payload_offset: 0, payload_bytes: 0,
    };
    let action = connection.on_segment(&fin_ack);
    record(uart,"fin-ack",action,connection.state);

    let fin = tcp::Segment {
        source_port: 80, destination_port: 49152, sequence: 5011, acknowledgement: 1002,
        flags: tcp::FLAG_FIN | tcp::FLAG_ACK, window: 8192, payload_offset: 0, payload_bytes: 0,
    };
    let action = connection.on_segment(&fin);
    record(uart,"fin",action,connection.state);

    let _ = writeln!(uart,"OK tcp-self-test steps={} final={:?} receive-next={} send-next={}",
        steps,connection.state,connection.receive_next,connection.send_next);
}

fn dma_report(uart: &mut Serial) {
    let pool = unsafe { &*ptr::addr_of!(DMA_POOL) };
    let _ = writeln!(uart,"OK dma ready={} base={:#x} bytes={} used={} available={} peak={} allocations={} failures={}",
        pool.is_ready(),pool.base(),pool.size(),pool.used(),pool.available(),pool.peak(),pool.allocations(),pool.failures());
}

fn heap_report(uart: &mut Serial) {
    let stats = allocator::stats();
    let _ = writeln!(uart,"OK heap ready={} bytes={} allocated={} available={} peak={} blocks={} allocations={} failures={}",
        stats.ready,stats.size,stats.allocated,stats.available,stats.peak,stats.blocks,stats.allocations,stats.failures);
}

/// Allocate through the global allocator, fill it, read it back and release it,
/// reporting the heap's live bytes at each step.
fn alloc_probe(uart: &mut Serial,size: &str) {
    let bytes = match size.parse::<usize>() {
        Ok(value) if value != 0 && value <= MAX_ALLOC_PROBE => value,
        _ => { let _ = writeln!(uart,"ERR request size"); return; }
    };
    let layout = match Layout::from_size_align(bytes,16) {
        Ok(layout) => layout,
        Err(_) => { let _ = writeln!(uart,"ERR request size"); return; }
    };
    let before = allocator::stats();
    let pointer = unsafe { alloc::alloc::alloc(layout) };
    if pointer.is_null() {
        let _ = writeln!(uart,"ERR alloc unavailable bytes={}",bytes);
        return;
    }
    unsafe { ptr::write_bytes(pointer,0x5a,bytes) };
    let mut verified = true;
    for index in 0..bytes {
        if unsafe { ptr::read_volatile(pointer.add(index)) } != 0x5a { verified = false; break; }
    }
    let address = pointer as u64;
    let during = allocator::stats();
    unsafe { alloc::alloc::dealloc(pointer,layout) };
    let after = allocator::stats();
    let _ = writeln!(uart,"OK alloc bytes={} address={:#x} verified={} allocated={}->{}->{}",
        bytes,address,verified,before.allocated,during.allocated,after.allocated);
}

/// Device windows the ACPI tables describe, in physical addresses.
#[derive(Clone, Copy, Default)]
struct Devices {
    local_apic: u64,
    io_apic: u64,
    mcfg_base: u64,
    mcfg_bytes: u64,
    mcfg_start_bus: u8,
    mcfg_end_bus: u8,
}

impl Devices {
    const fn empty() -> Self {
        Devices {
            local_apic: 0,
            io_apic: 0,
            mcfg_base: 0,
            mcfg_bytes: 0,
            mcfg_start_bus: 0,
            mcfg_end_bus: 0,
        }
    }
}

/// What the ACPI walk found, kept for the `pci` command.
static mut DEVICES: Devices = Devices::empty();

/// Most configuration-space entries one report will print.
const MAX_PCI_PRINT: usize = 16;

/// One physical window whose pages were marked uncached.
#[derive(Clone, Copy)]
struct Window {
    base: u64,
    bytes: u64,
}

impl Window {
    const fn empty() -> Self {
        Window { base: 0, bytes: 0 }
    }
}

/// Windows the kernel marked uncached, for the `mmio` command.
const MAX_WINDOWS: usize = 8;
static mut WINDOWS: [Window; MAX_WINDOWS] = [Window::empty(); MAX_WINDOWS];
static mut WINDOW_COUNT: usize = 0;

fn note_window(windows: &mut [Window], count: &mut usize, base: u64, bytes: u64) {
    if base == 0 || bytes == 0 || *count >= windows.len() {
        return;
    }
    windows[*count] = Window { base, bytes };
    *count += 1;
}

/// Mark every device window uncached, then drop the stale translations.
///
/// Device registers must not be cached: a cached read returns stale status and
/// a cached write can be coalesced or dropped entirely. The identity map is
/// writable and cacheable, which is correct for RAM and wrong for a NIC, so the
/// pages covering each device window are adjusted in place.
fn map_devices(uart: &mut Serial, pml4: u64, devices: &Devices, hw: &Inventory) {
    let mut windows = [Window::empty(); MAX_WINDOWS];
    let mut count = 0;
    note_window(&mut windows,&mut count,devices.local_apic,4096);
    note_window(&mut windows,&mut count,devices.io_apic,4096);
    note_window(&mut windows,&mut count,devices.mcfg_base,devices.mcfg_bytes);
    if let Some(display) = hw.display {
        note_window(&mut windows,&mut count,display.framebuffer_base,display.framebuffer_size as u64);
    }

    let mut marked = 0usize;
    for window in windows[..count].iter() {
        match unsafe { paging::map_uncached(pml4,window.base,window.bytes) } {
            Ok(pages) => marked += pages,
            Err(error) => { let _ = writeln!(uart,"ERR mmio base={:#x} bytes={} {:?}",window.base,window.bytes,error); }
        }
    }
    unsafe {
        paging::reload(pml4);
        WINDOWS = windows;
        WINDOW_COUNT = count;
    }
    let _ = writeln!(uart,"OK mmio windows={} pages={} flushed=true",count,marked);
    for window in windows[..count].iter() {
        let uncached = unsafe { paging::is_uncached(pml4,window.base) };
        let _ = writeln!(uart,"OK mmio window base={:#x} bytes={} uncached={}",window.base,window.bytes,uncached);
    }
}

/// The first Ethernet controller the scan found.
#[derive(Clone, Copy)]
struct NetworkDevice {
    address: pci::Address,
    vendor: u16,
    device: u16,
    interface: u8,
    bar: pci::Bar,
}

/// How much of the bus one scan covered.
#[derive(Clone, Copy, Default)]
struct PciScan {
    buses: u16,
    devices: usize,
    functions: usize,
    printed: usize,
    network: Option<NetworkDevice>,
}

/// Read one 32-bit configuration register through the MCFG window.
///
/// # Safety
/// The window must be mapped and uncached, and `address` must name a real
/// function.
unsafe fn config_word(base: u64, address: pci::Address, register: u16) -> Option<u32> {
    let offset = address.offset(register)?;
    Some(core::ptr::read_volatile((base + offset) as *const u32))
}

/// Walk every bus the MCFG table describes and report what answers.
///
/// An absent function answers with all ones, so presence is decided by the
/// vendor ID rather than by a read succeeding. Functions above zero are only
/// probed when the device advertises them, which is what keeps this from being
/// eight times more reads than it needs to be.
fn scan_pci(uart: &mut Serial, pml4: u64, devices: &Devices) -> PciScan {
    let mut scan = PciScan::default();
    if devices.mcfg_base == 0 || devices.mcfg_bytes == 0 {
        let _ = writeln!(uart,"ERR pci-window absent");
        return scan;
    }
    if devices.mcfg_end_bus < devices.mcfg_start_bus {
        let _ = writeln!(uart,"ERR pci-window bus-range start={} end={}",
            devices.mcfg_start_bus,devices.mcfg_end_bus);
        return scan;
    }
    // Never touch the window unless the page tables say it is there: a stray
    // read would fault rather than report a missing device.
    if unsafe { paging::translate(pml4,devices.mcfg_base) } == paging::Mapping::Missing {
        let _ = writeln!(uart,"ERR pci-window unmapped base={:#x}",devices.mcfg_base);
        return scan;
    }
    let _ = writeln!(uart,"OK pci-window base={:#x} bytes={} buses={}-{} uncached={}",
        devices.mcfg_base,devices.mcfg_bytes,devices.mcfg_start_bus,devices.mcfg_end_bus,
        unsafe { paging::is_uncached(pml4,devices.mcfg_base) });

    scan.buses = u16::from(devices.mcfg_end_bus) - u16::from(devices.mcfg_start_bus) + 1;
    for bus in devices.mcfg_start_bus..=devices.mcfg_end_bus {
        for device in 0..pci::DEVICES {
            let first = pci::Address::new(bus,device,0);
            let Some(word) = (unsafe { config_word(devices.mcfg_base,first,pci::REGISTER_ID) }) else { continue };
            if !pci::present(pci::vendor_id(word)) { continue; }
            let header = unsafe { config_word(devices.mcfg_base,first,pci::REGISTER_HEADER) }.unwrap_or(0);
            let functions = if pci::multifunction(header) { pci::FUNCTIONS } else { 1 };
            for function in 0..functions {
                let address = pci::Address::new(bus,device,function);
                let Some(id) = (unsafe { config_word(devices.mcfg_base,address,pci::REGISTER_ID) }) else { continue };
                if !pci::present(pci::vendor_id(id)) { continue; }
                scan.functions += 1;
                let class = unsafe { config_word(devices.mcfg_base,address,pci::REGISTER_CLASS) }
                    .map(pci::class).unwrap_or_default();
                let header_word = unsafe { config_word(devices.mcfg_base,address,pci::REGISTER_HEADER) }.unwrap_or(0);
                // Remember the first Ethernet controller and the window its
                // first base address register points at.
                if scan.network.is_none() && pci::is_ethernet(class) {
                    let low = unsafe { config_word(devices.mcfg_base,address,pci::REGISTER_BAR0) }.unwrap_or(0);
                    // A 64-bit base address keeps its upper half in the next
                    // register, so the low word has to be decoded twice: once to
                    // learn the width, once with the high half filled in.
                    let high = match pci::bar(low,0) {
                        pci::Bar::Memory { wide: true, .. } => unsafe {
                            config_word(devices.mcfg_base,address,pci::REGISTER_BAR0 + 4)
                        }.unwrap_or(0),
                        _ => 0,
                    };
                    scan.network = Some(NetworkDevice {
                        address,
                        vendor: pci::vendor_id(id),
                        device: pci::device_id(id),
                        interface: class.interface,
                        bar: pci::bar(low,high),
                    });
                }
                if scan.printed < MAX_PCI_PRINT {
                    scan.printed += 1;
                    let _ = writeln!(uart,"OK pci-device address={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} class={:02x}/{:02x} interface={:02x} header={}",
                        address.bus,address.device,address.function,
                        pci::vendor_id(id),pci::device_id(id),
                        class.base,class.subclass,class.interface,pci::header_type(header_word));
                }
            }
            scan.devices += 1;
        }
    }
    let _ = writeln!(uart,"OK pci-scan buses={} start={} end={} devices={} functions={} printed={}",
        scan.buses,devices.mcfg_start_bus,devices.mcfg_end_bus,scan.devices,scan.functions,scan.printed);

    // A network controller is only useful once its register window is mapped
    // and marked uncached; until then every read of it would be a guess.
    unsafe { NIC_DEVICE = scan.network };
    let Some(network) = scan.network else {
        let _ = writeln!(uart,"OK pci-network absent");
        return scan;
    };
    let (kind, bar_address) = match network.bar {
        pci::Bar::Empty => ("empty", 0u64),
        pci::Bar::Io { address } => ("io", u64::from(address)),
        pci::Bar::Memory { address, .. } => ("memory", address),
    };
    let mut mapped = false;
    if bar_address != 0 {
        match unsafe { paging::map_uncached(pml4,bar_address,4096) } {
            Ok(pages) if pages > 0 => {
                unsafe { paging::reload(pml4) };
                mapped = true;
            }
            Ok(_) => {}
            Err(error) => { let _ = writeln!(uart,"ERR pci-network bar={:#x} {:?}",bar_address,error); }
        }
    }
    let _ = writeln!(uart,"OK pci-network address={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} interface={:02x} bar={} bar-address={:#x} mapped={}",
        network.address.bus,network.address.device,network.address.function,
        network.vendor,network.device,network.interface,kind,bar_address,mapped);
    if mapped {
        report_mac(uart,network.vendor,network.device,bar_address);
    }
    scan
}

/// Most times the reset poll will look before giving up.
const RESET_POLL_LIMIT: usize = 10_000;
/// Set once the controller has been reset, so a second scan does not repeat it.
static mut NIC_RESET_DONE: bool = false;
/// The controller the scan found, kept for the transmit setup.
static mut NIC_DEVICE: Option<NetworkDevice> = None;
/// Set once the controller has been reset and its address read back, which is
/// the only state in which programming its rings is safe.
static mut NIC_TX_READY: bool = false;
/// Most times the receive poll will look before giving up.
const ARP_POLL_LIMIT: usize = 20_000;
/// Bytes of each receive buffer.
const RX_BUFFER_BYTES: u64 = 2048;
/// Address this kernel claims for itself on QEMU's user-mode network.
const GUEST_IP: [u8; 4] = [10, 0, 2, 15];
/// The gateway that network answers for, which is the point of asking.
const GATEWAY_IP: [u8; 4] = [10, 0, 2, 2];
/// Identifier carried in the echo request and expected in the reply.
const ICMP_IDENTIFIER: u16 = 0x0bed;
/// Payload of the echo request.
const ICMP_PAYLOAD: &[u8; 7] = b"bedrock";
/// Transmit ring the driver programmed, or 0 before it is set up.
static mut NIC_TX_RING: u64 = 0;
/// Next transmit slot to fill.
static mut NIC_TX_SLOT: u32 = 1;
/// Receive ring the driver programmed, or 0 before it is set up.
static mut NIC_RX_RING: u64 = 0;
/// Most times the transmit poll will look before giving up.
const TX_POLL_LIMIT: usize = 100_000;
/// Bytes of descriptor ring the driver allocates: one page holds it twice over.
const TX_RING_BYTES: u64 = (net::TX_DESCRIPTORS * net::DESCRIPTOR_BYTES) as u64;
/// Bytes of frame buffer handed to the device.
const TX_BUFFER_BYTES: u64 = 2048;
/// Length of the frame the self-test sends.
const TX_FRAME_BYTES: u16 = 60;

/// Local ports and the peers allowed to reach them.
static mut ENDPOINTS: sockets::Table = sockets::Table::new();
/// What has arrived on the wire, by kind.
#[derive(Clone, Copy)]
struct Packets {
    seen: u64,
    arp: u64,
    icmp: u64,
    udp: u64,
    tcp: u64,
    other: u64,
    foreign: u64,
}

impl Packets {
    const fn empty() -> Self {
        Packets { seen: 0, arp: 0, icmp: 0, udp: 0, tcp: 0, other: 0, foreign: 0 }
    }
}

static mut PACKETS: Packets = Packets::empty();
/// Resolved hardware addresses, so an address is not asked for twice.
static mut NEIGHBOURS: neighbour::Cache = neighbour::Cache::new();
/// Contiguous memory for descriptor rings, which a device walks by physical
/// address and which the frame allocator cannot promise to keep in one piece.
static mut DMA_POOL: dma::Pool = dma::Pool::empty();

/// Write one 32-bit device register in a mapped window.
///
/// # Safety
/// `base` must be the device's register window, mapped and uncached, and
/// `offset` must name a register that is safe to write.
unsafe fn write_register(base: u64, offset: u16, value: u32) {
    core::ptr::write_volatile((base + u64::from(offset)) as *mut u32, value);
}

/// Reset the controller and wait, with a bound, for it to finish.
///
/// This is the first write the kernel makes to a device, so it is guarded twice:
/// it only runs once the station address has been read back correctly, which is
/// the only evidence the window really belongs to this device, and the poll is
/// bounded so a controller that never finishes costs a message rather than the
/// machine.
fn reset_controller(uart: &mut Serial, base: u64) {
    let control = unsafe { read_register(base,e1000::REGISTER_CTRL) };
    unsafe { write_register(base,e1000::REGISTER_CTRL,control | e1000::CTRL_RESET) };
    let mut polls = 0;
    let mut cleared = false;
    while polls < RESET_POLL_LIMIT {
        polls += 1;
        let value = unsafe { read_register(base,e1000::REGISTER_CTRL) };
        if value & e1000::CTRL_RESET == 0 {
            cleared = true;
            break;
        }
    }
    if cleared {
        let _ = writeln!(uart,"OK nic-reset cleared=true polls={}",polls);
    } else {
        let _ = writeln!(uart,"ERR nic-reset cleared=false polls={} reason=timeout",polls);
    }
}

/// Program the receive ring and enable the receiver.
///
/// Every descriptor gets a buffer of its own from the contiguous pool, because
/// the controller writes into them by physical address. All but the last slot
/// are handed over by pointing the tail one past the last usable descriptor,
/// which is how the device is told where the ring ends.
fn program_receive(uart: &mut Serial, base: u64) -> bool {
    let pool = unsafe { &mut *ptr::addr_of_mut!(DMA_POOL) };
    let ring_bytes = (net::RX_DESCRIPTORS * net::DESCRIPTOR_BYTES) as u64;
    let Some(ring) = pool.allocate(ring_bytes,16) else {
        let _ = writeln!(uart,"ERR nic-rx ring-unavailable");
        return false;
    };
    unsafe { ptr::write_bytes(ring as *mut u8,0,ring_bytes as usize) };
    for index in 0..net::RX_DESCRIPTORS {
        let Some(buffer) = pool.allocate(RX_BUFFER_BYTES,16) else {
            let _ = writeln!(uart,"ERR nic-rx buffer-unavailable index={}",index);
            return false;
        };
        let descriptor = net::Descriptor::receive(buffer,RX_BUFFER_BYTES as u16);
        unsafe {
            ptr::write_volatile((ring + (index * net::DESCRIPTOR_BYTES) as u64) as *mut net::Descriptor,descriptor);
        }
    }
    unsafe {
        write_register(base,e1000::REGISTER_RDBAL,ring as u32);
        write_register(base,e1000::REGISTER_RDBAH,(ring >> 32) as u32);
        write_register(base,e1000::REGISTER_RDLEN,ring_bytes as u32);
        write_register(base,e1000::REGISTER_RDH,0);
        write_register(base,e1000::REGISTER_RDT,(net::RX_DESCRIPTORS - 1) as u32);
        write_register(base,e1000::REGISTER_RCTL,
            e1000::RCTL_EN | e1000::RCTL_BAM | e1000::RCTL_SECRC
                | e1000::RCTL_UPE | e1000::RCTL_MPE);
        NIC_RX_RING = ring;
    }
    // Read the ring registers back: a write that did not land looks exactly
    // like a device that never received anything.
    let rctl = unsafe { read_register(base,e1000::REGISTER_RCTL) };
    let rdbal = unsafe { read_register(base,e1000::REGISTER_RDBAL) };
    let rdlen = unsafe { read_register(base,e1000::REGISTER_RDLEN) };
    let rdt = unsafe { read_register(base,e1000::REGISTER_RDT) };
    let _ = writeln!(uart,"OK nic-rx ring={:#x} descriptors={} buffer_bytes={} enabled={}",
        ring,net::RX_DESCRIPTORS,RX_BUFFER_BYTES,rctl & e1000::RCTL_EN != 0);
    let _ = writeln!(uart,"OK nic-rx-check rctl={:#010x} rdbal={:#010x} expected={:#010x} rdlen={} rdt={}",
        rctl,rdbal,ring as u32,rdlen,rdt & 0xffff);
    true
}

/// Copy one frame into the contiguous pool and hand it to the controller.
fn send_frame(base: u64, frame: &[u8]) -> Option<usize> {
    let ring = unsafe { NIC_TX_RING };
    if ring == 0 || frame.is_empty() || frame.len() > ethernet::MIN_FRAME_BYTES {
        return None;
    }
    // Ethernet carries a 60-byte minimum once the frame check sequence is
    // excluded, and every frame this kernel builds is shorter than that: an
    // ARP request is 42 bytes, an echo is 49, a datagram is 47.
    //
    // The controller has a pad bit and it was set, but relying on it is what
    // made the first version of this fail: the transmit descriptor completed,
    // the frame never reached the other end, and nothing arrived to say so.
    // Padding here means what is transmitted is exactly what was built.
    let mut padded = [0u8; ethernet::MIN_FRAME_BYTES];
    let bytes: &[u8] = if frame.len() < ethernet::MIN_FRAME_BYTES {
        padded[..frame.len()].copy_from_slice(frame);
        &padded
    } else {
        frame
    };
    let pool = unsafe { &mut *ptr::addr_of_mut!(DMA_POOL) };
    let buffer = pool.allocate(RX_BUFFER_BYTES,16)?;
    unsafe {
        ptr::write_bytes(buffer as *mut u8,0,bytes.len());
        ptr::copy_nonoverlapping(bytes.as_ptr(),buffer as *mut u8,bytes.len());
    }
    let slot = (unsafe { NIC_TX_SLOT } as usize) % net::TX_DESCRIPTORS;
    let descriptor = net::Descriptor::transmit(buffer,bytes.len() as u16);
    unsafe {
        ptr::write_volatile((ring + (slot * net::DESCRIPTOR_BYTES) as u64) as *mut net::Descriptor,descriptor);
        NIC_TX_SLOT = ((slot + 1) % net::TX_DESCRIPTORS) as u32;
        // The doorbell: everything up to this index is now the device's.
        write_register(base,e1000::REGISTER_TDT,NIC_TX_SLOT);
    }
    Some(slot)
}

/// Whether the controller has finished with a given transmit slot.
fn transmit_done(slot: usize) -> bool {
    let ring = unsafe { NIC_TX_RING };
    if ring == 0 {
        return false;
    }
    let descriptor = unsafe {
        ptr::read_volatile((ring + (slot * net::DESCRIPTOR_BYTES) as u64) as *const net::Descriptor)
    };
    descriptor.done()
}

/// Say what a received frame is, and count it.
///
/// Returns `None` for a frame that is malformed or addressed to another
/// station. A real link carries other hosts' traffic, so that is ordinary and
/// only counted, not reported as an error.
fn classify_frame(bytes: &[u8], ours: [u8; 6]) -> Option<ethernet::Kind> {
    let counts = unsafe { &mut *ptr::addr_of_mut!(PACKETS) };
    counts.seen += 1;
    let (header, kind) = ethernet::classify(bytes)?;
    if !ethernet::is_for_us(&header, ours) {
        counts.foreign += 1;
        return None;
    }
    match kind {
        ethernet::Kind::Arp => counts.arp += 1,
        ethernet::Kind::Ipv4 { protocol: ethernet::PROTOCOL_ICMP } => counts.icmp += 1,
        ethernet::Kind::Ipv4 { protocol: ethernet::PROTOCOL_UDP } => counts.udp += 1,
        ethernet::Kind::Ipv4 { protocol: ethernet::PROTOCOL_TCP } => counts.tcp += 1,
        _ => counts.other += 1,
    }
    Some(kind)
}

/// Take the first descriptor the controller has filled, if any.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Format bytes as lowercase hex into `out`, returning how many were written.
fn hex_prefix(bytes: &[u8], out: &mut [u8]) -> usize {
    let mut written = 0;
    for byte in bytes {
        if written + 2 > out.len() {
            break;
        }
        out[written] = HEX_DIGITS[(byte >> 4) as usize];
        out[written + 1] = HEX_DIGITS[(byte & 0xf) as usize];
        written += 2;
    }
    written
}

fn receive_frame(base: u64) -> Option<(usize, u64, u16)> {
    let ring = unsafe { NIC_RX_RING };
    if ring == 0 {
        return None;
    }
    let start = unsafe { read_register(base,e1000::REGISTER_RDH) } as usize % net::RX_DESCRIPTORS;
    for step in 0..net::RX_DESCRIPTORS {
        let index = (start + step) % net::RX_DESCRIPTORS;
        let descriptor = unsafe {
            ptr::read_volatile((ring + (index * net::DESCRIPTOR_BYTES) as u64) as *const net::Descriptor)
        };
        if descriptor.done() {
            let length = descriptor.length.min(RX_BUFFER_BYTES as u16);
            return Some((index,descriptor.address,length));
        }
    }
    None
}

/// Ask the gateway for its hardware address and wait, with a bound, for a reply.
///
/// This is the first thing in the kernel that depends on another machine
/// answering. A transmitted frame that goes nowhere is invisible, but a reply
/// that arrives is proof the whole path works: both rings, both directions of
/// DMA, and the framing.
/// Write one PHY register through the management interface, bounded.
///
/// The interface is a command register: the write is issued and the ready bit
/// is polled. It is bounded like every other poll in this kernel.
fn phy_write(base: u64, phy: u32, register: u32, data: u16) -> bool {
    let command = (data as u32) | (register << 16) | (phy << 21) | (1 << 26);
    unsafe { write_register(base,e1000::REGISTER_MDIC,command) };
    let mut polls = 0;
    while polls < 1000 {
        polls += 1;
        if unsafe { read_register(base,e1000::REGISTER_MDIC) } & (1 << 28) != 0 {
            return true;
        }
    }
    false
}

/// Read one PHY register, bounded. Returns nothing if the interface never
/// becomes ready, rather than spinning.
fn phy_read(base: u64, phy: u32, register: u32) -> Option<u16> {
    let command = (register << 16) | (phy << 21) | (2 << 26);
    unsafe { write_register(base,e1000::REGISTER_MDIC,command) };
    let mut polls = 0;
    while polls < 1000 {
        polls += 1;
        let value = unsafe { read_register(base,e1000::REGISTER_MDIC) };
        if value & (1 << 28) != 0 {
            return Some((value & 0xffff) as u16);
        }
    }
    None
}

/// Does the receive ring work at all?
///
/// Put the PHY in loopback and send the ARP request: the controller feeds its
/// own transmission back into its own receiver. A frame that returns proves the
/// rings, the descriptors and the buffers are right, and that anything missing
/// afterwards was lost beyond the device rather than inside the driver.
fn nic_loopback_probe(uart: &mut Serial, base: u64, mac: e1000::MacAddress) -> bool {
    let Some(control) = phy_read(base,e1000::PHY_ADDRESS,e1000::PHY_CONTROL) else {
        let _ = writeln!(uart,"ERR nic-loopback reason=phy-unreadable");
        return false;
    };
    if !phy_write(base,e1000::PHY_ADDRESS,e1000::PHY_CONTROL,control | e1000::PHY_CONTROL_LOOPBACK) {
        let _ = writeln!(uart,"ERR nic-loopback reason=phy-unwritable");
        return false;
    }
    let mut frame = [0u8; arp::FRAME_BYTES];
    let sent = match arp::build_request(&mut frame,mac.0,GUEST_IP,GATEWAY_IP) {
        Some(length) => send_frame(base,&frame[..length]),
        None => None,
    };
    let mut polls = 0;
    let mut received = false;
    while sent.is_some() && polls < ARP_POLL_LIMIT {
        polls += 1;
        if let Some((index,_address,_length)) = receive_frame(base) {
            unsafe { write_register(base,e1000::REGISTER_RDT,index as u32) };
            received = true;
            break;
        }
    }
    // Always put the PHY back the way it was found.
    phy_write(base,e1000::PHY_ADDRESS,e1000::PHY_CONTROL,control);
    let _ = writeln!(uart,"OK nic-loopback control={:#06x} sent={} received={} polls={}",
        control,sent.is_some(),received,polls);
    received
}

fn arp_probe(uart: &mut Serial, base: u64, mac: e1000::MacAddress) -> Option<e1000::MacAddress> {
    let cache = unsafe { &mut *ptr::addr_of_mut!(NEIGHBOURS) };
    // Age once per resolve, so an entry that is never used eventually goes.
    cache.age();
    if let Some(found) = cache.lookup(GATEWAY_IP) {
        let mut text = [0u8; 17];
        let _ = writeln!(uart,"OK neighbour lookup ip={}.{}.{}.{} hit=true mac={}",
            GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],
            e1000::MacAddress(found).to_text(&mut text));
        return Some(e1000::MacAddress(found));
    }
    let _ = writeln!(uart,"OK neighbour lookup ip={}.{}.{}.{} hit=false",
        GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3]);

    let mut frame = [0u8; arp::FRAME_BYTES];
    let Some(length) = arp::build_request(&mut frame,mac.0,GUEST_IP,GATEWAY_IP) else {
        let _ = writeln!(uart,"ERR arp-build failed");
        return None;
    };
    // The controller keeps its own counters. They settle the question the
    // descriptor cannot: whether the frame reached the other end at all.
    let sent_before = unsafe { read_register(base,e1000::REGISTER_GPTC) };
    let received_before = unsafe { read_register(base,e1000::REGISTER_GPRC) };

    let Some(slot) = send_frame(base,&frame[..length]) else {
        let _ = writeln!(uart,"ERR arp-send unavailable");
        return None;
    };
    // Whether the request left is a separate question from whether an answer
    // came back, and the two failures look identical from the outside.
    let mut transmit_polls = 0;
    let mut transmitted = false;
    while transmit_polls < TX_POLL_LIMIT {
        transmit_polls += 1;
        if transmit_done(slot) {
            transmitted = true;
            break;
        }
    }
    let sent_after = unsafe { read_register(base,e1000::REGISTER_GPTC) };
    let tctl = unsafe { read_register(base,e1000::REGISTER_TCTL) };
    let tdh = unsafe { read_register(base,e1000::REGISTER_TDH) };
    let tdt = unsafe { read_register(base,e1000::REGISTER_TDT) };
    let _ = writeln!(uart,"OK arp-transmit slot={} done={} polls={} gptc={}->{} tctl={:#010x} tdh={} tdt={}",
        slot,transmitted,transmit_polls,sent_before,sent_after,tctl,tdh & 0xffff,tdt & 0xffff);
    let _ = writeln!(uart,"OK arp-request target={}.{}.{}.{} source={}.{}.{}.{}",
        GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],
        GUEST_IP[0],GUEST_IP[1],GUEST_IP[2],GUEST_IP[3]);

    // What the device transmits is the descriptor and the buffer it points at,
    // not what this code meant to build. Read both back and print them, so a
    // frame that is well formed in a local variable but not in DMA memory is
    // visible rather than inferred.
    {
        let ring = unsafe { NIC_TX_RING };
        let descriptor = unsafe {
            ptr::read_volatile((ring + (slot * net::DESCRIPTOR_BYTES) as u64) as *const net::Descriptor)
        };
        let mut hex = [0u8; 96];
        let mut written = 0;
        if descriptor.address != 0 && descriptor.length >= 42 {
            let bytes = unsafe { slice::from_raw_parts(descriptor.address as *const u8,42) };
            written = hex_prefix(bytes,&mut hex);
        }
        let _ = writeln!(uart,"OK arp-frame slot={} address={:#x} length={} bytes={}",
            slot,descriptor.address,descriptor.length,
            core::str::from_utf8(&hex[..written]).unwrap_or("?"));
    }

    let mut polls = 0;
    while polls < ARP_POLL_LIMIT {
        polls += 1;
        let Some((index,address,length)) = receive_frame(base) else { continue };
        // Give the descriptor straight back, so the ring does not run dry while
        // the poll is waiting.
        unsafe { write_register(base,e1000::REGISTER_RDT,index as u32) };
        if length < arp::FRAME_BYTES as u16 {
            continue;
        }
        let bytes = unsafe { slice::from_raw_parts(address as *const u8,length as usize) };
        if classify_frame(bytes,mac.0) != Some(ethernet::Kind::Arp) {
            continue;
        }
        if let Some(reply) = arp::parse_reply(bytes) {
            let mut text = [0u8; 17];
            let _ = writeln!(uart,"OK arp-reply mac={} ip={}.{}.{}.{} polls={}",
                e1000::MacAddress(reply.sender).to_text(&mut text),
                reply.sender_ip[0],reply.sender_ip[1],reply.sender_ip[2],reply.sender_ip[3],polls);
            // Remember the answer, then prove the table can hand it back.
            let cache = unsafe { &mut *ptr::addr_of_mut!(NEIGHBOURS) };
            cache.insert(GATEWAY_IP,reply.sender);
            let _ = writeln!(uart,"OK neighbour inserted ip={}.{}.{}.{} mac={}",
                GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],
                e1000::MacAddress(reply.sender).to_text(&mut text));
            if let Some(found) = cache.lookup(GATEWAY_IP) {
                let mut again = [0u8; 17];
                let _ = writeln!(uart,"OK neighbour lookup ip={}.{}.{}.{} hit=true mac={}",
                    GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],
                    e1000::MacAddress(found).to_text(&mut again));
            }
            return Some(e1000::MacAddress(reply.sender));
        }
    }
    // Nothing matched. Report whether frames arrived at all and where the
    // receive head sits, so "nothing came back" can be told apart from
    // "something came back and was not an ARP reply".
    let seen = unsafe { PACKETS }.seen;
    let rdh = unsafe { read_register(base,e1000::REGISTER_RDH) };
    let gprc = unsafe { read_register(base,e1000::REGISTER_GPRC) };
    let _ = writeln!(uart,"ERR arp-timeout polls={} frames-seen={} receive-head={} gprc={}->{}",
        polls,seen,rdh & 0xffff,received_before,gprc);
    None
}

/// Send an ICMP echo and wait, with a bound, for the peer's own stack to answer.
///
/// This is a stronger check than ARP. An ARP reply only has to be generated by
/// whatever answers the link; an echo reply means the peer parsed our IPv4
/// header, agreed its checksum was right, noticed the message was addressed to
/// it and built a reply with a valid checksum of its own.
fn icmp_probe(uart: &mut Serial, base: u64, mac: e1000::MacAddress, peer: e1000::MacAddress) {
    let mut frame = [0u8; ipv4::MIN_FRAME_BYTES + ICMP_PAYLOAD.len()];
    let Some(length) = ipv4::build_echo_request(
        &mut frame,mac.0,peer.0,GUEST_IP,GATEWAY_IP,ICMP_IDENTIFIER,1,ICMP_PAYLOAD,
    ) else {
        let _ = writeln!(uart,"ERR icmp-build failed");
        return;
    };
    if send_frame(base,&frame[..length]).is_none() {
        let _ = writeln!(uart,"ERR icmp-send unavailable");
        return;
    }
    let _ = writeln!(uart,"OK icmp-request target={}.{}.{}.{} payload={} identifier={:#06x}",
        GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],ICMP_PAYLOAD.len(),ICMP_IDENTIFIER);

    let mut polls = 0;
    while polls < ARP_POLL_LIMIT {
        polls += 1;
        let Some((index,address,length)) = receive_frame(base) else { continue };
        unsafe { write_register(base,e1000::REGISTER_RDT,index as u32) };
        if (length as usize) < ipv4::MIN_FRAME_BYTES {
            continue;
        }
        let bytes = unsafe { slice::from_raw_parts(address as *const u8,length as usize) };
        if classify_frame(bytes,mac.0)
            != Some(ethernet::Kind::Ipv4 { protocol: ethernet::PROTOCOL_ICMP })
        {
            continue;
        }
        let Some(echo) = ipv4::parse_echo_reply(bytes) else { continue };
        if echo.identifier != ICMP_IDENTIFIER {
            continue;
        }
        let _ = writeln!(uart,"OK icmp-reply from={}.{}.{}.{} sequence={} payload={} polls={}",
            echo.source[0],echo.source[1],echo.source[2],echo.source[3],
            echo.sequence,echo.payload_bytes,polls);
        return;
    }
    let _ = writeln!(uart,"ERR icmp-timeout polls={}",polls);
}

/// Build one datagram, check it the way a peer would, and hand it over.
///
/// There is no reply to wait for here: the peer this is addressed to is a name
/// server that would need an upstream to answer, and this machine has none. So
/// the datagram is validated locally instead — parsed back with the same checks
/// a receiver applies, including the pseudo-header checksum, on the exact bytes
/// about to leave — and then handed to the controller.
fn udp_probe(uart: &mut Serial, base: u64, mac: e1000::MacAddress, peer: e1000::MacAddress) {
    const PAYLOAD: &[u8; 5] = b"hello";
    const SOURCE_PORT: u16 = 49152;
    const DESTINATION_PORT: u16 = 53;
    let mut frame = [0u8; udp::MIN_FRAME_BYTES + PAYLOAD.len()];
    let Some(length) = udp::build(
        &mut frame,mac.0,peer.0,GUEST_IP,GATEWAY_IP,SOURCE_PORT,DESTINATION_PORT,PAYLOAD,
    ) else {
        let _ = writeln!(uart,"ERR udp-build failed");
        return;
    };
    // Run the receiver's own validation on the bytes we are about to send.
    let Some(parsed) = udp::parse(&frame[..length]) else {
        let _ = writeln!(uart,"ERR udp-verify checksum");
        return;
    };
    if parsed.destination_port != DESTINATION_PORT || parsed.payload_bytes != PAYLOAD.len() {
        let _ = writeln!(uart,"ERR udp-verify fields port={} bytes={}",parsed.destination_port,parsed.payload_bytes);
        return;
    }
    let Some(slot) = send_frame(base,&frame[..length]) else {
        let _ = writeln!(uart,"ERR udp-send unavailable");
        return;
    };
    let mut polls = 0;
    let mut done = false;
    while polls < TX_POLL_LIMIT {
        polls += 1;
        if transmit_done(slot) {
            done = true;
            break;
        }
    }
    let _ = writeln!(uart,"OK udp-sent destination={}.{}.{}.{}:{} source-port={} bytes={} verified=true checksum=true done={} polls={}",
        GATEWAY_IP[0],GATEWAY_IP[1],GATEWAY_IP[2],GATEWAY_IP[3],DESTINATION_PORT,SOURCE_PORT,
        PAYLOAD.len(),done,polls);
    if !done {
        let _ = writeln!(uart,"ERR udp-transmit reason=timeout");
    }
}

/// Read one 32-bit device register out of a mapped window.
///
/// # Safety
/// `base` must be the device's register window, mapped and uncached, and
/// `offset` must name a register the device implements.
unsafe fn read_register(base: u64, offset: u16) -> u32 {
    core::ptr::read_volatile((base + u64::from(offset)) as *const u32)
}

/// Read the station address out of the controller.
///
/// The receive-address pair is filled from the EEPROM when the controller comes
/// out of reset, so reading it needs no writes and still proves the window
/// points at the device: a wrong address answers with all ones, and the wrong
/// register answers with something that is not a station address.
fn report_mac(uart: &mut Serial, vendor: u16, device: u16, base: u64) {
    if !e1000::is_supported(vendor,device) {
        let _ = writeln!(uart,"OK nic-mac unsupported vendor={:#06x} device={:#06x}",vendor,device);
        return;
    }
    let status = unsafe { read_register(base,e1000::REGISTER_STATUS) };
    let low = unsafe { read_register(base,e1000::REGISTER_RAL0) };
    let high = unsafe { read_register(base,e1000::REGISTER_RAH0) };
    let mac = e1000::MacAddress::from_registers(low,high);
    let mut text = [0u8; 17];
    let _ = writeln!(uart,"OK nic-status value={:#010x} link-up={} init-done={}",
        status,status & e1000::STATUS_LINK_UP != 0,status & e1000::STATUS_INIT_DONE != 0);
    let _ = writeln!(uart,"OK nic-mac address={} valid={} local={} registers={:#010x}/{:#010x}",
        mac.to_text(&mut text),mac.is_valid(),mac.is_local(),low,high);

    // Only a device that answered with a real station address is safe to write
    // a control register into.
    if !mac.is_valid() {
        let _ = writeln!(uart,"ERR nic-reset skipped reason=no-station-address");
        return;
    }
    if unsafe { NIC_RESET_DONE } {
        return;
    }
    unsafe { NIC_RESET_DONE = true };
    reset_controller(uart,base);

    // The controller reloads its address from the EEPROM during reset, so
    // reading it back is a direct check that the reset really happened.
    let after_low = unsafe { read_register(base,e1000::REGISTER_RAL0) };
    let after_high = unsafe { read_register(base,e1000::REGISTER_RAH0) };
    let after = e1000::MacAddress::from_registers(after_low,after_high);
    let mut after_text = [0u8; 17];
    let _ = writeln!(uart,"OK nic-mac-after-reset address={} valid={} same={}",
        after.to_text(&mut after_text),after.is_valid(),after == mac);
    if after.is_valid() {
        unsafe { NIC_TX_READY = true };
    }
}

/// Program the transmit ring and hand the controller one frame.
///
/// Everything before this only read the device. This writes a descriptor ring,
/// three control registers and a doorbell, so it is bounded at every step: the
/// poll gives up rather than spinning, and the ring comes from the contiguous
/// pool because the controller walks it by physical address.
///
/// The frame goes nowhere in particular — what is being checked is that the
/// controller accepted the descriptor at all. It reports that by setting the
/// done bit in the descriptor and by advancing the ring head, which is the only
/// visible evidence that it read memory the driver wrote.
fn program_transmit(uart: &mut Serial, base: u64) {
    if !unsafe { NIC_TX_READY } {
        let _ = writeln!(uart,"ERR nic-tx skipped reason=controller-not-ready");
        return;
    }
    let pool = unsafe { &mut *ptr::addr_of_mut!(DMA_POOL) };
    let Some(ring) = pool.allocate(TX_RING_BYTES,16) else {
        let _ = writeln!(uart,"ERR nic-tx ring-unavailable");
        return;
    };
    let Some(buffer) = pool.allocate(TX_BUFFER_BYTES,16) else {
        let _ = writeln!(uart,"ERR nic-tx buffer-unavailable");
        return;
    };
    unsafe {
        // A zeroed ring means every descriptor reads as free.
        ptr::write_bytes(ring as *mut u8,0,TX_RING_BYTES as usize);
        // A broadcast frame of zeros: the destination is every station, so the
        // device will not reject it for being addressed to nobody.
        ptr::write_bytes(buffer as *mut u8,0,TX_FRAME_BYTES as usize);
        ptr::write_bytes(buffer as *mut u8,0xff,6);
        ptr::write_volatile(ring as *mut net::Descriptor,net::Descriptor::transmit(buffer,TX_FRAME_BYTES));
    }

    unsafe {
        write_register(base,e1000::REGISTER_TDBAL,ring as u32);
        write_register(base,e1000::REGISTER_TDBAH,(ring >> 32) as u32);
        write_register(base,e1000::REGISTER_TDLEN,TX_RING_BYTES as u32);
        write_register(base,e1000::REGISTER_TDH,0);
        write_register(base,e1000::REGISTER_TDT,0);
        write_register(base,e1000::REGISTER_TIPG,e1000::TIPG_DEFAULT);
        write_register(base,e1000::REGISTER_TCTL,
            e1000::TCTL_EN | e1000::TCTL_PSP | e1000::TCTL_CT_ETHERNET | e1000::TCTL_COLD_FULL);
        // The doorbell: one descriptor, so tail moves to slot one.
        write_register(base,e1000::REGISTER_TDT,1);
    }

    unsafe {
        NIC_TX_RING = ring;
        NIC_TX_SLOT = 1;
        // Bring the link up; the datasheet wants this before frames are queued.
        let control = read_register(base,e1000::REGISTER_CTRL);
        write_register(base,e1000::REGISTER_CTRL,control | e1000::CTRL_SET_LINK_UP);
    }

    let mut polls = 0;
    let mut done = false;
    let mut failed = false;
    while polls < TX_POLL_LIMIT {
        polls += 1;
        let descriptor = unsafe { ptr::read_volatile(ring as *const net::Descriptor) };
        if descriptor.done() {
            done = true;
            failed = descriptor.failed();
            break;
        }
    }
    let head = unsafe { read_register(base,e1000::REGISTER_TDH) };
    let tail = unsafe { read_register(base,e1000::REGISTER_TDT) };
    let _ = writeln!(uart,"OK nic-tx ring={:#x} buffer={:#x} bytes={} done={} error={} polls={} head={} tail={}",
        ring,buffer,TX_FRAME_BYTES,done,failed,polls,head & 0xffff,tail & 0xffff);
    if !done {
        let _ = writeln!(uart,"ERR nic-tx reason=timeout the controller never completed the descriptor");
    }
}

fn pci_report(uart: &mut Serial) {
    let pml4 = unsafe { KERNEL_CR3 };
    if pml4 == 0 {
        let _ = writeln!(uart,"ERR pci unavailable reason=no-paging");
        return;
    }
    scan_pci(uart,pml4,&unsafe { DEVICES });
}

fn mmio_report(uart: &mut Serial) {
    let pml4 = unsafe { KERNEL_CR3 };
    if pml4 == 0 {
        let _ = writeln!(uart,"ERR mmio unavailable reason=no-paging");
        return;
    }
    let count = unsafe { WINDOW_COUNT };
    let _ = writeln!(uart,"OK mmio windows={}",count);
    for index in 0..count {
        let window = unsafe { WINDOWS[index] };
        let uncached = unsafe { paging::is_uncached(pml4,window.base) };
        let _ = writeln!(uart,"OK mmio window base={:#x} bytes={} uncached={}",window.base,window.bytes,uncached);
    }
}

/// Report the ACPI tables the firmware published.
///
/// The root pointer address came from the UEFI configuration table; everything
/// else is re-read and re-validated here, because a table the firmware handed
/// over is data, not something to trust.
fn report_acpi(uart: &mut Serial) -> Devices {
    let mut devices = Devices::default();
    let address = unsafe { ACPI_RSDP };
    let Some(root) = (unsafe { acpi::rsdp_at(address) }) else {
        let _ = writeln!(uart,"ERR acpi-rsdp unavailable address={:#x}",address);
        return devices;
    };
    let (root_address, wide) = root.root();
    let _ = writeln!(uart,"OK acpi-rsdp revision={} root={:#x} wide={}",
        root.revision,root_address,wide);
    let Some(table) = (unsafe { acpi::table_at(root_address) }) else {
        let _ = writeln!(uart,"ERR acpi-root unavailable address={:#x}",root_address);
        return devices;
    };
    let mut addresses = [0u64; 32];
    let count = match acpi::table_addresses(table,wide,&mut addresses) {
        Ok(count) => count,
        Err(error) => { let _ = writeln!(uart,"ERR acpi-root {:?}",error); return devices; }
    };
    let _ = writeln!(uart,"OK acpi-tables count={}",count);
    let mut madt_address = 0u64;
    let mut mcfg_address = 0u64;
    for &entry in addresses[..count].iter() {
        let Some(table) = (unsafe { acpi::table_at(entry) }) else { continue };
        let Ok(header) = acpi::header(table) else { continue };
        let signature = core::str::from_utf8(&header.signature).unwrap_or("????");
        let _ = writeln!(uart,"OK acpi-table signature={} length={} revision={}",
            signature,header.length,header.revision);
        if &header.signature == b"APIC" { madt_address = entry; }
        if &header.signature == b"MCFG" { mcfg_address = entry; }
    }
    match (madt_address != 0).then(|| unsafe { acpi::table_at(madt_address) }).flatten() {
        Some(table) => match acpi::madt(table) {
            Ok(madt) => {
                devices.local_apic = madt.local_apic;
                devices.io_apic = madt.io_apic_base;
                let _ = writeln!(uart,"OK acpi-madt local-apic={:#x} processors={} enabled={} io-apics={} io-apic={:#x} overrides={} legacy-8259={}",
                    madt.local_apic,madt.processors,madt.enabled,madt.io_apics,madt.io_apic_base,madt.overrides,madt.legacy_8259);
            }
            Err(error) => { let _ = writeln!(uart,"ERR acpi-madt {:?}",error); }
        },
        None => { let _ = writeln!(uart,"ERR acpi-madt absent"); }
    }
    match (mcfg_address != 0).then(|| unsafe { acpi::table_at(mcfg_address) }).flatten() {
        Some(table) => match acpi::mcfg(table) {
            Ok(mcfg) => {
                devices.mcfg_base = mcfg.base;
                devices.mcfg_start_bus = mcfg.start_bus;
                devices.mcfg_end_bus = mcfg.end_bus;
                // One megabyte of configuration space per bus.
                devices.mcfg_bytes = (u64::from(mcfg.end_bus) - u64::from(mcfg.start_bus) + 1) * 1024 * 1024;
                let _ = writeln!(uart,"OK acpi-mcfg base={:#x} segment={} bus={}-{} entries={}",
                    mcfg.base,mcfg.segment,mcfg.start_bus,mcfg.end_bus,mcfg.entries);
            }
            Err(error) => { let _ = writeln!(uart,"ERR acpi-mcfg {:?}",error); }
        },
        None => { let _ = writeln!(uart,"OK acpi-mcfg absent"); }
    }
    devices
}

/// Boot state carried across the stack switch.
///
/// Every field is `Copy` or a raw pointer, so building it does not move
/// anything the caller still needs. It is built on the firmware stack, which
/// the switch abandons but never reuses, so the pointers stay valid.
struct Boot {
    memory: MemorySummary,
    catalog: *const Catalog,
    selected: Option<usize>,
    hw: *const Inventory,
    guard: Guard,
    thermal: bool,
}

/// Entry point once the kernel is running on its own stack.
extern "sysv64" fn kernel_entry(context: *mut c_void) -> ! {
    // SAFETY: `context` points at the `Boot` built by `efi_main` immediately
    // before the switch, on a stack nothing writes to again.
    let boot = unsafe { &*context.cast::<Boot>() };
    server(
        Serial,
        boot.memory,
        unsafe { &*boot.catalog },
        boot.selected,
        unsafe { &*boot.hw },
        boot.guard,
        boot.thermal,
    )
}

/// Build the kernel page tables and load them into CR3.
///
/// Returns the PML4 frame on success. Every failure path releases the frames it
/// took and leaves the firmware tables loaded, so a mapping mistake costs the
/// kernel its own page tables rather than the boot.
unsafe fn install_paging(uart: &mut Serial, hw: &Inventory, heap: page::Region) -> Option<u64> {
    const NEEDED: usize = paging::WINDOWS + 3;
    let mut used = [0u64; NEEDED];
    let mut taken = 0;
    while taken < NEEDED {
        match frames::reserve() {
            Some(frame) => { used[taken] = frame; taken += 1; }
            None => {
                release_tables(&used[..taken]);
                let _ = writeln!(uart,"ERR paging-unavailable reason=frames-exhausted");
                return None;
            }
        }
    }
    let pml4 = used[0];
    let pdpt = used[1];
    let directories = &used[2..2 + paging::WINDOWS];
    let page_table = used[2 + paging::WINDOWS];

    paging::zero(pml4);
    paging::zero(pdpt);
    paging::zero(page_table);
    for directory in directories {
        paging::zero(*directory);
    }
    paging::write_entry(pml4, 0, paging::entry(pdpt, paging::PRESENT | paging::WRITABLE));
    for (window, directory) in directories.iter().enumerate() {
        paging::write_entry(pdpt, window, paging::entry(*directory, paging::PRESENT | paging::WRITABLE));
        paging::map_huge_window(*directory, window as u64 * paging::GIB_BYTES, paging::PRESENT | paging::WRITABLE);
    }

    // Split the 2 MiB region holding the kernel stack down to 4 KiB pages so the
    // guard page below it can be left absent. The guard is a field of its own,
    // so clearing its entry cannot unmap anything else.
    let guard_page = kstack::guard_address();
    let address = paging::split(guard_page);
    if address.pdpt >= paging::WINDOWS {
        release_tables(&used);
        let _ = writeln!(uart,"ERR paging-unavailable reason=stack-above-window guard={:#x}",guard_page);
        return None;
    }
    paging::split_huge(directories[address.pdpt], address.directory, page_table);
    paging::clear_entry(page_table, address.table);

    // Spot-check the map while the firmware tables are still the active ones.
    let mut identity = [0u64; 8];
    let mut count = 0;
    identity[count] = install_paging as usize as u64; count += 1;
    identity[count] = ptr::addr_of!(LLM_SCRATCH) as u64; count += 1;
    identity[count] = kstack::stack_top() - 8; count += 1;
    if !heap.is_empty() {
        identity[count] = heap.start; count += 1;
        identity[count] = heap.end() - 1; count += 1;
    }
    if let Some(display) = hw.display {
        if display.framebuffer_base != 0 && count + 2 <= identity.len() {
            identity[count] = display.framebuffer_base; count += 1;
            if display.framebuffer_size > 0 {
                identity[count] = display.framebuffer_base + display.framebuffer_size as u64 - 1;
                count += 1;
            }
        }
    }
    match paging::verify(pml4,&identity[..count],&[guard_page]) {
        Ok(()) => {}
        Err(error) => {
            release_tables(&used);
            let _ = writeln!(uart,"ERR paging-verify {:?}",error);
            return None;
        }
    }

    let _ = writeln!(uart,"OK paging-tables windows={} identity_bytes={} guard={:#x} checked={}",
        paging::WINDOWS,paging::IDENTITY_BYTES,guard_page,count);
    core::arch::asm!("mov cr3, {}", in(reg) pml4, options(nostack));
    let _ = writeln!(uart,"OK paging-enabled cr3={:#x}",pml4);
    Some(pml4)
}

unsafe fn release_tables(frames_used: &[u64]) {
    for &frame in frames_used {
        frames::give_back(frame);
    }
}

fn paging_report(uart: &mut Serial) {
    let cr3: u64;
    unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    let pml4 = cr3 & paging::ADDRESS_MASK;
    let installed = unsafe { KERNEL_CR3 };
    let guard_page = kstack::guard_address();
    if installed == 0 {
        let _ = writeln!(uart,"OK paging active=false cr3={:#x} guard={:#x}",pml4,guard_page);
        return;
    }
    let guard_mapping = unsafe { paging::translate(pml4,guard_page) };
    let stack_mapping = unsafe { paging::translate(pml4,kstack::stack_top() - 8) };
    let _ = writeln!(uart,"OK paging active=true cr3={:#x} identity_bytes={} windows={} stack_top={:#x} stack_bytes={} guard={:#x} guard-mapping={:?} stack-mapping={:?}",
        pml4,paging::IDENTITY_BYTES,paging::WINDOWS,kstack::stack_top(),kstack::STACK_BYTES,guard_page,guard_mapping,stack_mapping);
}

/// Raise a real CPU exception, so the IDT and the recovery path are exercised
/// by the same instructions a bad request would hit.
fn trigger(kind: &str, uart: &mut Serial) {
    match kind {
        "divide" | "de" => unsafe {
            core::arch::asm!("xor edx, edx","xor eax, eax","xor ecx, ecx","div ecx",options(nostack))
        },
        "breakpoint" | "bp" => unsafe { core::arch::asm!("int3",options(nostack)) },
        "overflow" | "of" => unsafe {
            // `into` raises vector 4 from the overflow flag, but it is not
            // encodable in 64-bit mode. Raising the vector directly exercises
            // the same handler with the same frame.
            core::arch::asm!("int 4",options(nostack))
        },
        "opcode" | "ud" => unsafe { core::arch::asm!("ud2",options(nostack)) },
        "protection" | "gp" => unsafe {
            // Loading a data segment with a selector past the end of the GDT
            // raises #GP on the selector check, before anything is modified.
            //
            // The previous version set a reserved bit in CR0, which is the
            // textbook way to raise #GP. It is not safe here: this emulator does
            // not reject the reserved bit, so the write landed and CR0 became
            // zero -- protection and paging both cleared, and the machine fell
            // out of long mode, flooding the serial port with zeros.
            core::arch::asm!("mov ds, ax",in("ax") 0x30u16,options(nostack))
        },
        "guard" => unsafe {
            // The guard page below the kernel stack is deliberately unmapped.
            ptr::write_volatile(kstack::guard_address() as *mut u8,1);
        },
        _ => { let _ = writeln!(uart,"ERR request unknown-fault"); }
    }
}

fn halt() -> ! {
    loop {
        unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    let mut uart = Serial;
    let _ = writeln!(uart, "FATAL kernel panic");
    halt()
}
