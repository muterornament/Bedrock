//! Minimal x86-64 UEFI ABI definitions for the boot handoff.
//! Boot Services offset assertions are checked at compile time.

use bedrock::memory::{for_each_conventional, summarize, MemorySummary};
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

type FreePages = unsafe extern "efiapi" fn(u64, usize) -> Status;
type AllocatePages = unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status;

type GetMemoryMap = unsafe extern "efiapi" fn(
    *mut usize, *mut c_void, *mut usize, *mut usize, *mut u32,
) -> Status;
type ExitBootServices = unsafe extern "efiapi" fn(Handle, usize) -> Status;
type FreePool = unsafe extern "efiapi" fn(*mut c_void) -> Status;
type HandleProtocol = unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status;
type LocateHandleBuffer = unsafe extern "efiapi" fn(u32, *const Guid, *mut c_void, *mut usize, *mut *mut Handle) -> Status;
type LocateProtocol = unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status;

#[repr(C)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

#[repr(C)]
struct BootServices {
    header: TableHeader,
    unused_before_allocate: [usize; 2],
    allocate_pages: AllocatePages,
    free_pages: FreePages,
    get_memory_map: GetMemoryMap,
    allocate_pool: usize,
    free_pool: FreePool,
    before_handle_protocol: [usize; 9],
    handle_protocol: HandleProtocol,
    before_exit: [usize; 9],
    exit_boot_services: ExitBootServices,
    before_locate_handle_buffer: [usize; 9],
    locate_handle_buffer: LocateHandleBuffer,
    locate_protocol: LocateProtocol,
}

// UEFI x64 table offsets: header is 24 bytes, pointers are eight bytes.
const _: () = {
    assert!(core::mem::offset_of!(SystemTable, boot_services) == 96);
    assert!(core::mem::offset_of!(BootServices, allocate_pages) == 40);
    assert!(core::mem::offset_of!(BootServices, get_memory_map) == 56);
    assert!(core::mem::offset_of!(BootServices, free_pool) == 72);
    assert!(core::mem::offset_of!(BootServices, handle_protocol) == 152);
    assert!(core::mem::offset_of!(BootServices, exit_boot_services) == 232);
    assert!(core::mem::offset_of!(BootServices, locate_handle_buffer) == 312);
    assert!(core::mem::offset_of!(BootServices, locate_protocol) == 320);
};

#[repr(align(16))]
struct MapBuffer([u8; MAP_CAPACITY]);
static mut MAP: MapBuffer = MapBuffer([0; MAP_CAPACITY]);

/// Size and stride of the map captured by the last successful handoff. The
/// buffer is kept so the frame allocator can read the regions themselves, not
/// just the summary.
static mut MAP_SIZE: usize = 0;
static mut MAP_STRIDE: usize = 0;

/// Visit the conventional regions from the memory map captured at handoff.
/// Returns the number visited, or `None` if no map was captured.
pub fn conventional_regions(mut visit: impl FnMut(u64, u64)) -> Option<usize> {
    let (size, stride) = unsafe { (MAP_SIZE, MAP_STRIDE) };
    if size == 0 || size > MAP_CAPACITY || stride == 0 {
        return None;
    }
    let buffer = unsafe { ptr::addr_of!(MAP.0).cast::<u8>() };
    let map = unsafe { slice::from_raw_parts(buffer, size) };
    for_each_conventional(map, stride, visit).ok()
}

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
            MAP_SIZE = size;
            MAP_STRIDE = stride;
            core::arch::asm!("cli", options(nomem, nostack));
            return Ok(summary);
        }
        if last != INVALID_PARAMETER {
            return Err(last);
        }
    }
    Err(last)
}

