//! First-fit kernel heap with an address-ordered free list.
//!
//! Every block, free or allocated, starts with a 16-byte header holding the
//! block's total size and the offset of the next free block. The header sits
//! immediately before the payload, so `deallocate` can recover a block from the
//! pointer it was given and needs no lookup table.
//!
//! Blocks are 16-byte aligned and their sizes are multiples of 16, which makes
//! the common alignments free: a request with `align <= 16` never needs padding.
//! A larger alignment moves the payload forward and the skipped prefix is
//! returned to the free list, so nothing is lost.

/// Size of the header that precedes every block payload.
pub const BLOCK_HEADER: usize = 16;
/// Smallest block the free list will track: a header and no payload.
pub const MIN_BLOCK: usize = BLOCK_HEADER;
/// Largest alignment the heap honours. Beyond this a request fails rather than
/// silently returning a badly aligned pointer.
pub const MAX_ALIGN: usize = 4096;
/// A heap smaller than this is refused.
pub const MIN_HEAP_BYTES: usize = 256;

/// End-of-list marker for free-block offsets. Offsets are always well below it.
const NONE: u64 = u64::MAX;

/// What a walk of the free list found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapReport {
    pub blocks: usize,
    pub free_bytes: usize,
    pub largest_free: usize,
}

/// Why a free-list walk rejected the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapError {
    /// A block offset or size falls outside the region.
    OutOfBounds,
    /// A block is smaller than the smallest trackable block.
    TooSmall,
    /// The list is not in ascending address order.
    OutOfOrder,
    /// Two free blocks share bytes.
    Overlap,
}

/// A contiguous region carved into blocks.
#[derive(Debug)]
pub struct Heap {
    base: usize,
    size: usize,
    first_free: u64,
    allocated: usize,
    peak: usize,
    blocks: usize,
    allocations: u64,
    failures: u64,
}

impl Heap {
    pub const fn empty() -> Self {
        Heap {
            base: 0,
            size: 0,
            first_free: NONE,
            allocated: 0,
            peak: 0,
            blocks: 0,
            allocations: 0,
            failures: 0,
        }
    }

    /// Take ownership of a region and turn it into one free block.
    ///
    /// # Safety
    /// The region must be memory nothing else is using, mapped for read and
    /// write.
    pub unsafe fn init(&mut self, base: usize, size: usize) -> bool {
        if base == 0 || base % BLOCK_HEADER != 0 || size < MIN_HEAP_BYTES || size % BLOCK_HEADER != 0
        {
            return false;
        }
        self.base = base;
        self.size = size;
        self.first_free = 0;
        self.allocated = 0;
        self.peak = 0;
        self.blocks = 0;
        self.allocations = 0;
        self.failures = 0;
        self.write_header(0, size, NONE);
        true
    }

    /// Allocate `size` bytes aligned to `align`, or `None` if no block fits.
    ///
    /// # Safety
    /// The heap must have been initialised and the region mapped for writing.
    pub unsafe fn allocate(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        if self.base == 0 {
            return None;
        }
        if align == 0 || !align.is_power_of_two() || align > MAX_ALIGN {
            self.failures += 1;
            return None;
        }
        let need = align_up(size.max(1), BLOCK_HEADER);

        let mut previous = NONE;
        let mut current = self.first_free;
        while current != NONE {
            let block = current as usize;
            let block_size = self.read_size(block);
            let payload = align_up(block + BLOCK_HEADER, align);
            let start = payload - BLOCK_HEADER;
            if payload + need <= block + block_size {
                // Unlink this block; the fragments below are linked back in.
                let next = self.read_next(block);
                if previous == NONE {
                    self.first_free = next;
                } else {
                    self.write_next(previous as usize, next);
                }

                let end = block + block_size;
                let mut used_end = payload + need;
                // A tail too small to hold a header is handed to the caller
                // instead of leaking into an untrackable fragment.
                if end - used_end < MIN_BLOCK {
                    used_end = end;
                }
                if start > block {
                    self.insert_free(block, start - block);
                }
                if used_end < end {
                    self.insert_free(used_end, end - used_end);
                }

                let used_size = used_end - start;
                self.write_header(start, used_size, NONE);
                self.allocated += used_size;
                self.peak = self.peak.max(self.allocated);
                self.blocks += 1;
                self.allocations += 1;
                return Some((self.base + payload) as *mut u8);
            }
            previous = current;
            current = self.read_next(block);
        }
        self.failures += 1;
        None
    }

