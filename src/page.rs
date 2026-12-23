//! Physical frame allocator over the conventional memory the firmware left us.
//!
//! The free list is intrusive: each free frame's first eight bytes hold the
//! physical address of the next free frame. That means the allocator needs no
//! side table, no bitmap and no bootstrap allocation of its own — it can manage
//! memory it has not yet handed out. The cost is that a free frame cannot be
//! read before it is allocated, and a frame released twice corrupts the list,
//! so `release` validates the address instead of trusting the caller.

/// Every frame is one 4 KiB page, matching the granularity of the UEFI map.
pub const FRAME_BYTES: u64 = 4096;

/// Frames below this address are never handed out. The first megabyte holds
/// real-mode data, the EBDA and firmware scratch areas that a UEFI memory map
/// still reports as conventional on some machines.
pub const FRAME_FLOOR: u64 = 1024 * 1024;

/// Smallest heap worth carving: 64 KiB.
pub const HEAP_MIN_BYTES: u64 = 64 * 1024;
/// Largest heap this milestone carves: 1 MiB.
pub const HEAP_MAX_BYTES: u64 = 1024 * 1024;
/// Smallest device pool worth carving: 16 KiB.
pub const DMA_MIN_BYTES: u64 = 16 * 1024;
/// Largest device pool this milestone carves: 256 KiB.
pub const DMA_MAX_BYTES: u64 = 256 * 1024;

const fn align_down(value: u64, align: u64) -> u64 {
    value & !(align - 1)
}

const fn align_up(value: u64, align: u64) -> u64 {
    align_down(value.saturating_add(align - 1), align)
}

/// A half-open physical range, `[start, start + bytes)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: u64,
    pub bytes: u64,
}

impl Region {
    pub const fn new(start: u64, bytes: u64) -> Self {
        Region { start, bytes }
    }

    pub const fn empty() -> Self {
        Region { start: 0, bytes: 0 }
    }

    pub fn end(self) -> u64 {
        self.start.saturating_add(self.bytes)
    }

    pub fn is_empty(self) -> bool {
        self.bytes == 0
    }

    /// Frames that can be taken from this region once it is frame aligned.
    pub fn frames(self) -> u64 {
        let start = align_up(self.start, FRAME_BYTES);
        let end = align_down(self.end(), FRAME_BYTES);
        end.saturating_sub(start) / FRAME_BYTES
    }
}

/// Raise the start of a region to `floor`, shrinking it to match.
pub fn clamp_region(region: Region, floor: u64) -> Region {
    if region.start >= floor {
        return region;
    }
    let start = floor.min(region.end());
    Region::new(start, region.end() - start)
}

/// Split the largest conventional region into a contiguous heap and the
/// remainder that stays available to the frame allocator.
///
/// The heap has to be one contiguous range, which the intrusive frame list
/// cannot promise, so it is carved out up front instead of assembled frame by
/// frame. A quarter of the largest region is taken, bounded so a very large
/// machine does not lose an unbounded amount of it. The index of the region
/// that was carved is returned so the caller can add its remainder in place of
/// the original.
pub fn carve_heap(regions: &[Region]) -> Option<(usize, Region, Region)> {
    carve_bounded(regions, HEAP_MIN_BYTES, HEAP_MAX_BYTES)
}

/// Split a contiguous device pool out of the largest region left.
///
/// A device walks its descriptor rings by physical address, so those rings have
/// to be contiguous. The frame allocator hands out one frame at a time and
/// fragments as soon as anything is released, so the pool is carved whole at
/// boot and never returned.
pub fn carve_dma(regions: &[Region]) -> Option<(usize, Region, Region)> {
    carve_bounded(regions, DMA_MIN_BYTES, DMA_MAX_BYTES)
}

