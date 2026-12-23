//! ACPI table discovery: RSDP, XSDT/RSDT, MADT and MCFG.
//!
//! Every function here works on a byte slice, so the whole parser is testable
//! on the host against synthetic tables. The firmware is trusted for the
//! address of the RSDP and for nothing else: each table's signature, length and
//! checksum are re-verified before any field inside it is believed.
//!
//! The kernel needs these tables for what comes next. The MADT names the local
//! APIC and the I/O APICs, which is what a scheduler and a device driver will
//! program; the MCFG gives the PCIe configuration window, which is how a NIC is
//! found without going back through firmware services.

/// Size of the common ACPI system description table header.
pub const HEADER_BYTES: usize = 36;
/// MADT fields that follow the header: local APIC address and flags.
pub const MADT_FIXED: usize = 44;
/// MCFG fields that follow the header: eight reserved bytes.
pub const MCFG_FIXED: usize = 44;
/// Upper bound on a table we will trust, so a corrupt length cannot make us
/// read past the end of the machine's memory.
pub const MAX_TABLE_BYTES: usize = 4 * 1024 * 1024;

pub const RSDP_SIGNATURE: &[u8; 8] = b"RSD PTR ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpiError {
    /// The table is shorter than the structure it claims to be.
    TooShort,
    /// The signature is not the one expected at this position.
    Signature,
    /// The bytes do not sum to zero, so the table is damaged.
    Checksum,
    /// The declared length is impossible for the bytes provided.
    Length,
    /// An entry inside the table has a length that does not fit.
    Malformed,
}

/// A validated table header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub signature: [u8; 4],
    pub length: usize,
    pub revision: u8,
}

/// The root pointer published by the firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsdp {
    pub revision: u8,
    /// 32-bit root table, used when `revision` is 0 or 1.
    pub rsdt: u32,
    /// 64-bit root table, used from revision 2 onward.
    pub xsdt: u64,
    pub length: u32,
}

impl Rsdp {
    /// Root table this RSDP points at, and whether its entries are 64-bit.
    pub fn root(self) -> (u64, bool) {
        if self.revision >= 2 && self.xsdt != 0 {
            (self.xsdt, true)
        } else {
            (u64::from(self.rsdt), false)
        }
    }
}

/// ACPI tables sum to zero across their whole length, checksum byte included.
pub fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0
}

pub fn header(bytes: &[u8]) -> Result<Header, AcpiError> {
    if bytes.len() < HEADER_BYTES {
        return Err(AcpiError::TooShort);
    }
    let length = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if length < HEADER_BYTES || length > bytes.len() {
        return Err(AcpiError::Length);
    }
    let mut signature = [0u8; 4];
    signature.copy_from_slice(&bytes[..4]);
    let header = Header { signature, length, revision: bytes[8] };
    if !checksum_ok(&bytes[..length]) {
        return Err(AcpiError::Checksum);
    }
    Ok(header)
}

/// Validate the root pointer structure.
///
/// Revision 0 and 1 RSDPs are 20 bytes and only carry the 32-bit RSDT address;
/// from revision 2 the structure is 36 bytes and carries the XSDT as well.
pub fn rsdp(bytes: &[u8]) -> Result<Rsdp, AcpiError> {
    if bytes.len() < 20 {
        return Err(AcpiError::TooShort);
    }
    if &bytes[..8] != RSDP_SIGNATURE {
        return Err(AcpiError::Signature);
    }
    if !checksum_ok(&bytes[..20]) {
        return Err(AcpiError::Checksum);
    }
    let revision = bytes[15];
    let rsdt = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    if revision < 2 {
        return Ok(Rsdp { revision, rsdt, xsdt: 0, length: 20 });
    }
    if bytes.len() < 36 {
        return Err(AcpiError::TooShort);
    }
    let length = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if (length as usize) < 36 || (length as usize) > bytes.len() {
        return Err(AcpiError::Length);
    }
    // The extended checksum covers the whole structure, not just the first 20.
    if !checksum_ok(&bytes[..length as usize]) {
        return Err(AcpiError::Checksum);
    }
    let mut xsdt = [0u8; 8];
    xsdt.copy_from_slice(&bytes[24..32]);
    Ok(Rsdp { revision, rsdt, xsdt: u64::from_le_bytes(xsdt), length })
}

