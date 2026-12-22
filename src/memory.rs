//! UEFI memory-map parsing without relying on descriptor padding or stride.

const MIN_DESCRIPTOR_SIZE: usize = 40;
const PAGE_SIZE: u64 = 4096;
const CONVENTIONAL_MEMORY: u32 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    InvalidStride,
    PartialDescriptor,
    Overflow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemorySummary {
    pub regions: usize,
    pub conventional_pages: u64,
    pub largest_free_region_pages: u64,
}

impl MemorySummary {
    pub fn conventional_bytes(self) -> u64 {
        // The parser has already validated this multiplication.
        self.conventional_pages * PAGE_SIZE
    }
}

/// Only EfiConventionalMemory is counted as free. In particular, loader,
/// firmware runtime, MMIO, and boot-services regions are not reclaimed.
pub fn summarize(map: &[u8], stride: usize) -> Result<MemorySummary, MapError> {
    if stride < MIN_DESCRIPTOR_SIZE {
        return Err(MapError::InvalidStride);
    }
    if map.len() % stride != 0 {
        return Err(MapError::PartialDescriptor);
    }
    let mut result = MemorySummary::default();
    for desc in map.chunks_exact(stride) {
        let kind = u32::from_le_bytes(desc[0..4].try_into().unwrap());
        let start = u64::from_le_bytes(desc[8..16].try_into().unwrap());
        let pages = u64::from_le_bytes(desc[24..32].try_into().unwrap());
        let bytes = pages.checked_mul(PAGE_SIZE).ok_or(MapError::Overflow)?;
        start.checked_add(bytes).ok_or(MapError::Overflow)?;
        result.regions += 1;
        if kind == CONVENTIONAL_MEMORY {
            result.conventional_pages = result
                .conventional_pages
                .checked_add(pages)
                .ok_or(MapError::Overflow)?;
            result.largest_free_region_pages = result.largest_free_region_pages.max(pages);
        }
    }
    result.conventional_pages.checked_mul(PAGE_SIZE).ok_or(MapError::Overflow)?;
    Ok(result)
}

/// Visit every conventional region as `(start, bytes)`.
///
/// `summarize` only counts bytes; the frame allocator needs the ranges
/// themselves, and it must see exactly the regions `summarize` counted.
pub fn for_each_conventional(
    map: &[u8],
    stride: usize,
    mut visit: impl FnMut(u64, u64),
) -> Result<usize, MapError> {
    if stride < MIN_DESCRIPTOR_SIZE {
        return Err(MapError::InvalidStride);
    }
    if map.len() % stride != 0 {
        return Err(MapError::PartialDescriptor);
    }
    let mut visited = 0;
    for desc in map.chunks_exact(stride) {
        let kind = u32::from_le_bytes(desc[0..4].try_into().unwrap());
        let start = u64::from_le_bytes(desc[8..16].try_into().unwrap());
        let pages = u64::from_le_bytes(desc[24..32].try_into().unwrap());
        let bytes = pages.checked_mul(PAGE_SIZE).ok_or(MapError::Overflow)?;
        start.checked_add(bytes).ok_or(MapError::Overflow)?;
        if kind == CONVENTIONAL_MEMORY && bytes != 0 {
            visit(start, bytes);
            visited += 1;
        }
    }
    Ok(visited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conventional_regions_match_the_summary() {
        let mut map = [0u8; 48 * 4];
        let descriptors = [(7u32, 0x10_0000u64, 20u64), (6, 0x40_0000, 100), (7, 0x80_0000, 42), (7, 0x90_0000, 0)];
        for (i, (kind, start, pages)) in descriptors.into_iter().enumerate() {
            let d = &mut map[i * 48..][..48];
            d[..4].copy_from_slice(&kind.to_le_bytes());
            d[8..16].copy_from_slice(&start.to_le_bytes());
            d[24..32].copy_from_slice(&pages.to_le_bytes());
        }
        let mut seen = [(0u64, 0u64); 4];
        let mut count = 0;
        let visited = for_each_conventional(&map, 48, |start, bytes| {
            seen[count] = (start, bytes);
            count += 1;
        })
        .unwrap();
        // Reserved descriptors and empty conventional ones are skipped.
        assert_eq!(visited, 2);
        assert_eq!(count, 2);
        assert_eq!(seen[0], (0x10_0000, 20 * PAGE_SIZE));
        assert_eq!(seen[1], (0x80_0000, 42 * PAGE_SIZE));
        // The bytes visited add up to the summary, which is the invariant the
        // allocator relies on.
        let summary = summarize(&map, 48).unwrap();
        assert_eq!(seen[0].1 + seen[1].1, summary.conventional_bytes());

        assert_eq!(for_each_conventional(&[0; 40], 0, |_, _| {}), Err(MapError::InvalidStride));
        assert_eq!(for_each_conventional(&[0; 41], 40, |_, _| {}), Err(MapError::PartialDescriptor));
    }

    #[test]
    fn padded_descriptors_and_reserved_memory() {
        let mut map = [0u8; 48 * 3];
        for (i, (kind, pages)) in [(7u32, 20u64), (6, 100), (7, 42)].into_iter().enumerate() {
            let d = &mut map[i * 48..][..48];
            d[..4].copy_from_slice(&kind.to_le_bytes());
            d[24..32].copy_from_slice(&pages.to_le_bytes());
        }
        assert_eq!(summarize(&map, 48), Ok(MemorySummary {
            regions: 3, conventional_pages: 62, largest_free_region_pages: 42,
        }));
    }

    #[test]
    fn rejects_malformed_maps() {
        assert_eq!(summarize(&[0; 40], 0), Err(MapError::InvalidStride));
        assert_eq!(summarize(&[0; 41], 40), Err(MapError::PartialDescriptor));
        let mut d = [0; 40];
        d[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(summarize(&d, 40), Err(MapError::Overflow));
    }
}