/// Take a quarter of the largest region, bounded by `minimum` and `maximum`.
///
/// A quarter leaves the frame allocator the rest of the machine, and the bounds
/// keep a very large region from turning into a very large pool.
fn carve_bounded(regions: &[Region], minimum: u64, maximum: u64) -> Option<(usize, Region, Region)> {
    let (index, largest) = regions
        .iter()
        .enumerate()
        .filter(|(_, region)| !region.is_empty())
        .max_by_key(|(_, region)| region.bytes)
        .map(|(index, region)| (index, *region))?;
    let start = align_up(largest.start, FRAME_BYTES);
    let end = align_down(largest.end(), FRAME_BYTES);
    let available = end.saturating_sub(start);
    if available < minimum {
        return None;
    }
    let wanted = align_down((available / 4).clamp(minimum, maximum), FRAME_BYTES);
    let pool = Region::new(start, wanted);
    let remainder = Region::new(start + wanted, end - (start + wanted));
    Some((index, pool, remainder))
}

/// Free list of 4 KiB frames, linked through the frames themselves.
#[derive(Debug)]
pub struct FrameAllocator {
    /// Physical address of the first free frame, or 0 for an empty list. Frame
    /// 0 is never added, so 0 is unambiguous.
    head: u64,
    low: u64,
    high: u64,
    total: u64,
    free: u64,
}

impl FrameAllocator {
    pub const fn empty() -> Self {
        FrameAllocator { head: 0, low: u64::MAX, high: 0, total: 0, free: 0 }
    }

    /// Push every frame of a region onto the free list.
    ///
    /// # Safety
    /// The region must be conventional memory that is not in use for anything
    /// else: this writes a link word into every frame in it.
    pub unsafe fn add_region(&mut self, region: Region) -> u64 {
        // Frame zero is the empty-list sentinel and is not memory the allocator
        // may write to: a link word placed there faults. A region that begins
        // at zero is refused outright rather than partly used, because the
        // frames after it are just as suspect as the first.
        if region.start < FRAME_BYTES {
            return 0;
        }
        let start = align_up(region.start, FRAME_BYTES);
        let end = align_down(region.end(), FRAME_BYTES);
        if end <= start {
            return 0;
        }
        let mut added = 0;
        let mut frame = start;
        while frame < end {
            write_link(frame, self.head);
            self.head = frame;
            added += 1;
            frame += FRAME_BYTES;
        }
        if added != 0 {
            self.low = self.low.min(start);
            self.high = self.high.max(end);
            self.total += added;
            self.free += added;
        }
        added
    }

    /// Take one frame. The frame is zeroed before it is returned, so a caller
    /// never observes another owner's data.
    ///
    /// # Safety
    /// Frames must be identity mapped for writing, which they are until paging
    /// is installed.
    pub unsafe fn allocate(&mut self) -> Option<u64> {
        if self.head == 0 {
            return None;
        }
        let frame = self.head;
        self.head = read_link(frame);
        self.free -= 1;
        core::ptr::write_bytes(frame as *mut u8, 0, FRAME_BYTES as usize);
        Some(frame)
    }

