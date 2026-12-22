//! Global allocator: forwards `alloc` requests to the kernel heap.
//!
//! The kernel is single core and no interrupt handler allocates, so a raw
//! reference to the heap needs no lock. `heap::allocate` still refuses
//! anything it cannot satisfy, so an over-large request fails at the call site
//! instead of panicking inside the allocator.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;
use bedrock::heap::{Heap, HeapError, HeapReport};

static mut HEAP: Heap = Heap::empty();

pub struct KernelAllocator;

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        kernel_heap()
            .allocate(layout.size(), layout.align())
            .unwrap_or(ptr::null_mut())
    }

    unsafe fn dealloc(&self, pointer: *mut u8, _layout: Layout) {
        kernel_heap().deallocate(pointer)
    }
}

unsafe fn kernel_heap() -> &'static mut Heap {
    &mut *ptr::addr_of_mut!(HEAP)
}

/// Hand a contiguous region to the heap. Returns false if the region is not
/// one the heap can manage.
///
/// # Safety
/// The region must be memory nothing else is using.
pub unsafe fn init(base: usize, size: usize) -> bool {
    kernel_heap().init(base, size)
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub ready: bool,
    pub size: usize,
    pub allocated: usize,
    pub available: usize,
    pub peak: usize,
    pub blocks: usize,
    pub allocations: u64,
    pub failures: u64,
}

pub fn stats() -> Stats {
    let heap = unsafe { &*ptr::addr_of!(HEAP) };
    Stats {
        ready: heap.is_ready(),
        size: heap.size(),
        allocated: heap.allocated(),
        available: heap.available(),
        peak: heap.peak(),
        blocks: heap.blocks(),
        allocations: heap.allocations(),
        failures: heap.failures(),
    }
}

/// Walk the free list and confirm that the free blocks plus the live blocks
/// account for the whole region. Any other answer means the list lost or
/// duplicated a block.
///
/// # Safety
/// The heap must have been initialised.
pub unsafe fn report() -> Result<HeapReport, HeapError> {
    let heap = &*ptr::addr_of!(HEAP);
    let report = heap.report()?;
    if report.free_bytes + heap.allocated() != heap.size() {
        return Err(HeapError::Overlap);
    }
    Ok(report)
}
