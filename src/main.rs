#![no_std]
#![no_main]

mod serial;
mod uefi;

use bedrock::{
    memory::MemorySummary,
    model::{Model, DEFAULT_MODEL, MAX_MODEL_BYTES},
    protocol::{decode_hex, parse, Command, MAX_LINE},
};
use core::{arch::x86_64::__cpuid, fmt::Write};
use serial::Serial;

#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image: uefi::Handle, table: *mut uefi::SystemTable) -> usize {
    let mut uart = Serial::init();
    let _ = writeln!(uart, "Bedrock: boot stage 1");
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
    server(uart, memory)
}

fn info(uart: &mut Serial, memory: MemorySummary) {
    let cpu = unsafe { __cpuid(0) };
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

fn server(mut uart: Serial, memory: MemorySummary) -> ! {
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
                    handle(&mut uart, memory, command, &mut active, &mut active_len, &mut candidate);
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
            let _ = writeln!(uart, "OK commands=help,info,model,infer <i8...>,load <BRM1 hex>,reset");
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
