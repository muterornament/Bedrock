//! PCIe configuration space through the MCFG memory window.
//!
//! The kernel already finds devices through the firmware's PCI I/O protocol,
//! but that path disappears with Boot Services. This is the native one: the
//! MCFG table gives a memory-mapped configuration window, and every function on
//! every bus has a fixed offset inside it. Nothing here touches hardware — the
//! arithmetic and the field decoding are pure functions, so they are tested on
//! the host and the kernel only supplies the reads.
//!
//! An absent device answers every read with all ones, which is why a vendor ID
//! of `0xffff` (or `0x0000`) means "nothing here" rather than a broken bus.

/// Buses addressable in one PCIe segment.
pub const BUSES: u16 = 256;
/// Devices per bus.
pub const DEVICES: u8 = 32;
/// Functions per device.
pub const FUNCTIONS: u8 = 8;
/// Bytes of configuration space per function.
pub const CONFIG_BYTES: u16 = 4096;
/// A bus costs one megabyte of configuration space.
pub const BUS_BYTES: u64 = 1024 * 1024;

/// Vendor ID of an empty slot, and the one some bridges return.
pub const NO_VENDOR: u16 = 0xffff;

/// Base class of a mass-storage controller.
pub const CLASS_STORAGE: u8 = 0x01;
/// Base class of a network controller.
pub const CLASS_NETWORK: u8 = 0x02;
/// Base class of a display controller.
pub const CLASS_DISPLAY: u8 = 0x03;
/// Subclass of an Ethernet controller under the network base class.
pub const SUBCLASS_ETHERNET: u8 = 0x00;
/// Programming interface of a controller that speaks the 8254x register layout,
/// which is what most emulated NICs present.
pub const INTERFACE_8254X: u8 = 0x00;

/// One function's position on the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl Address {
    pub const fn new(bus: u8, device: u8, function: u8) -> Self {
        Address { bus, device, function }
    }

    /// Byte offset of `register` inside the configuration window.
    ///
    /// Configuration registers are 32-bit, so an unaligned offset is refused
    /// rather than silently rounded.
    pub fn offset(self, register: u16) -> Option<u64> {
        if self.device >= DEVICES || self.function >= FUNCTIONS {
            return None;
        }
        if register >= CONFIG_BYTES || register & 3 != 0 {
            return None;
        }
        Some(
            (u64::from(self.bus) << 20)
                | (u64::from(self.device) << 15)
                | (u64::from(self.function) << 12)
                | u64::from(register),
        )
    }
}

/// Register holding the vendor and device IDs.
pub const REGISTER_ID: u16 = 0x00;
/// Register holding the class code and revision.
pub const REGISTER_CLASS: u16 = 0x08;
/// Register holding the header type, which decides the layout of the rest.
pub const REGISTER_HEADER: u16 = 0x0c;
/// First base address register.
pub const REGISTER_BAR0: u16 = 0x10;
/// Number of base address registers in a type 0 header.
pub const BARS: usize = 6;

pub fn vendor_id(word: u32) -> u16 {
    (word & 0xffff) as u16
}

pub fn device_id(word: u32) -> u16 {
    (word >> 16) as u16
}

/// Whether a vendor ID means a real device is present.
pub fn present(vendor: u16) -> bool {
    vendor != NO_VENDOR && vendor != 0
}

/// Class code fields, in the order the specification lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Class {
    pub base: u8,
    pub subclass: u8,
    pub interface: u8,
    pub revision: u8,
}

pub fn class(word: u32) -> Class {
    Class {
        revision: (word & 0xff) as u8,
        interface: ((word >> 8) & 0xff) as u8,
        subclass: ((word >> 16) & 0xff) as u8,
        base: ((word >> 24) & 0xff) as u8,
    }
}

/// A network controller of any subclass.
pub fn is_network(decoded: Class) -> bool {
    decoded.base == CLASS_NETWORK
}

/// An Ethernet controller, which is the only network class this kernel drives.
pub fn is_ethernet(decoded: Class) -> bool {
    decoded.base == CLASS_NETWORK && decoded.subclass == SUBCLASS_ETHERNET
}

/// Header type without the multi-function flag.
pub fn header_type(word: u32) -> u8 {
    (((word >> 16) & 0xff) as u8) & 0x7f
}

