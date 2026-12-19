//! QEMU fw_cfg DMA model transport. No filesystem or host inference service.
//! Used only with QEMU's documented x86 I/O port device.
use core::{arch::asm, ptr, sync::atomic::{compiler_fence, Ordering}};

const SELECTOR: u16 = 0x510;
const DATA: u16 = 0x511;
const DMA_HIGH: u16 = 0x514;
const DMA_LOW: u16 = 0x518;
const READ: u32 = 2;
const SELECT: u32 = 8;
const MAX_FILE: usize = 600 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct File { pub key: u16, pub size: usize }
#[derive(Debug)]
pub enum Error { Unsupported, InvalidDirectory, Size, Dma }

unsafe fn select(key: u16) {
    asm!("out dx, ax", in("dx") SELECTOR, in("ax") key, options(nostack, preserves_flags));
}
unsafe fn byte() -> u8 {
    let result: u8;
    asm!("in al, dx", in("dx") DATA, out("al") result, options(nostack, preserves_flags));
    result
}
unsafe fn bytes<const N: usize>() -> [u8; N] {
    let mut result = [0; N];
    for b in &mut result { *b = byte(); }
    result
}
pub unsafe fn find(name: &[u8]) -> Result<Option<File>, Error> {
    select(0);
    if bytes::<4>() != *b"QEMU" { return Ok(None); }
    select(1);
    if u32::from_le_bytes(bytes::<4>()) & 2 == 0 { return Err(Error::Unsupported); }
    select(0x19);
    let count = u32::from_be_bytes(bytes::<4>());
    if count > 4096 { return Err(Error::InvalidDirectory); }
    for _ in 0..count {
        let size = u32::from_be_bytes(bytes::<4>()) as usize;
        let key = u16::from_be_bytes(bytes::<2>());
        let _ = bytes::<2>();
        let n = bytes::<56>();
        let end = n.iter().position(|&b| b == 0).unwrap_or(56);
        if &n[..end] == name {
            if size == 0 || size > MAX_FILE { return Err(Error::Size); }
            return Ok(Some(File { key, size }));
        }
    }
    Ok(None)
}

#[repr(C, align(16))]
struct Transfer { control: u32, length: u32, address: u64 }

/// Copy into loader-owned identity-mapped RAM reserved with AllocatePages.
/// The synchronous device writes status into a physical DMA descriptor.
pub unsafe fn read(file: File, destination: *mut u8) -> Result<(), Error> {
    let mut written = 0;
    while written < file.size {
        let count = (file.size - written).min(16 * 1024 * 1024);
        let command = READ | if written == 0 { SELECT | ((file.key as u32) << 16) } else { 0 };
        let mut descriptor = Transfer {
            control: command.to_be(),
            length: (count as u32).to_be(),
            address: (destination.add(written) as u64).to_be(),
        };
        let physical = ptr::addr_of_mut!(descriptor) as u64;
        compiler_fence(Ordering::SeqCst);
        asm!("out dx, eax", in("dx") DMA_HIGH, in("eax") ((physical >> 32) as u32).to_be(), options(nostack, preserves_flags));
        asm!("out dx, eax", in("dx") DMA_LOW, in("eax") (physical as u32).to_be(), options(nostack, preserves_flags));
        let mut done = false;
        for _ in 0..1_000_000 {
            let status = u32::from_be(ptr::read_volatile(ptr::addr_of!(descriptor.control)));
            if status & 1 != 0 { return Err(Error::Dma); }
            if status == 0 { done = true; break; }
            core::hint::spin_loop();
        }
        if !done { return Err(Error::Dma); }
        compiler_fence(Ordering::SeqCst);
        written += count;
    }
    Ok(())
}