/// Read the table addresses an XSDT (64-bit entries) or RSDT (32-bit) lists.
///
/// Returns the number written into `addresses`; a longer table than the slice
/// can hold is truncated rather than treated as an error.
pub fn table_addresses(table: &[u8], wide: bool, addresses: &mut [u64]) -> Result<usize, AcpiError> {
    let header = header(table)?;
    let width = if wide { 8 } else { 4 };
    let mut offset = HEADER_BYTES;
    let mut count = 0;
    while offset + width <= header.length {
        if count == addresses.len() {
            break;
        }
        addresses[count] = if wide {
            let mut value = [0u8; 8];
            value.copy_from_slice(&table[offset..offset + 8]);
            u64::from_le_bytes(value)
        } else {
            u64::from(u32::from_le_bytes([
                table[offset],
                table[offset + 1],
                table[offset + 2],
                table[offset + 3],
            ]))
        };
        count += 1;
        offset += width;
    }
    Ok(count)
}

/// What the MADT says about interrupt controllers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Madt {
    /// Physical base of the local APIC registers.
    pub local_apic: u64,
    /// Processor entries, including any that are not enabled.
    pub processors: usize,
    /// Processor entries whose enabled flag is set.
    pub enabled: usize,
    pub io_apics: usize,
    /// Base of the first I/O APIC, or 0 if there is none.
    pub io_apic_base: u64,
    /// Interrupt source overrides, which remap legacy ISA interrupts.
    pub overrides: usize,
    /// The table declares a legacy 8259 pair as well.
    pub legacy_8259: bool,
}

pub fn madt(table: &[u8]) -> Result<Madt, AcpiError> {
    let header = header(table)?;
    if &header.signature != b"APIC" {
        return Err(AcpiError::Signature);
    }
    if header.length < MADT_FIXED {
        return Err(AcpiError::TooShort);
    }
    let local_apic = u32::from_le_bytes([table[36], table[37], table[38], table[39]]) as u64;
    let flags = u32::from_le_bytes([table[40], table[41], table[42], table[43]]);

    let mut result = Madt {
        local_apic,
        processors: 0,
        enabled: 0,
        io_apics: 0,
        io_apic_base: 0,
        overrides: 0,
        legacy_8259: flags & 1 != 0,
    };

    let mut offset = MADT_FIXED;
    while offset + 2 <= header.length {
        let kind = table[offset];
        let length = table[offset + 1] as usize;
        // A zero length would spin forever; an over-long one would read past
        // the table. Both mean the table is not usable.
        if length < 2 || offset + length > header.length {
            return Err(AcpiError::Malformed);
        }
        match kind {
            // Processor Local APIC: flags are the four bytes after the ids.
            0 if length >= 8 => {
                result.processors += 1;
                if table[offset + 4] & 1 != 0 {
                    result.enabled += 1;
                }
            }
            // Processor Local x2APIC: the enabled flag is further along.
            9 if length >= 16 => {
                result.processors += 1;
                if table[offset + 8] & 1 != 0 {
                    result.enabled += 1;
                }
            }
            // I/O APIC: the register base is the four bytes after the ids.
            1 if length >= 12 => {
                if result.io_apics == 0 {
                    result.io_apic_base = u32::from_le_bytes([
                        table[offset + 4],
                        table[offset + 5],
                        table[offset + 6],
                        table[offset + 7],
                    ]) as u64;
                }
                result.io_apics += 1;
            }
            // Interrupt Source Override.
            2 if length >= 10 => result.overrides += 1,
            _ => {}
        }
        offset += length;
    }
    Ok(result)
}

