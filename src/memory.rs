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

#[cfg(test)]
mod tests {
    use super::*;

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
