//! Read a model using the platform's native UEFI filesystem and storage
//! drivers, before ExitBootServices. No external host program or QEMU DMA
//! transport is required for this path.
use crate::uefi::{self, Guid, Handle, Status, SystemTable, SUCCESS};
use bedrock::{catalog::{self, Catalog, Entry, Kind, State, MAX_MODELS, MAX_NAME}, model::Model, qwen::MODEL_BYTES};
use core::{ffi::c_void, mem, ptr, slice};

const LOADED_IMAGE: Guid = Guid(0x5b1b31a1,0x9562,0x11d2,[0x8e,0x3f,0,0xa0,0xc9,0x69,0x72,0x3b]);
const SIMPLE_FS: Guid = Guid(0x964e5b22,0x6459,0x11d2,[0x8e,0x39,0,0xa0,0xc9,0x69,0x72,0x3b]);
const NOT_FOUND: Status = (1usize << (usize::BITS-1)) | 14;

#[repr(C)]
struct LoadedImage { revision: u32, parent: Handle, system: *mut SystemTable, device: Handle }

type OpenVolume = unsafe extern "efiapi" fn(*mut SimpleFs,*mut *mut File) -> Status;
#[repr(C)]
struct SimpleFs { revision: u64, open_volume: OpenVolume }

type Open = unsafe extern "efiapi" fn(*mut File,*mut *mut File,*const u16,u64,u64) -> Status;
type Close = unsafe extern "efiapi" fn(*mut File) -> Status;
type Read = unsafe extern "efiapi" fn(*mut File,*mut usize,*mut c_void) -> Status;
#[repr(C)]
struct File { revision: u64, open: Open, close: Close, delete: usize, read: Read }
const _: () = {
    assert!(mem::offset_of!(LoadedImage,device) == 24);
    assert!(mem::offset_of!(SimpleFs,open_volume) == 8);
    assert!(mem::offset_of!(File,read) == 32);
};

#[derive(Debug)]
pub enum Error { Firmware(Status), InvalidFile, ShortRead, TrailingData }