    /// Return a block. Pointers outside this heap are ignored rather than
    /// corrupting the list.
    ///
    /// # Safety
    /// `pointer` must have come from `allocate` on this heap and not be in use.
    pub unsafe fn deallocate(&mut self, pointer: *mut u8) {
        if pointer.is_null() || self.base == 0 {
            return;
        }
        let address = pointer as usize;
        if address < self.base + BLOCK_HEADER || address >= self.base + self.size {
            return;
        }
        let header = address - self.base - BLOCK_HEADER;
        let size = self.read_size(header);
        if size < MIN_BLOCK || header + size > self.size {
            return;
        }
        self.allocated = self.allocated.saturating_sub(size);
        self.blocks = self.blocks.saturating_sub(1);
        self.insert_free(header, size);
    }

    /// Walk the free list. Used by the boot self-test and the unit tests.
    ///
    /// # Safety
    /// The heap must have been initialised.
    pub unsafe fn report(&self) -> Result<HeapReport, HeapError> {
        let mut report = HeapReport::default();
        let mut previous_end = 0usize;
        let mut current = self.first_free;
        while current != NONE {
            let block = current as usize;
            if block % BLOCK_HEADER != 0 || block >= self.size {
                return Err(HeapError::OutOfBounds);
            }
            let size = self.read_size(block);
            if size < MIN_BLOCK || block + size > self.size {
                return Err(HeapError::OutOfBounds);
            }
            if report.blocks != 0 && block < previous_end {
                return Err(if block + size <= previous_end {
                    HeapError::Overlap
                } else {
                    HeapError::OutOfOrder
                });
            }
            report.blocks += 1;
            report.free_bytes += size;
            report.largest_free = report.largest_free.max(size);
            previous_end = block + size;
            current = self.read_next(block);
        }
        Ok(report)
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn allocated(&self) -> usize {
        self.allocated
    }

    pub fn peak(&self) -> usize {
        self.peak
    }

    pub fn available(&self) -> usize {
        self.size - self.allocated
    }

    pub fn blocks(&self) -> usize {
        self.blocks
    }

    pub fn allocations(&self) -> u64 {
        self.allocations
    }

    pub fn failures(&self) -> u64 {
        self.failures
    }

    pub fn is_ready(&self) -> bool {
        self.base != 0
    }

    fn read_size(&self, block: usize) -> usize {
        unsafe { core::ptr::read_volatile((self.base + block) as *const usize) }
    }

    fn read_next(&self, block: usize) -> u64 {
        unsafe { core::ptr::read_volatile((self.base + block + 8) as *const u64) }
    }

    fn write_next(&mut self, block: usize, next: u64) {
        unsafe { core::ptr::write_volatile((self.base + block + 8) as *mut u64, next) }
    }

    fn write_header(&mut self, block: usize, size: usize, next: u64) {
        unsafe {
            core::ptr::write_volatile((self.base + block) as *mut usize, size);
            core::ptr::write_volatile((self.base + block + 8) as *mut u64, next);
        }
    }

    /// Link a free block in address order, merging it with free neighbours.
    fn insert_free(&mut self, block: usize, size: usize) {
        let mut previous = NONE;
        let mut current = self.first_free;
        while current != NONE && (current as usize) < block {
            previous = current;
            current = self.read_next(current as usize);
        }

        self.write_header(block, size, current);
        if previous == NONE {
            self.first_free = block as u64;
        } else {
            self.write_next(previous as usize, block as u64);
        }

        // Merge with the following block if they now touch.
        if current != NONE && block + self.read_size(block) == current as usize {
            let merged = self.read_size(block) + self.read_size(current as usize);
            let after = self.read_next(current as usize);
            self.write_header(block, merged, after);
        }
        // Then with the preceding block, using the size just merged.
        if previous != NONE {
            let previous_block = previous as usize;
            if previous_block + self.read_size(previous_block) == block {
                let merged = self.read_size(previous_block) + self.read_size(block);
                let after = self.read_next(block);
                self.write_header(previous_block, merged, after);
            }
        }
    }
}

const fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::addr_of_mut;

    #[repr(align(4096))]
    struct Area([u8; 64 * 1024]);

    static mut SMALL: Area = Area([0; 64 * 1024]);
    static mut MEDIUM: Area = Area([0; 64 * 1024]);
    static mut ALIGNED: Area = Area([0; 64 * 1024]);
    static mut CHURN: Area = Area([0; 64 * 1024]);
    static mut TIGHT: Area = Area([0; 64 * 1024]);

