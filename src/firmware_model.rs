//! Read a model using the platform's native UEFI filesystem and storage
//! drivers, before ExitBootServices. No external host program or QEMU DMA
//! transport is required for this path.
use crate::uefi::{self, Guid, Handle, Status, SystemTable, SUCCESS};
use bedrock::qwen::MODEL_BYTES;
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

/// Try the same EFI volume that launched this image. Model RAM is loader-owned
/// and remains reserved after ExitBootServices. Firmware file handles are
/// always closed before handoff. Missing file/unsupported filesystem is fine.
pub unsafe fn load(image: Handle, table: *mut SystemTable) -> Result<Option<&'static [u8]>,Error> {
    let Some(raw) = uefi::handle_protocol(table,image,&LOADED_IMAGE) else { return Ok(None); };
    let device = (*raw.cast::<LoadedImage>()).device;
    let Some(raw) = uefi::handle_protocol(table,device,&SIMPLE_FS) else { return Ok(None); };
    let fs = raw.cast::<SimpleFs>();
    let mut root = ptr::null_mut();
    let status = ((*fs).open_volume)(fs,&mut root);
    if status != SUCCESS || root.is_null() { return Err(Error::Firmware(status)); }
    let mut name = [0u16;32];
    for (i, &byte) in b"\\EFI\\BOOT\\QWEN.BRQ".iter().enumerate() { name[i] = byte as u16; }
    let mut file = ptr::null_mut();
    // EFI_FILE_MODE_READ only. Never create, resize, or write the model.
    let status = ((*root).open)(root,&mut file,name.as_ptr(),1,0);
    let _ = ((*root).close)(root);
    if status == NOT_FOUND { return Ok(None); }
    if status != SUCCESS || file.is_null() { return Err(Error::Firmware(status)); }
    let result = load_open(file,table);
    let _ = ((*file).close)(file);
    result.map(Some)
}

unsafe fn load_open(file: *mut File,table: *mut SystemTable) -> Result<&'static [u8],Error> {
    let mut prefix = [0u8;8];
    let mut size = prefix.len();
    let status = ((*file).read)(file,&mut size,prefix.as_mut_ptr().cast());
    if status != SUCCESS { return Err(Error::Firmware(status)); }
    if size != prefix.len() || &prefix != b"BRQ1\x00\x00\x00\x00" {
        return Err(Error::InvalidFile);
    }
    let address = uefi::allocate_model(table,MODEL_BYTES).map_err(Error::Firmware)?;
    ptr::copy_nonoverlapping(prefix.as_ptr(),address,prefix.len());
    let mut offset = prefix.len();
    let result = (|| {
        while offset < MODEL_BYTES {
            let mut count = (MODEL_BYTES-offset).min(4*1024*1024);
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
        Ok(slice::from_raw_parts(address,MODEL_BYTES))
    })();
    if result.is_err() { uefi::free_model(table,address,MODEL_BYTES); }
    result
}
