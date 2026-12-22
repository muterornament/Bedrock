//! A bump allocator over one physically contiguous region, for device memory.
//!
//! A NIC does not read the descriptor rings through the CPU's page tables: it
//! walks them by physical address. So the rings and their buffers have to be
//! contiguous in physical memory, which the frame allocator cannot promise — it
//! hands out one 4 KiB frame at a time from a free list that fragments as soon
//! as anything is released.
//!
//! The answer is a region carved out at boot and never handed back: everything
//! taken from it lives for as long as the kernel does. That makes a bump
//! pointer the right allocator rather than a compromise — there is nothing to
//! free, so there is no free list, no coalescing, and no way to fragment.
//!
//! Nothing here touches hardware, so it is all tested on the host.

/// Smallest pool worth carving.
pub const MIN_BYTES: u64 = 16 * 1024;
/// Largest pool this milestone carves.
pub const MAX_BYTES: u64 = 256 * 1024;
/// The pool must be page aligned, since it comes out of a frame-aligned region.
pub const PAGE: u64 = 4096;
/// Largest alignment a request may ask for.
pub const MAX_ALIGN: u64 = 4096;

const fn align_up(value: u64, align: u64) -> Option<u64> {
    match value.checked_add(align - 1) {
        Some(sum) => Some(sum & !(align - 1)),
        None => None,
    }
}

/// A contiguous region handed out front to back.
#[derive(Clone, Copy, Debug)]
pub struct Pool {
    base: u64,
    size: u64,
    used: u64,
    peak: u64,
    allocations: usize,
    failures: usize,
}

impl Pool {
    pub const fn empty() -> Self {
        Pool { base: 0, size: 0, used: 0, peak: 0, allocations: 0, failures: 0 }
    }

    /// Take ownership of a region.
    ///
    /// Rejects anything that is not page aligned and a whole number of pages,
    /// because a misaligned base would put every descriptor off by the same
    /// amount and a short pool would be a silent truncation.
    pub fn init(&mut self, base: u64, size: u64) -> bool {
        if base == 0 || base % PAGE != 0 || size < MIN_BYTES || size % PAGE != 0 {
            return false;
        }
        self.base = base;
        self.size = size;
        self.used = 0;
        self.peak = 0;
        self.allocations = 0;
        self.failures = 0;
        true
    }