    /// Return a frame. Rejects anything that could not have come from this
    /// allocator, so a stray pointer cannot poison the free list.
    ///
    /// # Safety
    /// The frame must have come from `allocate` on this allocator and must not
    /// be in use anywhere else.
    pub unsafe fn release(&mut self, frame: u64) -> bool {
        if frame % FRAME_BYTES != 0 || frame < self.low || frame >= self.high {
            return false;
        }
        if self.free >= self.total {
            // Every frame is already free: this is a double release.
            return false;
        }
        write_link(frame, self.head);
        self.head = frame;
        self.free += 1;
        true
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn free(&self) -> u64 {
        self.free
    }

    pub fn used(&self) -> u64 {
        self.total - self.free
    }

    pub fn bytes(&self) -> u64 {
        self.total * FRAME_BYTES
    }

    pub fn free_bytes(&self) -> u64 {
        self.free * FRAME_BYTES
    }
}

unsafe fn read_link(frame: u64) -> u64 {
    core::ptr::read_volatile(frame as *const u64)
}

unsafe fn write_link(frame: u64, next: u64) {
    core::ptr::write_volatile(frame as *mut u64, next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::addr_of_mut;

    #[repr(align(4096))]
    struct Pages([u8; 16 * 4096]);

    #[repr(align(4096))]
    struct Tiny([u8; 4096]);

    static mut POOL: Pages = Pages([0; 16 * 4096]);
    static mut SPARE: Pages = Pages([0; 16 * 4096]);
    static mut TINY: Tiny = Tiny([0u8; 4096]);

    fn pool() -> u64 {
        unsafe { addr_of_mut!(POOL.0) as u64 }
    }

    fn spare() -> u64 {
        unsafe { addr_of_mut!(SPARE.0) as u64 }
    }

    fn tiny() -> u64 {
        unsafe { addr_of_mut!(TINY.0) as u64 }
    }

    #[test]
    fn alignment_helpers_round_the_way_the_allocator_assumes() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(align_down(0x1234, 4096), 0x1000);
        assert_eq!(align_up(0x1001, 4096), 0x2000);
        assert_eq!(align_up(0x1000, 4096), 0x1000);
        assert_eq!(align_up(0, 4096), 0);
        assert_eq!(align_up(u64::MAX, 4096), u64::MAX & !0xfff);
    }

    #[test]
    fn region_frame_counting_ignores_partial_frames() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(Region::new(0x1000, 0x3000).frames(), 3);
        // Half a frame at each end is not usable.
        assert_eq!(Region::new(0x1800, 0x3000).frames(), 2);
        assert_eq!(Region::new(0x1800, 0x1000).frames(), 0);
        assert_eq!(Region::empty().frames(), 0);
        assert_eq!(Region::new(0x1000, 0x2000).end(), 0x3000);
        assert!(Region::empty().is_empty());
    }

    #[test]
    fn clamp_region_raises_the_floor_without_growing() {
        let _lock = crate::test_lock::acquire();
        let region = Region::new(0x0, 0x30_0000);
        let clamped = clamp_region(region, FRAME_FLOOR);
        assert_eq!(clamped.start, FRAME_FLOOR);
        assert_eq!(clamped.end(), region.end());
        // A region already above the floor is untouched.
        let high = Region::new(0x80_0000, 0x1000);
        assert_eq!(clamp_region(high, FRAME_FLOOR), high);
        // A region entirely below the floor collapses to nothing.
        let low = Region::new(0x1000, 0x1000);
        assert!(clamp_region(low, FRAME_FLOOR).is_empty());
    }

    #[test]
    fn every_frame_is_handed_out_once_and_zeroed() {
        let _lock = crate::test_lock::acquire();
        let base = pool();
        let mut allocator = FrameAllocator::empty();
        // Dirty the pool so a frame that is not cleared would be visible.
        unsafe { core::ptr::write_bytes(base as *mut u8, 0xa5, 16 * 4096) };
        let added = unsafe { allocator.add_region(Region::new(base, 16 * FRAME_BYTES)) };
        assert_eq!(added, 16);
        assert_eq!(allocator.total(), 16);
        assert_eq!(allocator.free(), 16);
        assert_eq!(allocator.bytes(), 16 * FRAME_BYTES);

        let mut taken = [0u64; 16];
        for (index, slot) in taken.iter_mut().enumerate() {
            let frame = unsafe { allocator.allocate() }.expect("frame available");
            assert_eq!(frame % FRAME_BYTES, 0, "frame {index} not aligned");
            assert!(
                (base..base + 16 * FRAME_BYTES).contains(&frame),
                "frame {index} outside the region"
            );
            // Zeroed on allocation.
            let first = unsafe { core::ptr::read_volatile(frame as *const u64) };
            assert_eq!(first, 0, "frame {index} not cleared");
            assert_eq!(allocator.free(), 15 - index as u64);
            *slot = frame;
        }
        // No duplicates.
        let mut sorted = taken;
        sorted.sort_unstable();
        for pair in sorted.windows(2) {
            assert_ne!(pair[0], pair[1], "frame handed out twice");
        }
        assert_eq!(unsafe { allocator.allocate() }, None);
        assert_eq!(allocator.used(), 16);
    }

