//! Four-level x86-64 page tables: encoding, construction and verification.
//!
//! Every function here works on physical frame addresses rather than on Rust
//! references, because that is what the CPU wants in CR3 and in each entry.
//! That also makes the whole module testable on the host: a test can pass the
//! address of a local `[u64; 512]` and walk real tables through the same code
//! path the kernel uses.
//!
//! The kernel installs a flat identity map of the low 8 GiB using 2 MiB pages,
//! then splits a single 2 MiB region down to 4 KiB pages so one page can be
//! left unmapped as a guard. Identity mapping keeps every firmware-provided
//! address valid — the image, the heap, the frame pool and the framebuffer all
//! live below 8 GiB — so installing the tables cannot invalidate a pointer the
//! kernel is already holding.

pub const PAGE_BYTES: u64 = 4096;
pub const HUGE_BYTES: u64 = 2 * 1024 * 1024;
pub const GIB_BYTES: u64 = 1024 * 1024 * 1024;
/// Entries in every level of the table tree.
pub const ENTRIES: usize = 512;
/// 1 GiB windows identity mapped at boot.
pub const WINDOWS: usize = 8;
/// Highest physical address the kernel maps for itself.
pub const IDENTITY_BYTES: u64 = WINDOWS as u64 * GIB_BYTES;

pub const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;
/// Page-level write-through. Set with `PCD` for device registers.
pub const PWT: u64 = 1 << 3;
/// Page-level cache disable. Device registers must not be cached: a cached read
/// returns stale status and a cached write can be coalesced or lost.
pub const PCD: u64 = 1 << 4;
pub const HUGE: u64 = 1 << 7;
pub const NO_EXECUTE: u64 = 1 << 63;
/// The physical-address bits of an entry.
pub const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
/// The attribute bits of an entry, excluding the address. Bit 63 is the
/// no-execute bit, which sits far outside the low attribute byte.
pub const FLAGS_MASK: u64 = 0x8000_0000_0000_0fff;

/// A virtual address taken apart into its table indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub pml4: usize,
    pub pdpt: usize,
    pub directory: usize,
    pub table: usize,
    pub offset: u64,
}

pub fn split(address: u64) -> Address {
    Address {
        pml4: ((address >> 39) & 0x1ff) as usize,
        pdpt: ((address >> 30) & 0x1ff) as usize,
        directory: ((address >> 21) & 0x1ff) as usize,
        table: ((address >> 12) & 0x1ff) as usize,
        offset: address & 0xfff,
    }
}

/// An entry pointing at `frame` with `flags`.
pub fn entry(frame: u64, flags: u64) -> u64 {
    (frame & ADDRESS_MASK) | (flags & FLAGS_MASK)
}

/// What a virtual address resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// No table level or no page covers the address.
    Missing,
    /// A 4 KiB page.
    Page { frame: u64, flags: u64 },
    /// A 2 MiB or 1 GiB page; `size` says which.
    Large { frame: u64, flags: u64, size: u64 },
}

/// Why a device window could not be marked uncached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    /// The window has no length, so there is nothing to mark.
    Empty,
    /// The window starts or ends outside anything this tree maps.
    Outside { address: u64 },
    /// The entry covering the window is a page table, not a 2 MiB page.
    NotHuge { address: u64 },
}

/// Why a set of tables was rejected before being loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// An address the kernel needs is not mapped at all.
    Missing { address: u64 },
    /// An address is mapped, but somewhere else than itself.
    NotIdentity { address: u64, frame: u64 },
    /// A page that must stay unmapped is mapped.
    GuardMapped { address: u64 },
}

/// # Safety
/// `table` must be a readable page-table frame.
pub unsafe fn read_entry(table: u64, index: usize) -> u64 {
    core::ptr::read_volatile((table + index as u64 * 8) as *const u64)
}

/// # Safety
/// `table` must be a writable page-table frame and `index` in range.
pub unsafe fn write_entry(table: u64, index: usize, value: u64) {
    core::ptr::write_volatile((table + index as u64 * 8) as *mut u64, value);
}

/// # Safety
/// `table` must be a writable page-table frame.
pub unsafe fn clear_entry(table: u64, index: usize) {
    write_entry(table, index, 0);
}

/// # Safety
/// `frame` must be a writable 4 KiB frame.
pub unsafe fn zero(frame: u64) {
    core::ptr::write_bytes(frame as *mut u8, 0, PAGE_BYTES as usize);
}