/// Whether this function's device has more than one function.
pub fn multifunction(word: u32) -> bool {
    ((word >> 16) & 0x80) != 0
}

/// A decoded base address register.
///
/// Only the programmed address is decoded. Probing the window size means
/// writing all ones and reading back, which is a write to a live device, so it
/// is left out until there is a reason to claim the space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bar {
    /// The register is zero: this function does not use it.
    Empty,
    /// Port-mapped I/O, 32-bit address.
    Io { address: u32 },
    /// Memory-mapped, at a 16-byte aligned address.
    Memory { address: u64, prefetchable: bool, wide: bool },
}

pub fn bar(word: u32, high: u32) -> Bar {
    if word == 0 {
        return Bar::Empty;
    }
    if word & 1 != 0 {
        return Bar::Io { address: word & 0xffff_fffc };
    }
    // Bits 1 and 2 select the memory type: 0 is a 32-bit address, 2 is a 64-bit
    // address whose upper half lives in the next register.
    let wide = (word >> 1) & 0x3 == 0x2;
    let low = u64::from(word & 0xffff_fff0);
    Bar::Memory {
        address: if wide { (u64::from(high) << 32) | low } else { low },
        prefetchable: word & 0x8 != 0,
        wide,
    }
}

/// First entry of the capability list, if the header has one.
///
/// The pointer has to be at least 0x40, the end of the standard header, and is
/// aligned to four bytes.
pub fn capability_pointer(word: u32) -> Option<u8> {
    let pointer = ((word >> 8) & 0xff) as u8;
    if pointer < 0x40 {
        None
    } else {
        Some(pointer & 0xfc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_follow_the_ecam_layout() {
        let _lock = crate::test_lock::acquire();
        // Bus 0, device 0, function 0, register 0.
        assert_eq!(Address::new(0, 0, 0).offset(0), Some(0));
        // Each device is 32 KiB, each function 4 KiB, each bus 1 MiB.
        assert_eq!(Address::new(0, 1, 0).offset(0), Some(1 << 15));
        assert_eq!(Address::new(0, 0, 1).offset(0), Some(1 << 12));
        assert_eq!(Address::new(1, 0, 0).offset(0), Some(1 << 20));
        // The highest addressable function still fits in one bus.
        assert_eq!(
            Address::new(1, 31, 7).offset(CONFIG_BYTES - 4),
            Some((1 << 20) + (31 << 15) + (7 << 12) + 0xffc)
        );
        assert_eq!(Address::new(255, 31, 7).offset(CONFIG_BYTES - 4), Some(BUSES as u64 * BUS_BYTES - 4));
    }

    #[test]
    fn offsets_refuse_what_cannot_be_addressed() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(Address::new(0, 32, 0).offset(0), None, "device 32");
        assert_eq!(Address::new(0, 0, 8).offset(0), None, "function 8");
        assert_eq!(Address::new(0, 0, 0).offset(CONFIG_BYTES), None, "past the window");
        // Registers are 32-bit, so a misaligned offset is refused.
        assert_eq!(Address::new(0, 0, 0).offset(1), None);
        assert_eq!(Address::new(0, 0, 0).offset(2), None);
        assert_eq!(Address::new(0, 0, 0).offset(3), None);
        assert!(Address::new(0, 0, 0).offset(4).is_some());
    }

    #[test]
    fn identity_words_decode_into_vendor_and_device() {
        let _lock = crate::test_lock::acquire();
        let word = 0x29c0_8086u32;
        assert_eq!(vendor_id(word), 0x8086);
        assert_eq!(device_id(word), 0x29c0);
        assert!(present(vendor_id(word)));
        // An empty slot answers with all ones; a missing bus answers with zero.
        assert!(!present(vendor_id(0xffff_ffff)));
        assert!(!present(vendor_id(0x0000_0000)));
        assert_eq!(vendor_id(0x1234_ffff), 0xffff);
        assert_eq!(device_id(0x1234_ffff), 0x1234);
    }

    #[test]
    fn class_codes_decode_in_specification_order() {
        let _lock = crate::test_lock::acquire();
        // Revision 0x21, interface 0x10, subclass 0x04, base 0x02: an Ethernet
        // controller. Byte order is little-endian within the word.
        let word = 0x0204_1021u32;
        let decoded = class(word);
        assert_eq!(decoded.base, 0x02);
        assert_eq!(decoded.subclass, 0x04);
        assert_eq!(decoded.interface, 0x10);
        assert_eq!(decoded.revision, 0x21);
        assert_eq!(class(0).base, 0);
    }

    #[test]
    fn header_type_hides_the_multifunction_flag() {
        let _lock = crate::test_lock::acquire();
        // Type 0, single function.
        assert_eq!(header_type(0x0000_0000), 0);
        assert!(!multifunction(0x0000_0000));
        // Type 0 with the multi-function bit set.
        assert_eq!(header_type(0x0080_0000), 0);
        assert!(multifunction(0x0080_0000));
        // Type 1 bridge, single function.
        assert_eq!(header_type(0x0001_0000), 1);
        assert!(!multifunction(0x0001_0000));
        // Type 1 bridge with the bit set.
        assert_eq!(header_type(0x0081_0000), 1);
        assert!(multifunction(0x0081_0000));
    }

    #[test]
    fn base_address_registers_decode_each_kind() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(bar(0, 0), Bar::Empty);

        // Port-mapped: bit 0 set, low two bits of the address dropped.
        assert_eq!(bar(0x0000_c001, 0), Bar::Io { address: 0xc000 });

        // 32-bit memory: the low four bits are flags, not address.
        assert_eq!(
            bar(0xfe00_0008, 0),
            Bar::Memory { address: 0xfe00_0000, prefetchable: true, wide: false }
        );
        assert_eq!(
            bar(0xfebc_0000, 0),
            Bar::Memory { address: 0xfebc_0000, prefetchable: false, wide: false }
        );

        // 64-bit memory: the upper half comes from the following register.
        assert_eq!(
            bar(0x0000_0004, 0x0000_0001),
            Bar::Memory { address: 0x1_0000_0000, prefetchable: false, wide: true }
        );
        assert_eq!(
            bar(0xf000_000c, 0x0000_0002),
            Bar::Memory { address: 0x2_f000_0000, prefetchable: true, wide: true }
        );
    }

    #[test]
    fn capability_pointer_must_point_past_the_header() {
        let _lock = crate::test_lock::acquire();
        // Status register bits 8..16 hold the pointer.
        assert_eq!(capability_pointer(0x0000_0000), None);
        assert_eq!(capability_pointer(0x0000_3c00), None, "inside the header");
        assert_eq!(capability_pointer(0x0000_4000), Some(0x40));
        assert_eq!(capability_pointer(0x0000_4500), Some(0x44), "aligned down");
        assert_eq!(capability_pointer(0x0000_ff00), Some(0xfc));
    }

    #[test]
    fn class_predicates_separate_network_from_everything_else() {
        let _lock = crate::test_lock::acquire();
        let ethernet = class(0x0200_0000);
        assert!(is_network(ethernet));
        assert!(is_ethernet(ethernet));
        // A network controller that is not Ethernet still counts as network.
        let other = class(0x0280_0000);
        assert!(is_network(other));
        assert!(!is_ethernet(other));
        // Neighbouring base classes must not be mistaken for network.
        for base in [0x00u32, 0x01, 0x03, 0x04, 0x06, 0x0c] {
            let decoded = class(base << 24);
            assert!(!is_network(decoded), "base {base:#04x}");
            assert!(!is_ethernet(decoded), "base {base:#04x}");
        }
        assert_eq!(CLASS_NETWORK, 0x02);
        assert_eq!(SUBCLASS_ETHERNET, 0x00);
        assert_ne!(CLASS_STORAGE, CLASS_NETWORK);
        assert_ne!(CLASS_DISPLAY, CLASS_NETWORK);
    }

    #[test]
    fn the_window_covers_every_bus_exactly_once() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(u64::from(BUSES) * BUS_BYTES, 256 * 1024 * 1024);
        // The last offset of one bus is immediately before the next bus starts.
        let last = Address::new(0, 31, 7).offset(CONFIG_BYTES - 4).unwrap();
        let next = Address::new(1, 0, 0).offset(0).unwrap();
        assert_eq!(last + 4, next);
    }
}
