#![no_std]
#![no_main]

mod serial;
mod fwcfg;
mod firmware_hw;
mod firmware_model;
mod status_screen;
mod uefi;

use bedrock::{
    memory::MemorySummary,
    hardware::Inventory,
    model::{Model, DEFAULT_MODEL, MAX_MODEL_BYTES},
    protocol::{decode_hex, parse, Command, MAX_LINE},
    qwen::{self, Qwen, Scratch},
};
use core::{arch::x86_64::{__cpuid,__cpuid_count}, fmt::Write, ptr, slice};

static mut LLM_SCRATCH: Scratch = Scratch::new();
use serial::Serial;

#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image: uefi::Handle, table: *mut uefi::SystemTable) -> usize {
    let mut uart = Serial::init();
    let _ = writeln!(uart, "Bedrock: boot stage 1");
    // Snapshot firmware driver capabilities while UEFI Boot Services are live.
    let hw = firmware_hw::survey(table);
    firmware_hw::summary(&mut uart,&hw);
    firmware_hw::display(&mut uart,&hw);
    // Prefer the boot volume's native firmware storage driver. The QEMU-only
    // transport is a fallback for virtual machines with a known hypervisor.
    let payload = match firmware_model::load(image,table) {
        Ok(Some(data)) => {
            let _ = writeln!(uart,"OK llm-transfer source=uefi-filesystem bytes={}",data.len());
            Some(data)
        }
        Ok(None) if fwcfg_available() => load_fwcfg(&mut uart,table),
        Ok(None) => None,
        Err(error) => {
            // Invalid present model is not silently replaced by a different one.
            match error {
                firmware_model::Error::Firmware(status) => { let _=writeln!(uart,"ERR filesystem-model firmware={:#x}",status); }
                _ => { let _=writeln!(uart,"ERR filesystem-model {:?}",error); }
            }
            None
        }
    };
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
    // This Rust target has a soft-float ABI. Set up the SSE state explicitly
    // after leaving firmware services; the transformer uses asm SSE2.
    if payload.is_some() { init_simd(); }
    let llm = payload.and_then(|data| match Qwen::parse(data) {
        Ok(model) => {
            let _ = writeln!(uart, "OK llm-ready model=Qwen2.5-0.5B-Instruct format=BRQ1 context={}", qwen::CONTEXT);
            Some(model)
        }
        Err(error) => { let _ = writeln!(uart, "ERR llm-model {:?}", error); None }
    });
    // A real deterministic inference check also gives a visible result on
    // systems without an accessible serial connector.
    let self_test = llm.as_ref().map(|model| {
        let passed = qwen_boot_self_test(model);
        let _ = writeln!(uart,"OK qwen-boot-self-test={}",if passed {"passed"} else {"failed"});
        passed
    });
    let visible = status_screen::show(hw.display,self_test);
    let _ = writeln!(uart,"OK status-screen={}",if visible {"drawn"} else {"unavailable"});
    server(uart, memory, llm.as_ref(), &hw)
}

// Tokenized Qwen chat prompt: What is 2 + 2? Answer with a number.
// Run the actual transformer and verify the greedy token for "4" and EOS.
fn qwen_boot_self_test(model: &Qwen<'_>) -> bool {
    let ids = [151644,872,198,3838,374,220,17,488,220,17,30,21806,448,264,1372,13,151645,198,151644,77091,198];
    let scratch = unsafe { &mut *ptr::addr_of_mut!(LLM_SCRATCH) };
    let mut last = None;
    for (pos,token) in ids.iter().enumerate() {
        match model.forward(*token,pos,scratch,pos+1==ids.len()) {
            Ok(t)=>last=t, Err(_)=>return false,
        }
    }
    if last != Some(19) {return false;}
    matches!(model.forward(19,ids.len(),scratch,true),Ok(Some(t)) if qwen::is_stop(t))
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

fn server(mut uart: Serial, memory: MemorySummary, llm: Option<&Qwen<'_>>, hw: &Inventory) -> ! {
    let mut active = [0u8; MAX_MODEL_BYTES];
    active[..DEFAULT_MODEL.len()].copy_from_slice(DEFAULT_MODEL);
    let mut active_len = DEFAULT_MODEL.len();
    let mut candidate = [0u8; MAX_MODEL_BYTES];
    let mut line = [0u8; MAX_LINE];
    let mut len = 0;
    let mut overflow = false;
    let mut previous_cr = false;

    let _ = writeln!(uart, "OK inference-ready protocol=BRP1");
    info(&mut uart, memory);
    let _ = write!(uart, "bedrock> ");
    loop {
        let byte = uart.read();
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
                    let mut words = command.split_ascii_whitespace();
                    match (words.next(), words.next()) {
                        (Some("generate"), _) => generate(&mut uart, llm, command),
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
            let _ = writeln!(uart, "OK commands=help,info,model,infer <i8...>,load <BRM1 hex>,reset,generate <count> <token ids...>,hardware,gpu,display,cpu,backend [cpu|gpu]");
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

fn generate(uart: &mut Serial, model: Option<&Qwen<'_>>, command: &str) {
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
        match model.forward(token, pos, scratch, pos + 1 == len) {
            Ok(Some(t)) => next = t,
            Ok(None) => {}
            Err(error) => { let _ = writeln!(uart, "ERR generation {:?}", error); return; }
        }
        let _ = writeln!(uart, "OK prefill {}/{}",pos+1,len);
    }
    let mut generated = 0;
    for i in 0..count {
        if qwen::is_stop(next) { break; }
        let _ = writeln!(uart, "OK token={}", next);
        generated += 1;
        if i + 1 == count { break; }
        match model.forward(next, len + i, scratch, true) {
            Ok(Some(t)) => next = t,
            _ => { let _ = writeln!(uart, "ERR generation-forward"); return; }
        }
    }
    let _ = writeln!(uart, "OK generation-done count={}", generated);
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