/// Fill a page directory with 2 MiB identity mappings for `[base, base + 1 GiB)`.
///
/// # Safety
/// `directory` must be a writable page-table frame and `base` 1 GiB aligned.
pub unsafe fn map_huge_window(directory: u64, base: u64, flags: u64) {
    for index in 0..ENTRIES {
        let address = base + index as u64 * HUGE_BYTES;
        write_entry(directory, index, entry(address, flags | HUGE));
    }
}

/// Replace one 2 MiB entry with a page table, so that region can be mapped at
/// 4 KiB granularity. The whole region stays identity mapped; the caller clears
/// whichever single page it wants absent.
///
/// # Safety
/// `directory` and `table` must be writable page-table frames, and `index` must
/// currently hold a huge entry.
pub unsafe fn split_huge(directory: u64, index: usize, table: u64) {
    let current = read_entry(directory, index);
    let flags = (current & FLAGS_MASK & !HUGE) | PRESENT;
    let base = current & ADDRESS_MASK;
    write_entry(directory, index, entry(table, flags));
    for sub in 0..ENTRIES {
        write_entry(table, sub, entry(base + sub as u64 * PAGE_BYTES, flags));
    }
}

/// Walk the tree from `pml4` and report what `address` resolves to.
///
/// # Safety
/// Every table reachable from `pml4` must be readable.
pub unsafe fn translate(pml4: u64, address: u64) -> Mapping {
    let index = split(address);
    let pml4_entry = read_entry(pml4, index.pml4);
    if pml4_entry & PRESENT == 0 {
        return Mapping::Missing;
    }
    let pdpt_entry = read_entry(pml4_entry & ADDRESS_MASK, index.pdpt);
    if pdpt_entry & PRESENT == 0 {
        return Mapping::Missing;
    }
    if pdpt_entry & HUGE != 0 {
        return Mapping::Large {
            frame: pdpt_entry & ADDRESS_MASK,
            flags: pdpt_entry & FLAGS_MASK,
            size: GIB_BYTES,
        };
    }
    let directory_entry = read_entry(pdpt_entry & ADDRESS_MASK, index.directory);
    if directory_entry & PRESENT == 0 {
        return Mapping::Missing;
    }
    if directory_entry & HUGE != 0 {
        return Mapping::Large {
            frame: directory_entry & ADDRESS_MASK,
            flags: directory_entry & FLAGS_MASK,
            size: HUGE_BYTES,
        };
    }
    let page_entry = read_entry(directory_entry & ADDRESS_MASK, index.table);
    if page_entry & PRESENT == 0 {
        return Mapping::Missing;
    }
    Mapping::Page {
        frame: page_entry & ADDRESS_MASK,
        flags: page_entry & FLAGS_MASK,
    }
}

/// Mark every 2 MiB page covering `[base, base + bytes)` uncached.
///
/// Device registers live in windows that are already 2 MiB aligned on every
/// machine this targets, so the mapping is adjusted in place rather than split:
/// the entry keeps its identity address and gains `PCD | PWT`. Windows that are
/// not aligned are widened out to the enclosing 2 MiB pages, which is why the
/// caller must only pass device memory and never RAM.
///
/// Returns the number of pages changed. The caller must reload CR3 afterwards;
/// nothing here flushes a single translation.
///
/// # Safety
/// Every table reachable from `pml4` must be readable and writable, and the
/// window must cover device memory rather than RAM.
pub unsafe fn map_uncached(pml4: u64, base: u64, bytes: u64) -> Result<usize, MapError> {
    if bytes == 0 {
        return Err(MapError::Empty);
    }
    let end = base.checked_add(bytes).ok_or(MapError::Outside { address: base })?;
    let start = base & !(HUGE_BYTES - 1);
    let last = (end - 1) & !(HUGE_BYTES - 1);
    let pages = (last - start) / HUGE_BYTES + 1;

    for step in 0..pages {
        let address = start + step * HUGE_BYTES;
        let index = split(address);
        let pml4_entry = read_entry(pml4, index.pml4);
        if pml4_entry & PRESENT == 0 {
            return Err(MapError::Outside { address });
        }
        let pdpt_entry = read_entry(pml4_entry & ADDRESS_MASK, index.pdpt);
        if pdpt_entry & PRESENT == 0 {
            return Err(MapError::Outside { address });
        }
        let directory = pdpt_entry & ADDRESS_MASK;
        let directory_entry = read_entry(directory, index.directory);
        if directory_entry & PRESENT == 0 {
            return Err(MapError::Outside { address });
        }
        if directory_entry & HUGE == 0 {
            return Err(MapError::NotHuge { address });
        }
        write_entry(directory, index.directory, directory_entry | PCD | PWT);
    }
    Ok(pages as usize)
}

