#![no_std]
#![no_main]

use core::ffi::c_void;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct TextOutput {
    reset: *const c_void,
    output_string: unsafe extern "efiapi" fn(*mut TextOutput, *const u16) -> usize,
}

#[repr(C)]
pub struct SystemTable {
    header: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: *mut c_void,
    con_in: *mut c_void,
    console_out_handle: *mut c_void,
    con_out: *mut TextOutput,
}

/// Prints ASCII text on the firmware console.
unsafe fn print(out: *mut TextOutput, text: &str) {
    for byte in text.bytes() {
        let buf = [byte as u16, 0];
        ((*out).output_string)(out, buf.as_ptr());
    }
}

#[no_mangle]
pub extern "efiapi" fn efi_main(_image: *mut c_void, table: *mut SystemTable) -> usize {
    // SAFETY: the firmware passes a valid system table while boot services are active.
    unsafe { print((*table).con_out, "Bedrock: boot stage 0 OK\r\n") };
    halt()
}

fn halt() -> ! {
    loop {
        // SAFETY: hlt only pauses the CPU until the next interrupt.
        unsafe { core::arch::asm!("hlt") };
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    halt()
}
