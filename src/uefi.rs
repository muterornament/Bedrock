//! Minimal x86-64 UEFI ABI definitions for the boot handoff.
//! Boot Services offset assertions are checked at compile time.

use bedrock::memory::{summarize, MemorySummary};
use core::{ffi::c_void, ptr, slice};

pub type Handle = *mut c_void;
pub type Status = usize;
pub const SUCCESS: Status = 0;
const ERROR_BIT: usize = 1usize << (usize::BITS - 1);
const INVALID_PARAMETER: Status = ERROR_BIT | 2;
const BAD_BUFFER_SIZE: Status = ERROR_BIT | 4;
const MAP_CAPACITY: usize = 128 * 1024;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
pub struct SystemTable {
    header: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    con_in: *mut c_void,
    console_out_handle: Handle,
    con_out: *mut c_void,
    stderr_handle: Handle,
    stderr: *mut c_void,
    runtime_services: *mut c_void,
    boot_services: *mut BootServices,
    configuration_table_count: usize,
    configuration_table: *mut c_void,
}

type AllocatePages = unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status;

type GetMemoryMap = unsafe extern "efiapi" fn(
    *mut usize, *mut c_void, *mut usize, *mut usize, *mut u32,
) -> Status;
type ExitBootServices = unsafe extern "efiapi" fn(Handle, usize) -> Status;

#[repr(C)]
struct BootServices {
    header: TableHeader,
    unused_before_allocate: [usize; 2],
    allocate_pages: AllocatePages,
    free_pages: usize,
    get_memory_map: GetMemoryMap,
    unused_before_exit: [usize; 21],
    exit_boot_services: ExitBootServices,
}

// UEFI x64 table offsets: header is 24 bytes, pointers are eight bytes.
const _: () = {
    assert!(core::mem::offset_of!(SystemTable, boot_services) == 96);
    assert!(core::mem::offset_of!(BootServices, allocate_pages) == 40);
    assert!(core::mem::offset_of!(BootServices, get_memory_map) == 56);
    assert!(core::mem::offset_of!(BootServices, exit_boot_services) == 232);
};

#[repr(align(16))]
struct MapBuffer([u8; MAP_CAPACITY]);
static mut MAP: MapBuffer = MapBuffer([0; MAP_CAPACITY]);

/// Obtain a fresh memory-map key and leave firmware boot services. No firmware
/// call intervenes between GetMemoryMap and ExitBootServices. If the key is
/// stale, only these two boot service calls are used to retry.
/// The image and its map buffer remain in loader memory and are not reclaimed.
///
/// # Safety
/// The image handle and table must come from the current UEFI entry point;
/// call once, on the boot CPU, before any other CPU touches MAP.
pub unsafe fn exit_boot_services(
    image: Handle,
    table: *mut SystemTable,
) -> Result<MemorySummary, Status> {
    if table.is_null() {
        return Err(INVALID_PARAMETER);
    }
    let services = (*table).boot_services;
    if services.is_null() {
        return Err(INVALID_PARAMETER);
    }
    let get_map = (*services).get_memory_map;
    let exit = (*services).exit_boot_services;
    let buffer = ptr::addr_of_mut!(MAP.0).cast::<u8>();
    let mut last = INVALID_PARAMETER;
    for _ in 0..4 {
        let mut size = MAP_CAPACITY;
        let mut key = 0;
        let mut stride = 0;
        let mut version = 0;
        let status = get_map(&mut size, buffer.cast(), &mut key, &mut stride, &mut version);
        if status != SUCCESS {
            return Err(status);
        }
        if size > MAP_CAPACITY || version != 1 {
            return Err(BAD_BUFFER_SIZE);
        }
        let map = slice::from_raw_parts(buffer, size);
        let summary = summarize(map, stride).map_err(|_| BAD_BUFFER_SIZE)?;
        last = exit(image, key);
        if last == SUCCESS {
            // No firmware console, timer, or interrupt handlers are used
            // beyond this point. We have not installed our own IDT yet.
            core::arch::asm!("cli", options(nomem, nostack));
            return Ok(summary);
        }
        if last != INVALID_PARAMETER {
            return Err(last);
        }
    }
    Err(last)
}

/// Reserve page-aligned loader-owned RAM before the final memory-map handoff.
/// UEFI x86-64 identity maps this memory; the current kernel preserves those
/// page tables and does not reclaim loader regions.
pub unsafe fn allocate_model(table: *mut SystemTable, bytes: usize) -> Result<*mut u8, Status> {
    if table.is_null() || (*table).boot_services.is_null() || bytes == 0 {
        return Err(INVALID_PARAMETER);
    }
    let pages = bytes.checked_add(4095).ok_or(BAD_BUFFER_SIZE)? / 4096;
    let mut addr = 0u64;
    let status = ((*(*table).boot_services).allocate_pages)(0, 2, pages, &mut addr);
    if status != SUCCESS { return Err(status); }
    Ok(addr as *mut u8)
}