/// What the MCFG says about the PCIe configuration window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mcfg {
    /// Physical base of the memory-mapped configuration window.
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
    /// Number of allocation entries in the table.
    pub entries: usize,
}

pub fn mcfg(table: &[u8]) -> Result<Mcfg, AcpiError> {
    let header = header(table)?;
    if &header.signature != b"MCFG" {
        return Err(AcpiError::Signature);
    }
    if header.length < MCFG_FIXED {
        return Err(AcpiError::TooShort);
    }
    let entries = (header.length - MCFG_FIXED) / 16;
    if entries == 0 {
        return Err(AcpiError::TooShort);
    }
    let mut base = [0u8; 8];
    base.copy_from_slice(&table[MCFG_FIXED..MCFG_FIXED + 8]);
    Ok(Mcfg {
        base: u64::from_le_bytes(base),
        segment: u16::from_le_bytes([table[MCFG_FIXED + 8], table[MCFG_FIXED + 9]]),
        start_bus: table[MCFG_FIXED + 10],
        end_bus: table[MCFG_FIXED + 11],
        entries,
    })
}

/// Read the root pointer at a physical address.
///
/// A revision 0/1 pointer is only 20 bytes, so the structure is probed in two
/// steps rather than reading 36 bytes that may not be there.
///
/// # Safety
/// `address` must point at readable memory that stays mapped.
pub unsafe fn rsdp_at(address: u64) -> Option<Rsdp> {
    if address == 0 {
        return None;
    }
    let probe = core::slice::from_raw_parts(address as *const u8, 20);
    if &probe[..8] != RSDP_SIGNATURE {
        return None;
    }
    if probe[15] < 2 {
        return rsdp(probe).ok();
    }
    let full = core::slice::from_raw_parts(address as *const u8, 36);
    rsdp(full).ok()
}