/// Enumerate the boot volume's MODELS directory, with read-only access.
/// Every handle is closed before firmware handoff. No filenames are executed.
pub unsafe fn discover(image: Handle, table: *mut SystemTable) -> Result<Catalog,Error> {
    let mut catalog = Catalog::new();
    let Some(raw) = uefi::handle_protocol(table,image,&LOADED_IMAGE) else { return Ok(catalog); };
    let device = (*raw.cast::<LoadedImage>()).device;
    let Some(raw) = uefi::handle_protocol(table,device,&SIMPLE_FS) else { return Ok(catalog); };
    let fs = raw.cast::<SimpleFs>();
    let mut root = ptr::null_mut();
    let status = ((*fs).open_volume)(fs,&mut root);
    if status != SUCCESS || root.is_null() { return Err(Error::Firmware(status)); }
    let result = (|| {
        match open(root,b"\\EFI\\BOOT\\MODELS") {
            Ok(dir) => {
                scan(dir,table,&mut catalog);
                let _ = ((*dir).close)(dir);
            }
            Err(Error::Firmware(NOT_FOUND)) => {}
            Err(e) => return Err(e),
        }
        // Older boot media and the existing pinned-model CI remain usable.
        // A populated discovery directory takes precedence, even if unsupported.
        if catalog.len == 0 && !catalog.truncated {
            match open(root,b"\\EFI\\BOOT\\QWEN.BRQ") {
                Ok(file) => {
                    let mut e = Entry::new("QWEN.BRQ",Kind::Transformer,MODEL_BYTES as u64).unwrap();
                    e.legacy = true;
                    read_entry(file,table,&mut e);
                    let _ = ((*file).close)(file);
                    catalog.push(e);
                }
                Err(Error::Firmware(NOT_FOUND)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(catalog)
    })();
    let _ = ((*root).close)(root);
    result
}
unsafe fn open(parent: *mut File, name: &[u8]) -> Result<*mut File,Error> {
    let mut wide = [0u16;MAX_NAME+1];
    if name.len() > MAX_NAME { return Err(Error::InvalidFile); }
    for (i,&b) in name.iter().enumerate() { wide[i] = b as u16; }
    let mut file = ptr::null_mut();
    let status = ((*parent).open)(parent,&mut file,wide.as_ptr(),1,0);
    if status != SUCCESS || file.is_null() { return Err(Error::Firmware(status)); }
    Ok(file)
}
unsafe fn scan(dir: *mut File,table: *mut SystemTable,catalog: &mut Catalog) {
    // EFI_FILE_INFO uses 80 bytes of fixed fields followed by UTF-16 filename.
    // 1024 bytes fits the maximum FAT filename. Never follow subdirectories.
    for _ in 0..128 {
        let mut record = [0u64;128];
        let mut size = mem::size_of_val(&record);
        let status = ((*dir).read)(dir,&mut size,record.as_mut_ptr().cast());
        if status != SUCCESS || size > mem::size_of_val(&record) { catalog.truncated = true; return; }
        if size == 0 { return; }
        let raw = slice::from_raw_parts(record.as_ptr().cast::<u8>(),size);
        if raw.len() < 82 || raw.len()%2 != 0 || u64::from_le_bytes(raw[..8].try_into().unwrap()) != size as u64 {
            catalog.truncated = true; return;
        }
        if u64::from_le_bytes(raw[72..80].try_into().unwrap()) & 0x10 != 0 { continue; }
        let mut name = [0u8;MAX_NAME];
        let mut len = 0;
        let mut ended = false;
        for pair in raw[80..].chunks_exact(2) {
            let c = u16::from_le_bytes([pair[0],pair[1]]);
            if c == 0 { ended = true; break; }
            if c > 127 || len == MAX_NAME { break; }
            name[len] = c as u8;
            len += 1;
        }
        if !ended { continue; }
        let name = core::str::from_utf8(&name[..len]).unwrap();
        let Some(kind) = Kind::from_name(name) else { continue; };
        let bytes = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        let Some(mut e) = Entry::new(name,kind,bytes) else { continue; };
        if catalog.len == MAX_MODELS { catalog.truncated = true; return; }
        if kind == Kind::Unsupported { e.state = State::Unsupported; }
        else if kind.accepts(bytes) {
            let used: u64 = catalog.entries[..catalog.len].iter().flatten()
                .filter(|e| e.data.is_some()).map(|e| catalog::charge(e.bytes).unwrap_or(0)).sum();
            if catalog::charge(bytes).unwrap_or(u64::MAX) > catalog::MAX_PAYLOAD.saturating_sub(used) {
                e.state = State::MemoryLimit;
                catalog.push(e);
                continue;
            }
            match open(dir,name.as_bytes()) {
                Ok(file) => { read_entry(file,table,&mut e); let _ = ((*file).close)(file); }
                Err(_) => e.state = State::ReadError,
            }
        }
        catalog.push(e);
    }
    catalog.truncated = true;
}
unsafe fn read_entry(file: *mut File,table: *mut SystemTable,e: &mut Entry) {
    let Some(charge) = catalog::charge(e.bytes) else { e.state = State::MemoryLimit; return; };
    if charge > catalog::budget(uefi::free_memory(table).unwrap_or(0)) {
        e.state = State::MemoryLimit; return;
    }
    // Enforce aggregate cap independently of the live conventional RAM reserve.
    let len = e.bytes as usize;
    match load_open(file,table,len,e.kind) {
        Ok(data) => { e.state = State::Ready; e.data = Some(data); }
        Err(Error::Firmware(_)) => e.state = State::ReadError,
        Err(_) => e.state = State::Invalid,
    }
}
unsafe fn load_open(file: *mut File,table: *mut SystemTable,len: usize,kind: Kind) -> Result<&'static [u8],Error> {
    let mut prefix = [0u8;8];
    let mut size = prefix.len();
    let status = ((*file).read)(file,&mut size,prefix.as_mut_ptr().cast());
    if status != SUCCESS { return Err(Error::Firmware(status)); }
    if size != prefix.len() || match kind {
        Kind::Dense => &prefix[..4] != b"BRM1",
        Kind::Transformer => &prefix != b"BRQ1\x00\x00\x00\x00",
        Kind::Unsupported => true,
    } { return Err(Error::InvalidFile); }
    let address = uefi::allocate_model(table,len).map_err(Error::Firmware)?;
    ptr::copy_nonoverlapping(prefix.as_ptr(),address,prefix.len());
    let mut offset = prefix.len();
    let result = (|| {
        while offset < len {
            let mut count = (len-offset).min(4*1024*1024);
            let requested = count;
            let status = ((*file).read)(file,&mut count,address.add(offset).cast());
            if status != SUCCESS { return Err(Error::Firmware(status)); }
            if count == 0 || count > requested { return Err(Error::ShortRead); }
            offset += count;
        }
        let mut extra = 0u8;
        let mut count = 1usize;
        let status = ((*file).read)(file,&mut count,(&mut extra as *mut u8).cast());
        if status != SUCCESS { return Err(Error::Firmware(status)); }
        if count != 0 { return Err(Error::TrailingData); }
        let data = slice::from_raw_parts(address,len);
        if kind == Kind::Dense && Model::parse(data).is_err() { return Err(Error::InvalidFile); }
        Ok(data)
    })();
    if result.is_err() { uefi::free_model(table,address,len); }
    result
}