    /// Reserve `bytes` aligned to `align`, returning the physical address.
    ///
    /// `None` when the request cannot be met, which leaves the pool untouched:
    /// a failed request must not consume the space it would have used.
    pub fn allocate(&mut self, bytes: u64, align: u64) -> Option<u64> {
        if self.base == 0 || bytes == 0 || align == 0 || !align.is_power_of_two() || align > MAX_ALIGN
        {
            self.failures += 1;
            return None;
        }
        let start = align_up(self.base.checked_add(self.used)?, align)?;
        let offset = start.checked_sub(self.base)?;
        let end = offset.checked_add(bytes)?;
        if end > self.size {
            self.failures += 1;
            return None;
        }
        self.used = end;
        self.peak = self.peak.max(self.used);
        self.allocations += 1;
        Some(start)
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn available(&self) -> u64 {
        self.size - self.used
    }

    pub fn peak(&self) -> u64 {
        self.peak
    }

    pub fn allocations(&self) -> usize {
        self.allocations
    }

    pub fn failures(&self) -> usize {
        self.failures
    }

    pub fn is_ready(&self) -> bool {
        self.base != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(size: u64) -> Pool {
        let mut pool = Pool::empty();
        assert!(pool.init(0x10_0000, size), "init refused {size}");
        pool
    }

    #[test]
    fn init_rejects_regions_it_cannot_manage() {
        let _lock = crate::test_lock::acquire();
        let mut pool = Pool::empty();
        assert!(!pool.init(0, 64 * 1024), "no base");
        assert!(!pool.init(0x10_0001, 64 * 1024), "misaligned base");
        assert!(!pool.init(0x10_0000, MIN_BYTES - PAGE), "too small");
        assert!(!pool.init(0x10_0000, 64 * 1024 + 1), "not whole pages");
        assert!(!pool.is_ready());
        assert_eq!(pool.allocate(16, 16), None);
    }

    #[test]
    fn allocations_are_aligned_and_never_overlap() {
        let _lock = crate::test_lock::acquire();
        let mut pool = pool(64 * 1024);
        let first = pool.allocate(16, 16).expect("first");
        assert_eq!(first, 0x10_0000);
        // A 64-byte alignment skips forward from the end of the last block.
        let second = pool.allocate(16, 64).expect("second");
        assert_eq!(second % 64, 0);
        assert!(second >= first + 16, "blocks overlap");
        let third = pool.allocate(4096, 4096).expect("third");
        assert_eq!(third % 4096, 0);
        assert!(third >= second + 16);
        assert_eq!(pool.allocations(), 3);
        // Used space covers every block plus any alignment gap.
        assert_eq!(pool.used(), third + 4096 - 0x10_0000);
    }

    #[test]
    fn a_failed_request_consumes_nothing() {
        let _lock = crate::test_lock::acquire();
        let mut pool = pool(16 * 1024);
        let before = pool.used();
        assert_eq!(pool.allocate(32 * 1024, 16), None, "larger than the pool");
        assert_eq!(pool.used(), before, "a refusal must not move the pointer");
        assert_eq!(pool.failures(), 1);
        // The pool is still usable afterwards.
        assert!(pool.allocate(1024, 16).is_some());
    }

    #[test]
    fn requests_that_cannot_be_satisfied_are_refused() {
        let _lock = crate::test_lock::acquire();
        let mut pool = pool(16 * 1024);
        assert_eq!(pool.allocate(0, 16), None, "zero bytes");
        assert_eq!(pool.allocate(16, 0), None, "zero alignment");
        assert_eq!(pool.allocate(16, 3), None, "not a power of two");
        assert_eq!(pool.allocate(16, MAX_ALIGN * 2), None, "alignment too large");
        assert_eq!(pool.failures(), 4);
        assert_eq!(pool.allocations(), 0);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn the_pool_fills_exactly_and_then_stops() {
        let _lock = crate::test_lock::acquire();
        let mut pool = pool(16 * 1024);
        let mut taken = 0;
        // 4 KiB blocks at 4 KiB alignment tile the pool with no gaps.
        while pool.allocate(4096, 4096).is_some() {
            taken += 1;
        }
        assert_eq!(taken, 4);
        assert_eq!(pool.used(), pool.size());
        assert_eq!(pool.available(), 0);
        assert_eq!(pool.peak(), pool.size());
        assert!(pool.failures() >= 1);
    }

    #[test]
    fn alignment_gaps_are_counted_against_the_pool() {
        let _lock = crate::test_lock::acquire();
        let mut pool = pool(16 * 1024);
        // One byte at 4 KiB alignment costs a whole page.
        let first = pool.allocate(1, 4096).expect("first");
        assert_eq!(first, 0x10_0000);
        assert_eq!(pool.used(), 1);
        // The next 4 KiB request has to skip to the next page boundary.
        let second = pool.allocate(4096, 4096).expect("second");
        assert_eq!(second, 0x10_1000);
        // The bump pointer is now at the end of the second block, so the 4095
        // bytes skipped to reach the page boundary are counted as used.
        assert_eq!(pool.used(), 8192);
        assert_eq!(pool.available(), 16 * 1024 - 8192);
    }

    #[test]
    fn a_fresh_pool_reports_itself_empty() {
        let _lock = crate::test_lock::acquire();
        let pool = pool(32 * 1024);
        assert!(pool.is_ready());
        assert_eq!(pool.base(), 0x10_0000);
        assert_eq!(pool.size(), 32 * 1024);
        assert_eq!(pool.used(), 0);
        assert_eq!(pool.available(), 32 * 1024);
        assert_eq!(pool.peak(), 0);
        assert_eq!(pool.allocations(), 0);
        assert_eq!(pool.failures(), 0);
        // Re-initialising resets the accounting.
        let mut pool = pool;
        pool.allocate(4096, 16).unwrap();
        assert_eq!(pool.used(), 4096);
        assert!(pool.init(0x20_0000, 32 * 1024));
        assert_eq!(pool.used(), 0);
        assert_eq!(pool.base(), 0x20_0000);
    }
}