/// Snapshot available conventional RAM before reserving model pages.
pub unsafe fn free_memory(table: *mut SystemTable) -> Option<u64> {
    if table.is_null() || (*table).boot_services.is_null() { return None; }
    let buffer = ptr::addr_of_mut!(MAP.0).cast::<u8>();
    let (mut size, mut key, mut stride, mut version) = (MAP_CAPACITY,0,0,0);
    let result = ((*(*table).boot_services).get_memory_map)(&mut size,buffer.cast(),&mut key,&mut stride,&mut version);
    if result != SUCCESS || size > MAP_CAPACITY || version != 1 { return None; }
    Some(summarize(slice::from_raw_parts(buffer,size),stride).ok()?.conventional_bytes())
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

/// Visit protocol interfaces enabled by the firmware. The handle array is
/// freed before returning. No firmware-owned pointers may escape the callback.
pub unsafe fn visit_protocols(
    table: *mut SystemTable, guid: &Guid, mut visit: impl FnMut(*mut c_void),
) -> Result<(usize,usize), Status> {
    if table.is_null() || (*table).boot_services.is_null() { return Err(INVALID_PARAMETER); }
    let bs = &*(*table).boot_services;
    let mut count = 0;
    let mut handles = ptr::null_mut();
    let status = (bs.locate_handle_buffer)(2, guid, ptr::null_mut(), &mut count, &mut handles);
    if status != SUCCESS { return Err(status); }
    if handles.is_null() { return Err(BAD_BUFFER_SIZE); }
    // Limit the inventory work even on unusually large machines.
    let mut errors = 0;
    for &handle in slice::from_raw_parts(handles, count.min(4096)) {
        let mut interface = ptr::null_mut();
        if (bs.handle_protocol)(handle, guid, &mut interface) == SUCCESS && !interface.is_null() {
            visit(interface);
        } else { errors += 1; }
    }
    errors += count.saturating_sub(4096);
    let status = (bs.free_pool)(handles.cast());
    if status != SUCCESS { return Err(status); }
    Ok((count,errors))
}

/// Locate the graphics protocol on the firmware console, falling back to any
/// initialized graphics protocol. Valid only before ExitBootServices.
pub unsafe fn console_protocol(table: *mut SystemTable, guid: &Guid) -> Option<*mut c_void> {
    if table.is_null() || (*table).boot_services.is_null() { return None; }
    let bs = &*(*table).boot_services;
    let mut interface = ptr::null_mut();
    if (bs.handle_protocol)((*table).console_out_handle, guid, &mut interface) == SUCCESS && !interface.is_null() {
        return Some(interface);
    }
    interface = ptr::null_mut();
    if (bs.locate_protocol)(guid, ptr::null_mut(), &mut interface) == SUCCESS && !interface.is_null() {
        Some(interface)
    } else { None }
}

#[repr(C)]
struct ConfigurationEntry {
    guid: Guid,
    table: *mut c_void,
}

/// ACPI 2.0 root pointer, published in the UEFI configuration table.
const ACPI2_GUID: Guid = Guid(0x8868_e871, 0xe4f1, 0x11d3, [0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81]);
/// ACPI 1.0 root pointer, the fallback when no 2.0 entry is published.
const ACPI1_GUID: Guid = Guid(0xeb9d_2d30, 0x2d88, 0x11d3, [0x9a, 0x16, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d]);

fn same_guid(left: &Guid, right: &Guid) -> bool {
    left.0 == right.0 && left.1 == right.1 && left.2 == right.2 && left.3 == right.3
}

/// Physical address of the ACPI root pointer.
///
/// Valid only before ExitBootServices: the configuration table is a firmware
/// structure, even though the ACPI tables it points at stay readable.
pub unsafe fn acpi_rsdp(table: *mut SystemTable) -> Option<u64> {
    if table.is_null() {
        return None;
    }
    let count = (*table).configuration_table_count;
    let entries = (*table).configuration_table as *const ConfigurationEntry;
    if entries.is_null() || count == 0 || count > 4096 {
        return None;
    }
    let mut legacy = None;
    for index in 0..count {
        let entry = &*entries.add(index);
        if entry.table.is_null() {
            continue;
        }
        if same_guid(&entry.guid, &ACPI2_GUID) {
            return Some(entry.table as u64);
        }
        if same_guid(&entry.guid, &ACPI1_GUID) {
            legacy = Some(entry.table as u64);
        }
    }
    legacy
}

/// Obtain one protocol interface for a known handle, before boot handoff.
pub unsafe fn handle_protocol(table: *mut SystemTable, handle: Handle, guid: &Guid) -> Option<*mut c_void> {
    if table.is_null() || (*table).boot_services.is_null() || handle.is_null() { return None; }
    let bs = &*(*table).boot_services;
    let mut interface = ptr::null_mut();
    if (bs.handle_protocol)(handle,guid,&mut interface) == SUCCESS && !interface.is_null() {
        Some(interface)
    } else { None }
}

/// Release a failed model allocation while boot services are still available.
pub unsafe fn free_model(table: *mut SystemTable, addr: *mut u8, bytes: usize) {
    if !table.is_null() && !(*table).boot_services.is_null() && !addr.is_null() {
        let _ = ((*(*table).boot_services).free_pages)(addr as u64,(bytes+4095)/4096);
    }
}