    fn small() -> *mut u8 {
        unsafe { addr_of_mut!(SMALL.0).cast::<u8>() }
    }

    fn medium() -> *mut u8 {
        unsafe { addr_of_mut!(MEDIUM.0).cast::<u8>() }
    }

    fn churn() -> *mut u8 {
        unsafe { addr_of_mut!(CHURN.0).cast::<u8>() }
    }

    fn aligned() -> *mut u8 {
        unsafe { addr_of_mut!(ALIGNED.0).cast::<u8>() }
    }

    fn tight() -> *mut u8 {
        unsafe { addr_of_mut!(TIGHT.0).cast::<u8>() }
    }

    fn heap_over(area: *mut u8, size: usize) -> Heap {
        let mut heap = Heap::empty();
        assert!(unsafe { heap.init(area as usize, size) }, "init refused");
        heap
    }

    #[test]
    fn init_rejects_regions_it_cannot_manage() {
        let _lock = crate::test_lock::acquire();
        let base = small() as usize;
        let mut heap = Heap::empty();
        assert!(!unsafe { heap.init(0, 4096) });
        assert!(!unsafe { heap.init(base + 8, 4096) });
        assert!(!unsafe { heap.init(base, MIN_HEAP_BYTES - 16) });
        assert!(!unsafe { heap.init(base, 1000) });
        assert!(!heap.is_ready());
        assert_eq!(unsafe { heap.allocate(8, 8) }, None);
        assert_eq!(heap.allocations(), 0);
    }

    #[test]
    fn allocations_are_distinct_aligned_and_writable() {
        let _lock = crate::test_lock::acquire();
        let base = small() as usize;
        let mut heap = heap_over(small(), 4096);

        let a = unsafe { heap.allocate(16, 8) }.expect("a");
        let b = unsafe { heap.allocate(64, 16) }.expect("b");
        let c = unsafe { heap.allocate(1000, 8) }.expect("c");
        for (name, pointer, align) in [("a", a, 8usize), ("b", b, 16), ("c", c, 8)] {
            let address = pointer as usize;
            assert!(address >= base && address < base + 4096, "{name} outside heap");
            assert_eq!(address % align, 0, "{name} misaligned");
        }
        // No two live allocations overlap.
        let mut spans = [(a as usize, 16usize), (b as usize, 64), (c as usize, 1000)];
        spans.sort_unstable();
        for pair in spans.windows(2) {
            assert!(
                pair[0].0 + pair[0].1 <= pair[1].0,
                "allocations overlap: {pair:?}"
            );
        }
        // The memory is really ours to write.
        unsafe {
            core::ptr::write_bytes(a, 0x11, 16);
            core::ptr::write_bytes(c, 0x22, 1000);
            assert_eq!(core::ptr::read_volatile(a), 0x11);
            assert_eq!(core::ptr::read_volatile(c.add(999)), 0x22);
        }
        assert_eq!(heap.allocations(), 3);
        assert_eq!(heap.blocks(), 3);
        assert!(heap.allocated() >= 16 + 64 + 1000);
    }