/// Whether the page covering `address` is marked uncached.
///
/// # Safety
/// Every table reachable from `pml4` must be readable.
pub unsafe fn is_uncached(pml4: u64, address: u64) -> bool {
    match translate(pml4, address) {
        Mapping::Page { flags, .. } | Mapping::Large { flags, .. } => flags & PCD != 0,
        Mapping::Missing => false,
    }
}

/// Reload CR3, dropping every cached translation after entries were changed.
///
/// # Safety
/// `pml4` must be a loaded, valid top-level table.
pub unsafe fn reload(pml4: u64) {
    core::arch::asm!("mov cr3, {}", in(reg) pml4, options(nostack));
}

/// Confirm the new tables before they are loaded: every address in `identity`
/// must map to itself, and every address in `guard` must map to nothing.
///
/// This runs while the firmware tables are still active, so a mistake is
/// reported instead of becoming an immediate triple fault.
///
/// # Safety
/// Every table reachable from `pml4` must be readable.
pub unsafe fn verify(pml4: u64, identity: &[u64], guard: &[u64]) -> Result<(), VerifyError> {
    for &address in identity {
        match translate(pml4, address) {
            Mapping::Missing => return Err(VerifyError::Missing { address }),
            Mapping::Page { frame, .. } => {
                if frame != address & !(PAGE_BYTES - 1) {
                    return Err(VerifyError::NotIdentity { address, frame });
                }
            }
            Mapping::Large { frame, size, .. } => {
                if frame != address & !(size - 1) {
                    return Err(VerifyError::NotIdentity { address, frame });
                }
            }
        }
    }
    for &address in guard {
        if translate(pml4, address) != Mapping::Missing {
            return Err(VerifyError::GuardMapped { address });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr::addr_of_mut;

    #[repr(align(4096))]
    struct Frame([u64; ENTRIES]);

    static mut PML4: Frame = Frame([0; ENTRIES]);
    static mut PDPT: Frame = Frame([0; ENTRIES]);
    static mut DIRECTORY: Frame = Frame([0; ENTRIES]);
    static mut TABLE: Frame = Frame([0; ENTRIES]);

    fn frames() -> (u64, u64, u64, u64) {
        unsafe {
            (
                addr_of_mut!(PML4.0) as u64,
                addr_of_mut!(PDPT.0) as u64,
                addr_of_mut!(DIRECTORY.0) as u64,
                addr_of_mut!(TABLE.0) as u64,
            )
        }
    }

    /// Build the same shape the kernel builds: one 1 GiB window at address 0.
    unsafe fn build() -> (u64, u64, u64, u64) {
        let (pml4, pdpt, directory, table) = frames();
        zero(pml4);
        zero(pdpt);
        zero(directory);
        zero(table);
        write_entry(pml4, 0, entry(pdpt, PRESENT | WRITABLE));
        write_entry(pdpt, 0, entry(directory, PRESENT | WRITABLE));
        map_huge_window(directory, 0, PRESENT | WRITABLE);
        (pml4, pdpt, directory, table)
    }

    #[test]
    fn address_splitting_matches_the_sdm_bit_positions() {
        let _lock = crate::test_lock::acquire();
        let zero_address = split(0);
        assert_eq!(zero_address.pml4, 0);
        assert_eq!(zero_address.offset, 0);

        // Each index field is nine bits wide and starts where the SDM says.
        let address = (1u64 << 39) | (2u64 << 30) | (3u64 << 21) | (4u64 << 12) | 0xabc;
        let parts = split(address);
        assert_eq!(parts.pml4, 1);
        assert_eq!(parts.pdpt, 2);
        assert_eq!(parts.directory, 3);
        assert_eq!(parts.table, 4);
        assert_eq!(parts.offset, 0xabc);

        // The top of the 48-bit canonical range still splits cleanly.
        let high = split(0x0000_7fff_ffff_ffff);
        // The top of the 47-bit user range: nine bits of PML4 index, so
        // the last index is 255, not 511.
        assert_eq!(high.pml4, 255);
        assert_eq!(high.pdpt, 511);
        assert_eq!(high.directory, 511);
        assert_eq!(high.table, 511);
        assert_eq!(high.offset, 0xfff);

        // 2 MiB and 1 GiB boundaries land on entry starts.
        assert_eq!(split(HUGE_BYTES).directory, 1);
        assert_eq!(split(HUGE_BYTES).table, 0);
        assert_eq!(split(GIB_BYTES).pdpt, 1);
        assert_eq!(split(GIB_BYTES).directory, 0);
    }

    #[test]
    fn entries_mask_the_address_and_the_flags() {
        let _lock = crate::test_lock::acquire();
        let built = entry(0x0000_1234_5678_9abc, PRESENT | WRITABLE | HUGE);
        assert_eq!(built & ADDRESS_MASK, 0x0000_1234_5678_9000);
        assert_eq!(built & FLAGS_MASK, PRESENT | WRITABLE | HUGE);
        // No-execute survives even though it sits outside the low byte.
        assert_eq!(entry(0x1000, NO_EXECUTE) & NO_EXECUTE, NO_EXECUTE);
        assert_eq!(entry(0x1000, NO_EXECUTE) & ADDRESS_MASK, 0x1000);
        assert_eq!(entry(0, 0), 0);
        // An address wider than the mask is truncated, not merged into flags.
        assert_eq!(entry(u64::MAX, 0), ADDRESS_MASK);
    }

    #[test]
    fn huge_window_maps_every_2mib_page_identity() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, _) = unsafe { build() };
        unsafe {
            let first = translate(pml4, 0x1234);
            assert_eq!(first, Mapping::Large { frame: 0, flags: PRESENT | WRITABLE | HUGE, size: HUGE_BYTES });
            let second = translate(pml4, HUGE_BYTES + 0x10);
            assert_eq!(
                second,
                Mapping::Large { frame: HUGE_BYTES, flags: PRESENT | WRITABLE | HUGE, size: HUGE_BYTES }
            );
            // The last page of the window is mapped too.
            let last = translate(pml4, GIB_BYTES - 1);
            assert_eq!(
                last,
                Mapping::Large { frame: GIB_BYTES - HUGE_BYTES, flags: PRESENT | WRITABLE | HUGE, size: HUGE_BYTES }
            );
            // The directory really has 512 entries, all present.
            for index in 0..ENTRIES {
                assert_ne!(read_entry(directory, index) & PRESENT, 0);
            }
        }
    }

    #[test]
    fn addresses_outside_the_tree_are_missing() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, _, _) = unsafe { build() };
        unsafe {
            // PML4 index 1 is empty in this tree, so the whole 512 GiB is absent.
            assert_eq!(translate(pml4, GIB_BYTES * 512), Mapping::Missing);
            assert_eq!(translate(pml4, 0xffff_ffff_ffff_f000), Mapping::Missing);
        }
    }

    #[test]
    fn splitting_a_huge_page_keeps_it_identity_mapped() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            split_huge(directory, 1, table);
            // The entry now points at a page table, not a 2 MiB page.
            assert_eq!(read_entry(directory, 1) & HUGE, 0);
            assert_eq!(read_entry(directory, 1) & ADDRESS_MASK, table);
            // Every 4 KiB page of the split region is still identity mapped.
            for index in 0..ENTRIES {
                let address = HUGE_BYTES + index as u64 * PAGE_BYTES;
                assert_eq!(
                    translate(pml4, address),
                    Mapping::Page {
                        frame: address & !(PAGE_BYTES - 1),
                        flags: PRESENT | WRITABLE
                    },
                    "page {index}"
                );
            }
        }
    }

    #[test]
    fn a_cleared_page_becomes_the_guard() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            split_huge(directory, 0, table);
            clear_entry(table, 7);
            let guard = 7 * PAGE_BYTES;
            assert_eq!(translate(pml4, guard), Mapping::Missing);
            assert_eq!(translate(pml4, guard + PAGE_BYTES - 1), Mapping::Missing);
            // Its neighbours are untouched.
            assert!(matches!(translate(pml4, guard - 1), Mapping::Page { .. }));
            assert!(matches!(translate(pml4, guard + PAGE_BYTES), Mapping::Page { .. }));
        }
    }

    #[test]
    fn verify_accepts_an_identity_map_with_a_guard() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            split_huge(directory, 0, table);
            clear_entry(table, 3);
            let identity = [0u64, 0x1000, 0x5000, HUGE_BYTES, 2 * HUGE_BYTES + 0x10];
            assert_eq!(verify(pml4, &identity, &[3 * PAGE_BYTES]), Ok(()));
        }
    }

    #[test]
    fn verify_rejects_a_guard_that_is_still_mapped() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            split_huge(directory, 0, table);
            assert_eq!(
                verify(pml4, &[0x1000], &[3 * PAGE_BYTES]),
                Err(VerifyError::GuardMapped { address: 3 * PAGE_BYTES })
            );
        }
    }

    #[test]
    fn verify_rejects_missing_and_misplaced_addresses() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            // Nothing maps above the single window.
            assert_eq!(
                verify(pml4, &[GIB_BYTES * 4], &[]),
                Err(VerifyError::Missing { address: GIB_BYTES * 4 })
            );
            // A page mapped somewhere else is not an identity mapping.
            split_huge(directory, 0, table);
            write_entry(table, 1, entry(0x9000, PRESENT | WRITABLE));
            assert_eq!(
                verify(pml4, &[0x1000], &[]),
                Err(VerifyError::NotIdentity { address: 0x1000, frame: 0x9000 })
            );
        }
    }

    #[test]
    fn verify_checks_every_address_it_is_given() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            split_huge(directory, 0, table);
            clear_entry(table, 0);
            // The first address is fine, the second is the guard.
            assert_eq!(
                verify(pml4, &[0x1000, 0], &[]),
                Err(VerifyError::Missing { address: 0 })
            );
        }
    }

    #[test]
    fn uncached_marking_sets_both_cache_bits() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, _, _) = unsafe { build() };
        unsafe {
            // A 4 KiB window still widens to the enclosing 2 MiB page.
            assert_eq!(map_uncached(pml4, 0x1000, 0x2000), Ok(1));
            assert!(is_uncached(pml4, 0));
            assert!(is_uncached(pml4, HUGE_BYTES - 1));
            // The address is unchanged: this is still an identity mapping.
            assert_eq!(
                translate(pml4, 0x1000),
                Mapping::Large {
                    frame: 0,
                    flags: PRESENT | WRITABLE | HUGE | PWT | PCD,
                    size: HUGE_BYTES
                }
            );
            // Neighbouring pages were not touched.
            assert!(!is_uncached(pml4, HUGE_BYTES));
        }
    }

    #[test]
    fn uncached_marking_spans_every_covered_page() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, _, _) = unsafe { build() };
        unsafe {
            // [1 MiB, 4 MiB) covers the first two 2 MiB pages and no more.
            assert_eq!(map_uncached(pml4, 0x10_0000, 0x30_0000), Ok(2));
            for page in 0..2u64 {
                assert!(is_uncached(pml4, page * HUGE_BYTES), "page {page}");
            }
            assert!(!is_uncached(pml4, 2 * HUGE_BYTES));
        }
    }

    #[test]
    fn uncached_marking_refuses_what_it_cannot_change() {
        let _lock = crate::test_lock::acquire();
        let (pml4, _, directory, table) = unsafe { build() };
        unsafe {
            assert_eq!(map_uncached(pml4, 0x1000, 0), Err(MapError::Empty));
            // Outside the single mapped window.
            assert_eq!(
                map_uncached(pml4, GIB_BYTES * 2, 0x1000),
                Err(MapError::Outside { address: GIB_BYTES * 2 })
            );
            // Overflowing the end of the address space is refused, not wrapped.
            assert!(map_uncached(pml4, 0x1000, u64::MAX).is_err());
            // Once a region is split into 4 KiB pages it is no longer huge.
            split_huge(directory, 0, table);
            assert_eq!(
                map_uncached(pml4, 0x1000, 0x1000),
                Err(MapError::NotHuge { address: 0 })
            );
            // A refused window leaves the entry alone.
            assert!(!is_uncached(pml4, 0x1000));
        }
    }

    #[test]
    fn identity_window_covers_the_declared_range() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(IDENTITY_BYTES, 8 * GIB_BYTES);
        assert_eq!(WINDOWS, 8);
        // Every window index used by the builder is a valid PML4/PDPT index.
        assert!(WINDOWS <= ENTRIES);
        assert_eq!(HUGE_BYTES / PAGE_BYTES, 512);
        assert_eq!(GIB_BYTES / HUGE_BYTES, 512);
    }
}