/// Read a table at a physical address, trusting only its header length.
///
/// # Safety
/// `address` must point at readable memory that stays mapped for `'static`,
/// which holds while the kernel identity maps the low 8 GiB.
pub unsafe fn table_at(address: u64) -> Option<&'static [u8]> {
    if address == 0 {
        return None;
    }
    let probe = core::slice::from_raw_parts(address as *const u8, HEADER_BYTES);
    let length = u32::from_le_bytes([probe[4], probe[5], probe[6], probe[7]]) as usize;
    if length < HEADER_BYTES || length > MAX_TABLE_BYTES {
        return None;
    }
    Some(core::slice::from_raw_parts(address as *const u8, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fill a table's checksum byte so the bytes sum to zero.
    fn seal(buffer: &mut [u8], length: usize) {
        buffer[9] = 0;
        let sum = buffer[..length]
            .iter()
            .fold(0u8, |acc, &byte| acc.wrapping_add(byte));
        buffer[9] = 0u8.wrapping_sub(sum);
        assert!(checksum_ok(&buffer[..length]));
    }

    fn header_into(buffer: &mut [u8], signature: &[u8; 4], length: usize) {
        buffer[..4].copy_from_slice(signature);
        buffer[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        buffer[8] = 2;
    }

    /// A two-entry XSDT pointing at 0x1000 and 0x2000.
    fn xsdt(buffer: &mut [u8]) -> usize {
        let length = HEADER_BYTES + 16;
        header_into(buffer, b"XSDT", length);
        buffer[HEADER_BYTES..HEADER_BYTES + 8].copy_from_slice(&0x1000u64.to_le_bytes());
        buffer[HEADER_BYTES + 8..HEADER_BYTES + 16].copy_from_slice(&0x2000u64.to_le_bytes());
        seal(buffer, length);
        length
    }

    /// Seal an ACPI 2.0 root pointer. The 20-byte checksum has to be fixed
    /// first, because the extended checksum is computed over bytes that already
    /// include it.
    fn seal_rsdp(buffer: &mut [u8], length: usize) {
        buffer[8] = 0;
        buffer[32] = 0;
        let sum = buffer[..20].iter().fold(0u8, |acc, &byte| acc.wrapping_add(byte));
        buffer[8] = 0u8.wrapping_sub(sum);
        let sum = buffer[..length].iter().fold(0u8, |acc, &byte| acc.wrapping_add(byte));
        buffer[32] = 0u8.wrapping_sub(sum);
        assert!(checksum_ok(&buffer[..20]));
        assert!(checksum_ok(&buffer[..length]));
    }

    /// Seal a revision 0/1 root pointer, which has only the 20-byte checksum.
    fn seal_rsdp_legacy(buffer: &mut [u8]) {
        buffer[8] = 0;
        let sum = buffer[..20].iter().fold(0u8, |acc, &byte| acc.wrapping_add(byte));
        buffer[8] = 0u8.wrapping_sub(sum);
        assert!(checksum_ok(&buffer[..20]));
    }

    #[test]
    fn checksum_detects_a_single_flipped_bit() {
        let _lock = crate::test_lock::acquire();
        let mut bytes = [0u8; 16];
        bytes[3] = 7;
        bytes[9] = 0u8.wrapping_sub(7);
        assert!(checksum_ok(&bytes));
        bytes[3] = 8;
        assert!(!checksum_ok(&bytes));
    }

    #[test]
    fn header_validates_signature_length_and_checksum() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 64];
        let length = HEADER_BYTES + 8;
        header_into(&mut buffer, b"APIC", length);
        seal(&mut buffer, length);
        let parsed = header(&buffer).expect("valid header");
        assert_eq!(parsed.signature, *b"APIC");
        assert_eq!(parsed.length, length);
        assert_eq!(parsed.revision, 2);

        // Too short to hold a header.
        assert_eq!(header(&buffer[..20]), Err(AcpiError::TooShort));
        // A length that runs past the bytes provided.
        let mut overlong = buffer;
        overlong[4..8].copy_from_slice(&4096u32.to_le_bytes());
        seal(&mut overlong, length);
        assert_eq!(header(&overlong), Err(AcpiError::Length));
        // A length below the header size.
        let mut tiny = buffer;
        tiny[4..8].copy_from_slice(&16u32.to_le_bytes());
        assert_eq!(header(&tiny), Err(AcpiError::Length));
        // A damaged byte.
        let mut damaged = buffer;
        damaged[12] ^= 0xff;
        assert_eq!(header(&damaged), Err(AcpiError::Checksum));
    }

    #[test]
    fn rsdp_revision_two_prefers_the_xsdt() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 36];
        buffer[..8].copy_from_slice(RSDP_SIGNATURE);
        buffer[15] = 2;
        buffer[16..20].copy_from_slice(&0x8000u32.to_le_bytes());
        buffer[20..24].copy_from_slice(&36u32.to_le_bytes());
        buffer[24..32].copy_from_slice(&0x1_0000u64.to_le_bytes());
        seal_rsdp(&mut buffer, 36);

        let parsed = rsdp(&buffer).expect("valid rsdp");
        assert_eq!(parsed.revision, 2);
        assert_eq!(parsed.root(), (0x1_0000, true));
        assert_eq!(parsed.length, 36);
    }

    #[test]
    fn rsdp_revision_one_uses_the_rsdt() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 20];
        buffer[..8].copy_from_slice(RSDP_SIGNATURE);
        buffer[15] = 0;
        buffer[16..20].copy_from_slice(&0x8000u32.to_le_bytes());
        seal_rsdp_legacy(&mut buffer);

        let parsed = rsdp(&buffer).expect("valid rsdp");
        assert_eq!(parsed.revision, 0);
        assert_eq!(parsed.root(), (0x8000, false));
    }

    #[test]
    fn rsdp_rejects_bad_signature_checksum_and_truncation() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 36];
        buffer[..8].copy_from_slice(RSDP_SIGNATURE);
        buffer[15] = 2;
        buffer[20..24].copy_from_slice(&36u32.to_le_bytes());
        seal_rsdp(&mut buffer, 36);
        assert!(rsdp(&buffer).is_ok());

        let mut wrong = buffer;
        wrong[1] = b'X';
        assert_eq!(rsdp(&wrong), Err(AcpiError::Signature));

        let mut broken = buffer;
        broken[12] ^= 0x01;
        assert_eq!(rsdp(&broken), Err(AcpiError::Checksum));

        assert_eq!(rsdp(&buffer[..19]), Err(AcpiError::TooShort));
        // A revision 2 pointer needs the full 36 bytes.
        assert_eq!(rsdp(&buffer[..20]), Err(AcpiError::TooShort));
    }

    #[test]
    fn xsdt_addresses_are_read_in_order() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 64];
        let length = xsdt(&mut buffer);
        let mut addresses = [0u64; 8];
        let count = table_addresses(&buffer[..length], true, &mut addresses).unwrap();
        assert_eq!(count, 2);
        assert_eq!(addresses[..2], [0x1000, 0x2000]);
    }

    #[test]
    fn rsdt_addresses_are_narrow_entries() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 64];
        let length = HEADER_BYTES + 8;
        header_into(&mut buffer, b"RSDT", length);
        buffer[HEADER_BYTES..HEADER_BYTES + 4].copy_from_slice(&0x3000u32.to_le_bytes());
        buffer[HEADER_BYTES + 4..HEADER_BYTES + 8].copy_from_slice(&0x4000u32.to_le_bytes());
        seal(&mut buffer, length);

        let mut addresses = [0u64; 8];
        let count = table_addresses(&buffer[..length], false, &mut addresses).unwrap();
        assert_eq!(count, 2);
        assert_eq!(addresses[..2], [0x3000, 0x4000]);
    }

    #[test]
    fn table_addresses_truncates_into_a_small_buffer() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 64];
        let length = xsdt(&mut buffer);
        let mut addresses = [0u64; 1];
        assert_eq!(table_addresses(&buffer[..length], true, &mut addresses), Ok(1));
        assert_eq!(addresses[0], 0x1000);
    }

    /// A MADT with one enabled CPU, one disabled CPU, one I/O APIC and one
    /// interrupt override.
    fn madt_table(buffer: &mut [u8]) -> usize {
        let mut length = MADT_FIXED;
        // Local APIC at 0xfee00000, legacy 8259 present.
        buffer[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        buffer[40..44].copy_from_slice(&1u32.to_le_bytes());
        // Processor 0, enabled.
        buffer[length] = 0;
        buffer[length + 1] = 8;
        buffer[length + 4..length + 8].copy_from_slice(&1u32.to_le_bytes());
        length += 8;
        // Processor 1, disabled.
        buffer[length] = 0;
        buffer[length + 1] = 8;
        buffer[length + 4..length + 8].copy_from_slice(&0u32.to_le_bytes());
        length += 8;
        // I/O APIC at 0xfec00000.
        buffer[length] = 1;
        buffer[length + 1] = 12;
        buffer[length + 4..length + 8].copy_from_slice(&0xfec0_0000u32.to_le_bytes());
        length += 12;
        // Interrupt source override.
        buffer[length] = 2;
        buffer[length + 1] = 10;
        length += 10;
        header_into(buffer, b"APIC", length);
        seal(buffer, length);
        length
    }

    #[test]
    fn madt_reports_controllers_and_processors() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 128];
        let length = madt_table(&mut buffer);
        let parsed = madt(&buffer[..length]).expect("valid madt");
        assert_eq!(parsed.local_apic, 0xfee0_0000);
        assert_eq!(parsed.processors, 2);
        assert_eq!(parsed.enabled, 1);
        assert_eq!(parsed.io_apics, 1);
        assert_eq!(parsed.io_apic_base, 0xfec0_0000);
        assert_eq!(parsed.overrides, 1);
        assert!(parsed.legacy_8259);
    }

    #[test]
    fn madt_rejects_a_zero_length_entry() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 128];
        let mut length = madt_table(&mut buffer);
        // Rewrite the first entry's length to zero, which would never advance.
        buffer[MADT_FIXED + 1] = 0;
        header_into(&mut buffer, b"APIC", length);
        seal(&mut buffer, length);
        length = length.max(MADT_FIXED + 2);
        assert_eq!(madt(&buffer[..length]), Err(AcpiError::Malformed));
    }

    #[test]
    fn madt_rejects_an_entry_that_runs_past_the_table() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 128];
        let length = madt_table(&mut buffer);
        // Claim the first entry is longer than the whole table.
        buffer[MADT_FIXED + 1] = 200;
        seal(&mut buffer, length);
        assert_eq!(madt(&buffer[..length]), Err(AcpiError::Malformed));
    }

    #[test]
    fn madt_rejects_the_wrong_signature_and_short_tables() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 128];
        let length = madt_table(&mut buffer);
        let mut wrong = buffer;
        wrong[..4].copy_from_slice(b"FACP");
        seal(&mut wrong, length);
        assert_eq!(madt(&wrong[..length]), Err(AcpiError::Signature));
        // Truncated below the fixed fields: the declared length now runs
        // past the bytes provided, which is reported as a length problem
        // before the size of the table is ever considered.
        assert_eq!(madt(&buffer[..MADT_FIXED - 1]), Err(AcpiError::Length));
    }

    #[test]
    fn mcfg_reports_the_configuration_window() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 128];
        let length = MCFG_FIXED + 16;
        header_into(&mut buffer, b"MCFG", length);
        buffer[MCFG_FIXED..MCFG_FIXED + 8].copy_from_slice(&0xe000_0000u64.to_le_bytes());
        buffer[MCFG_FIXED + 8..MCFG_FIXED + 10].copy_from_slice(&0u16.to_le_bytes());
        buffer[MCFG_FIXED + 10] = 0;
        buffer[MCFG_FIXED + 11] = 0xff;
        seal(&mut buffer, length);

        let parsed = mcfg(&buffer[..length]).expect("valid mcfg");
        assert_eq!(parsed.base, 0xe000_0000);
        assert_eq!(parsed.segment, 0);
        assert_eq!(parsed.start_bus, 0);
        assert_eq!(parsed.end_bus, 0xff);
        assert_eq!(parsed.entries, 1);

        // No allocation entries at all is not a usable table.
        let mut empty = buffer;
        empty[4..8].copy_from_slice(&(MCFG_FIXED as u32).to_le_bytes());
        seal(&mut empty, MCFG_FIXED);
        assert_eq!(mcfg(&empty[..MCFG_FIXED]), Err(AcpiError::TooShort));
    }

    #[repr(align(16))]
    struct RsdpBuffer([u8; 64]);
    static mut RSDP_BUFFER: RsdpBuffer = RsdpBuffer([0; 64]);

    #[test]
    fn rsdp_at_reads_the_pointer_it_is_given() {
        let _lock = crate::test_lock::acquire();
        unsafe {
            let buffer = &mut *core::ptr::addr_of_mut!(RSDP_BUFFER.0);
            buffer[..8].copy_from_slice(RSDP_SIGNATURE);
            buffer[15] = 2;
            buffer[20..24].copy_from_slice(&36u32.to_le_bytes());
            buffer[24..32].copy_from_slice(&0x1_0000u64.to_le_bytes());
            seal_rsdp(buffer, 36);
            let address = buffer.as_ptr() as u64;
            let parsed = rsdp_at(address).expect("valid root pointer");
            assert_eq!(parsed.root(), (0x1_0000, true));
            // A missing pointer must report nothing rather than be dereferenced.
            assert!(rsdp_at(0).is_none());
            // Memory that does not start with the signature is rejected.
            buffer[0] = b'X';
            assert!(rsdp_at(address).is_none());
        }
    }

    #[test]
    fn a_table_at_address_zero_is_never_read() {
        let _lock = crate::test_lock::acquire();
        // The null check has to come before the read, or a missing pointer
        // would fault instead of reporting nothing.
        assert!(unsafe { table_at(0) }.is_none());
    }
}