    #[test]
    fn free_list_accounting_covers_every_byte() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(medium(), 64 * 1024);
        let mut check = |heap: &Heap| {
            let report = unsafe { heap.report() }.expect("valid free list");
            assert_eq!(
                report.free_bytes + heap.allocated(),
                heap.size(),
                "bytes lost: {report:?} allocated={}",
                heap.allocated()
            );
        };
        check(&heap);
        let mut held = [core::ptr::null_mut(); 8];
        for (index, slot) in held.iter_mut().enumerate() {
            *slot = unsafe { heap.allocate(24 + index * 40, 8) }.expect("allocation");
            check(&heap);
        }
        for pointer in held {
            unsafe { heap.deallocate(pointer) };
            check(&heap);
        }
        assert_eq!(heap.allocated(), 0);
        assert_eq!(heap.blocks(), 0);
        // One block again, because everything coalesced.
        let report = unsafe { heap.report() }.expect("valid");
        assert_eq!(report.blocks, 1, "fragments left after freeing everything");
        assert_eq!(report.free_bytes, 64 * 1024);
    }

    #[test]
    fn freed_blocks_are_reused_for_larger_requests() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(churn(), 64 * 1024);
        // Carve the heap into a run of small live blocks.
        let mut held = [core::ptr::null_mut(); 16];
        for slot in held.iter_mut() {
            *slot = unsafe { heap.allocate(256, 8) }.expect("small block");
        }
        // No single free gap is large enough for this.
        assert_eq!(unsafe { heap.allocate(60 * 1024, 8) }, None);
        assert_eq!(heap.failures(), 1);
        // Releasing them all coalesces back into one block that does fit.
        for pointer in held {
            unsafe { heap.deallocate(pointer) };
        }
        let big = unsafe { heap.allocate(60 * 1024, 8) }.expect("coalesced block");
        assert!(big as usize >= churn() as usize);
        unsafe { core::ptr::write_bytes(big, 0x5a, 60 * 1024) };
        assert_eq!(unsafe { core::ptr::read_volatile(big.add(60 * 1024 - 1)) }, 0x5a);
    }

    #[test]
    fn large_alignments_are_honoured_and_waste_nothing() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(aligned(), 64 * 1024);
        for align in [16usize, 32, 64, 256, 4096] {
            let pointer = unsafe { heap.allocate(100, align) }.expect("aligned block");
            assert_eq!(pointer as usize % align, 0, "align {align}");
            let report = unsafe { heap.report() }.expect("valid");
            assert_eq!(report.free_bytes + heap.allocated(), heap.size());
            unsafe { heap.deallocate(pointer) };
        }
        // After all that churn the heap is still one whole block.
        let report = unsafe { heap.report() }.expect("valid");
        assert_eq!(report.blocks, 1);
        assert_eq!(report.free_bytes, 64 * 1024);
    }

    #[test]
    fn rejects_unsupported_alignment_and_oversized_requests() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(tight(), 4096);
        assert_eq!(unsafe { heap.allocate(8, 3) }, None, "not a power of two");
        assert_eq!(unsafe { heap.allocate(8, 0) }, None);
        assert_eq!(unsafe { heap.allocate(8, MAX_ALIGN * 2) }, None);
        assert_eq!(unsafe { heap.allocate(4096, 8) }, None, "larger than the heap");
        assert_eq!(heap.failures(), 4);
        // The failures left the heap usable.
        assert!(unsafe { heap.allocate(128, 8) }.is_some());
    }

    #[test]
    fn foreign_pointers_are_ignored() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(small(), 4096);
        let pointer = unsafe { heap.allocate(64, 8) }.expect("block");
        let allocated = heap.allocated();

        // Null, a stack address and an address past the end change nothing.
        unsafe { heap.deallocate(core::ptr::null_mut()) };
        let outsider = 1usize as *mut u8;
        unsafe { heap.deallocate(outsider) };
        unsafe { heap.deallocate((small() as usize + 8192) as *mut u8) };
        assert_eq!(heap.allocated(), allocated);
        assert_eq!(heap.blocks(), 1);

        unsafe { heap.deallocate(pointer) };
        assert_eq!(heap.allocated(), 0);
        assert_eq!(heap.blocks(), 0);
    }

    #[test]
    fn zero_sized_requests_still_return_unique_blocks() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(tight(), 4096);
        let a = unsafe { heap.allocate(0, 8) }.expect("a");
        let b = unsafe { heap.allocate(0, 8) }.expect("b");
        assert_ne!(a, b);
        assert_eq!(heap.blocks(), 2);
        unsafe {
            heap.deallocate(a);
            heap.deallocate(b);
        }
        assert_eq!(heap.allocated(), 0);
    }

    #[test]
    fn report_detects_a_corrupted_list() {
        let _lock = crate::test_lock::acquire();
        let mut heap = heap_over(medium(), 4096);
        let a = unsafe { heap.allocate(64, 8) }.expect("a");
        let b = unsafe { heap.allocate(64, 8) }.expect("b");
        unsafe {
            heap.deallocate(a);
            heap.deallocate(b);
        }
        // Point the head at a block that claims to be larger than the heap.
        heap.first_free = 0;
        unsafe { core::ptr::write_volatile((heap.base) as *mut usize, 1 << 20) };
        assert_eq!(unsafe { heap.report() }, Err(HeapError::OutOfBounds));
    }

    #[test]
    fn header_and_minimum_block_sizes_agree() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(BLOCK_HEADER, 16);
        assert_eq!(MIN_BLOCK, BLOCK_HEADER);
        assert_eq!(align_up(1, 16), 16);
        assert_eq!(align_up(16, 16), 16);
        assert_eq!(align_up(17, 16), 32);
    }
}