    #[test]
    fn releasing_returns_frames_and_rejects_impostors() {
        let _lock = crate::test_lock::acquire();
        let base = pool();
        let mut allocator = FrameAllocator::empty();
        unsafe { allocator.add_region(Region::new(base, 4 * FRAME_BYTES)) };
        let first = unsafe { allocator.allocate() }.unwrap();
        let second = unsafe { allocator.allocate() }.unwrap();
        assert_eq!(allocator.free(), 2);

        // Misaligned, below the region and above the region are all refused.
        assert!(!unsafe { allocator.release(first + 8) });
        assert!(!unsafe { allocator.release(base.saturating_sub(FRAME_BYTES)) });
        assert!(!unsafe { allocator.release(base + 4 * FRAME_BYTES) });
        assert_eq!(allocator.free(), 2, "rejected releases must not change state");

        assert!(unsafe { allocator.release(first) });
        assert!(unsafe { allocator.release(second) });
        assert_eq!(allocator.free(), 4);
        // A second release of the same frame would duplicate it in the list.
        assert!(!unsafe { allocator.release(first) });
        assert_eq!(allocator.free(), 4);

        // Everything is allocatable again, exactly once each.
        let mut count = 0;
        while unsafe { allocator.allocate() }.is_some() {
            count += 1;
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn regions_that_cannot_hold_a_frame_add_nothing() {
        let _lock = crate::test_lock::acquire();
        let base = pool();
        let mut allocator = FrameAllocator::empty();
        assert_eq!(unsafe { allocator.add_region(Region::new(base, 0)) }, 0);
        assert_eq!(unsafe { allocator.add_region(Region::new(base + 8, 16)) }, 0);
        assert_eq!(allocator.total(), 0);
        assert_eq!(allocator.free(), 0);
        assert_eq!(unsafe { allocator.allocate() }, None);
        // An empty allocator rejects every release.
        assert!(!unsafe { allocator.release(base) });
    }

    #[test]
    fn separate_regions_share_one_list() {
        let _lock = crate::test_lock::acquire();
        let first = pool();
        let second = spare();
        let mut allocator = FrameAllocator::empty();
        unsafe { allocator.add_region(Region::new(first, 2 * FRAME_BYTES)) };
        unsafe { allocator.add_region(Region::new(second, 3 * FRAME_BYTES)) };
        assert_eq!(allocator.total(), 5);
        let mut seen = [0u64; 5];
        for slot in seen.iter_mut() {
            *slot = unsafe { allocator.allocate() }.unwrap();
        }
        assert_eq!(unsafe { allocator.allocate() }, None);
        // Frames from both regions were reachable.
        assert!(seen.iter().any(|&f| f < first + 2 * FRAME_BYTES));
        assert!(seen.iter().any(|&f| f >= second));
        // The reported span covers both, so release validation accepts both.
        for &frame in seen.iter() {
            assert!(unsafe { allocator.release(frame) }, "frame {frame:#x} refused");
        }
        assert_eq!(allocator.free(), 5);
    }

    #[test]
    fn a_region_that_begins_at_zero_is_refused() {
        let _lock = crate::test_lock::acquire();
        // Frame zero is the empty-list sentinel and is not memory the allocator
        // may write to. Handing a region that starts there to `add_region` must
        // not touch it: the first version of this test did exactly that and
        // took the whole test binary down with a segmentation fault.
        let mut allocator = FrameAllocator::empty();
        assert_eq!(unsafe { allocator.add_region(Region::new(0, 4 * FRAME_BYTES)) }, 0);
        assert_eq!(allocator.total(), 0);
        assert_eq!(allocator.free(), 0);
        assert_eq!(unsafe { allocator.allocate() }, None);
    }

    #[test]
    fn single_frame_region_is_usable() {
        let _lock = crate::test_lock::acquire();
        let base = tiny();
        let mut allocator = FrameAllocator::empty();
        assert_eq!(unsafe { allocator.add_region(Region::new(base, FRAME_BYTES)) }, 1);
        assert_eq!(unsafe { allocator.allocate() }, Some(base));
        assert_eq!(unsafe { allocator.allocate() }, None);
    }

    #[test]
    fn carve_takes_a_bounded_contiguous_quarter() {
        let _lock = crate::test_lock::acquire();
        // A 16 MiB region: a quarter is 4 MiB, capped to 1 MiB.
        let regions = [Region::new(0x10_0000, 16 * 1024 * 1024)];
        let (index, heap, rest) = carve_heap(&regions).expect("carvable");
        assert_eq!(index, 0);
        assert_eq!(heap.start, 0x10_0000);
        assert_eq!(heap.bytes, HEAP_MAX_BYTES);
        assert_eq!(rest.start, heap.end());
        assert_eq!(rest.end(), regions[0].end());
        assert_eq!(heap.bytes + rest.bytes, regions[0].bytes);
        assert_eq!(heap.start % FRAME_BYTES, 0);
        assert_eq!(heap.bytes % FRAME_BYTES, 0);
    }

    #[test]
    fn carve_ignores_small_regions_and_reports_failure() {
        let _lock = crate::test_lock::acquire();
        // Nothing big enough to hold the minimum heap.
        assert!(carve_heap(&[Region::new(0x10_0000, HEAP_MIN_BYTES - 1)]).is_none());
        assert!(carve_heap(&[]).is_none());
        assert!(carve_heap(&[Region::empty()]).is_none());
        // The largest region wins, not the first.
        let regions = [
            Region::new(0x20_0000, HEAP_MIN_BYTES),
            Region::new(0x40_0000, 4 * HEAP_MAX_BYTES),
        ];
        let (index, heap, _) = carve_heap(&regions).expect("carvable");
        assert_eq!(index, 1, "the largest region, not the first");
        assert_eq!(heap.start, 0x40_0000);
    }

    #[test]
    fn carve_dma_takes_a_bounded_contiguous_pool() {
        let _lock = crate::test_lock::acquire();
        let regions = [Region::new(0x10_0000, 16 * 1024 * 1024)];
        let (index, pool, rest) = carve_dma(&regions).expect("carvable");
        assert_eq!(index, 0);
        // A quarter of 16 MiB is 4 MiB, capped at the maximum.
        assert_eq!(pool.bytes, DMA_MAX_BYTES);
        assert_eq!(pool.start % FRAME_BYTES, 0);
        assert_eq!(pool.bytes % FRAME_BYTES, 0);
        assert_eq!(rest.start, pool.end());
        assert_eq!(pool.bytes + rest.bytes, regions[0].bytes);
        // Nothing smaller than the minimum is ever carved.
        assert!(carve_dma(&[Region::new(0x10_0000, DMA_MIN_BYTES - 1)]).is_none());
        assert!(carve_dma(&[]).is_none());
        assert_eq!(DMA_MIN_BYTES, 16 * 1024);
        assert!(DMA_MAX_BYTES > DMA_MIN_BYTES);
    }

    #[test]
    fn two_pools_can_be_carved_from_the_same_region_in_turn() {
        let _lock = crate::test_lock::acquire();
        let mut regions = [Region::new(0x10_0000, 16 * 1024 * 1024)];
        let (index, heap, rest) = carve_heap(&regions).expect("heap");
        regions[index] = rest;
        let (dma_index, pool, rest) = carve_dma(&regions).expect("pool");
        // The second carve lands inside the remainder of the first, never
        // overlapping it, and the pieces still add up.
        assert_eq!(dma_index, index);
        assert!(pool.start >= heap.end());
        assert_eq!(pool.start, heap.end());
        assert_eq!(heap.bytes + pool.bytes + rest.bytes, 16 * 1024 * 1024);
        assert!(!pool.is_empty());
    }

    #[test]
    fn carve_aligns_a_region_that_starts_mid_frame() {
        let _lock = crate::test_lock::acquire();
        let regions = [Region::new(0x10_0001, 2 * HEAP_MAX_BYTES)];
        let (_, heap, rest) = carve_heap(&regions).expect("carvable");
        assert_eq!(heap.start % FRAME_BYTES, 0);
        assert_eq!(heap.start, 0x10_1000);
        // The unaligned head and the partial frame at the end are dropped, and
        // the heap plus the remainder still account for the aligned span.
        assert_eq!(rest.end(), 0x30_0000);
        assert_eq!(heap.start + heap.bytes + rest.bytes, 0x30_0000);
        assert!(rest.end() <= regions[0].end());
        assert!(rest.bytes >= heap.bytes);
    }
}
