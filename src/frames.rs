//! The kernel's physical frame allocator instance.

use core::ptr;
use bedrock::page::{FrameAllocator, Region};

/// Most frames one `frames test` request may take at once.
pub const MAX_TEST_FRAMES: usize = 16;

static mut FRAMES: FrameAllocator = FrameAllocator::empty();

/// Build the free list from the conventional regions.
///
/// `carved` names the region that became the heap, and `remainder` is what is
/// left of it, so the heap is not also handed out as frames.
///
/// # Safety
/// Must run once, after the boot-services handoff, before any other code takes
/// a frame.
pub unsafe fn init(regions: &[Region], carved: Option<usize>, remainder: Region) -> u64 {
    let allocator = &mut *ptr::addr_of_mut!(FRAMES);
    let mut added = 0;
    for (index, region) in regions.iter().enumerate() {
        let effective = if Some(index) == carved { remainder } else { *region };
        if !effective.is_empty() {
            added += allocator.add_region(effective);
        }
    }
    added
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

pub fn stats() -> Stats {
    let allocator = unsafe { &*ptr::addr_of!(FRAMES) };
    Stats {
        total: allocator.total(),
        used: allocator.used(),
        free: allocator.free(),
        total_bytes: allocator.bytes(),
        free_bytes: allocator.free_bytes(),
    }
}

/// Take one frame for the kernel's own use, such as the page tables.
///
/// # Safety
/// Must run after `init`.
pub unsafe fn reserve() -> Option<u64> {
    let allocator = &mut *ptr::addr_of_mut!(FRAMES);
    allocator.allocate()
}

/// Return a frame taken by `reserve`.
///
/// # Safety
/// The frame must come from `reserve` and not be in use.
pub unsafe fn give_back(frame: u64) -> bool {
    let allocator = &mut *ptr::addr_of_mut!(FRAMES);
    allocator.release(frame)
}

/// Take, check and return `count` frames.
///
/// Every frame must come back aligned, distinct and cleared, and every frame
/// must be accepted back by `release`. That is the whole contract the heap and
/// any future paging code rely on, so it is exercised on the real memory map
/// rather than a simulation.
///
/// # Safety
/// Must run after `init`, on a boot CPU that owns all of memory.
pub unsafe fn self_test(count: u64) -> Result<u64, &'static str> {
    let allocator = &mut *ptr::addr_of_mut!(FRAMES);
    let wanted = count.min(MAX_TEST_FRAMES as u64);
    if wanted == 0 {
        return Err("count-zero");
    }
    let mut taken = [0u64; MAX_TEST_FRAMES];
    let mut got = 0usize;
    while (got as u64) < wanted {
        let frame = match allocator.allocate() {
            Some(frame) => frame,
            None => {
                release_all(allocator, &taken[..got]);
                return Err("frames-exhausted");
            }
        };
        if frame % bedrock::page::FRAME_BYTES != 0 {
            release_all(allocator, &taken[..got]);
            return Err("frame-misaligned");
        }
        if core::ptr::read_volatile(frame as *const u64) != 0 {
            release_all(allocator, &taken[..got]);
            return Err("frame-not-cleared");
        }
        if taken[..got].contains(&frame) {
            release_all(allocator, &taken[..got]);
            return Err("frame-repeated");
        }
        taken[got] = frame;
        got += 1;
    }
    if !release_all(allocator, &taken[..got]) {
        return Err("release-refused");
    }
    Ok(got as u64)
}

unsafe fn release_all(allocator: &mut FrameAllocator, frames: &[u64]) -> bool {
    let mut ok = true;
    for &frame in frames {
        if !allocator.release(frame) {
            ok = false;
        }
    }
    ok
}
