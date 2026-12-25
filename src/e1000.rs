//! The Intel 8254x register layout, as far as reading a MAC address needs it.
//!
//! This is the first device the kernel talks to, so the part it touches is the
//! part that needs no writes: the status register and the first receive-address
//! pair, which the controller fills from its EEPROM when it comes out of reset.
//! Reading them proves three things at once — that the base address register
//! points at the device, that the window is mapped, and that the register
//! layout is the one expected.
//!
//! Nothing here programs the device. Reset, the descriptor rings and the
//! transmit path all write, and a wrong write to a live controller hangs the
//! machine rather than faulting, so they come after this is known to work.

/// Device control.
pub const REGISTER_CTRL: u16 = 0x0000;
/// Device status, including the link state.
pub const REGISTER_STATUS: u16 = 0x0008;
/// Receive address, low 32 bits: the first four octets of the MAC.
pub const REGISTER_RAL0: u16 = 0x5400;
/// Receive address, high 32 bits: the last two octets of the MAC.
pub const REGISTER_RAH0: u16 = 0x5404;

/// Transmit enable in the transmit control register.
pub const TCTL_EN: u32 = 1 << 1;
/// Pad short frames to the 64-byte minimum.
pub const TCTL_PSP: u32 = 1 << 3;
/// Collision threshold, 16 attempts, in the position the register expects.
pub const TCTL_CT_ETHERNET: u32 = 0x10 << 4;
/// Collision distance for a full-duplex link, in the position it expects.
pub const TCTL_COLD_FULL: u32 = 0x40 << 12;
/// Inter-packet gap for a 1000 Mbit link: the value the datasheet gives.
pub const TIPG_DEFAULT: u32 = 0x0060_200a;
/// Good packets received count, maintained by the controller itself.
pub const REGISTER_GPRC: u16 = 0x04074;
/// Good packets transmitted count.
pub const REGISTER_GPTC: u16 = 0x04080;

/// Management data interface: how the PHY registers are reached.
pub const REGISTER_MDIC: u16 = 0x0020;
/// PHY register 0, the control register.
pub const PHY_CONTROL: u32 = 0;
/// The address an 8254x answers on for its PHY.
pub const PHY_ADDRESS: u32 = 1;
/// Loopback: the controller feeds its own transmissions back to its receiver.
pub const PHY_CONTROL_LOOPBACK: u16 = 1 << 14;

/// Receive control.
pub const REGISTER_RCTL: u16 = 0x0100;

/// Receive enable in the receive control register.
pub const RCTL_EN: u32 = 1 << 1;
/// Accept unicast frames addressed to any station.
pub const RCTL_UPE: u32 = 1 << 3;
/// Accept multicast frames addressed to any group.
pub const RCTL_MPE: u32 = 1 << 4;
/// Accept broadcast frames.
pub const RCTL_BAM: u32 = 1 << 15;
/// Strip the trailing CRC before the frame reaches memory.
pub const RCTL_SECRC: u32 = 1 << 26;

/// Set link up in the control register.
pub const CTRL_SET_LINK_UP: u32 = 1 << 6;

/// Reset bit in the control register. Writing it starts a self-reset; the
/// device clears it when the reset is complete.
pub const CTRL_RESET: u32 = 1 << 26;

/// Transmit control.
pub const REGISTER_TCTL: u16 = 0x0400;
/// Transmit inter-packet gap.
pub const REGISTER_TIPG: u16 = 0x0410;
/// Transmit descriptor ring: base low, base high, length, head, tail.
pub const REGISTER_TDBAL: u16 = 0x3800;
pub const REGISTER_TDBAH: u16 = 0x3804;
pub const REGISTER_TDLEN: u16 = 0x3808;
pub const REGISTER_TDH: u16 = 0x3810;
pub const REGISTER_TDT: u16 = 0x3818;
/// Receive descriptor ring: base low, base high, length, head, tail.
pub const REGISTER_RDBAL: u16 = 0x2800;
pub const REGISTER_RDBAH: u16 = 0x2804;
pub const REGISTER_RDLEN: u16 = 0x2808;
pub const REGISTER_RDH: u16 = 0x2810;
pub const REGISTER_RDT: u16 = 0x2818;
/// Interrupt mask set and clear.
pub const REGISTER_IMS: u16 = 0x00d0;
pub const REGISTER_IMC: u16 = 0x00d8;

/// Status bit: the link is up.
pub const STATUS_LINK_UP: u32 = 1 << 1;
/// Status bit: the device has finished loading its EEPROM.
pub const STATUS_INIT_DONE: u32 = 1 << 7;

/// Vendor ID of the controllers this layout describes.
pub const VENDOR_INTEL: u16 = 0x8086;

/// Device IDs sharing the 8254x register layout.
///
/// 0x100e is what `-device e1000` presents and the one the tests run against;
/// the rest are the other members of the family a real machine may show.
pub const DEVICES: [u16; 5] = [0x100e, 0x100f, 0x1004, 0x10d3, 0x153a];

/// Whether this function is a controller with the 8254x register layout.
pub fn is_supported(vendor: u16, device: u16) -> bool {
    vendor == VENDOR_INTEL && DEVICES.contains(&device)
}

/// A 48-bit Ethernet address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacAddress(pub [u8; 6]);

impl MacAddress {
    /// Assemble the address from the receive-address register pair.
    ///
    /// The controller stores it little-endian in both halves, so the low
    /// register holds the first four octets in order and the high register the
    /// last two.
    pub fn from_registers(low: u32, high: u32) -> Self {
        MacAddress([
            (low & 0xff) as u8,
            ((low >> 8) & 0xff) as u8,
            ((low >> 16) & 0xff) as u8,
            ((low >> 24) & 0xff) as u8,
            (high & 0xff) as u8,
            ((high >> 8) & 0xff) as u8,
        ])
    }

    /// The register values that would produce this address.
    pub fn to_registers(self) -> (u32, u32) {
        let low = u32::from(self.0[0])
            | (u32::from(self.0[1]) << 8)
            | (u32::from(self.0[2]) << 16)
            | (u32::from(self.0[3]) << 24);
        let high = u32::from(self.0[4]) | (u32::from(self.0[5]) << 8);
        (low, high)
    }

    /// Whether this looks like a station address rather than a missing device.
    ///
    /// An unprogrammed controller answers with zeros, a dead bus with ones, and
    /// a station address is always unicast.
    pub fn is_valid(self) -> bool {
        let all_zero = self.0.iter().all(|&byte| byte == 0);
        let all_ones = self.0.iter().all(|&byte| byte == 0xff);
        !all_zero && !all_ones && self.0[0] & 1 == 0
    }

    /// Whether the address is locally administered rather than from an OUI.
    pub fn is_local(self) -> bool {
        self.0[0] & 2 != 0
    }

    /// Format as `aa:bb:cc:dd:ee:ff` into a caller-supplied buffer.
    ///
    /// A fixed buffer keeps this usable before the heap exists, and makes the
    /// formatting testable without a formatter.
    pub fn to_text(self, buffer: &mut [u8; 17]) -> &str {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = 0;
        for (index, byte) in self.0.iter().enumerate() {
            if index != 0 {
                buffer[out] = b':';
                out += 1;
            }
            buffer[out] = HEX[usize::from(byte >> 4)];
            out += 1;
            buffer[out] = HEX[usize::from(byte & 0x0f)];
            out += 1;
        }
        core::str::from_utf8(&buffer[..out]).unwrap_or("??")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_register_pair_round_trips() {
        let _lock = crate::test_lock::acquire();
        // What QEMU programs into a fresh e1000: 52:54:00:12:34:56.
        let mac = MacAddress::from_registers(0x1200_5452, 0x0000_5634);
        assert_eq!(mac, MacAddress([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]));
        assert_eq!(mac.to_registers(), (0x1200_5452, 0x0000_5634));

        // Every octet position survives the trip in both directions.
        let pattern = MacAddress([0x02, 0x11, 0x22, 0x33, 0x44, 0x55]);
        let (low, high) = pattern.to_registers();
        assert_eq!(MacAddress::from_registers(low, high), pattern);
        assert_eq!(low, 0x3322_1102);
        assert_eq!(high, 0x0000_5544);
    }

    #[test]
    fn text_formatting_fills_exactly_seventeen_bytes() {
        let _lock = crate::test_lock::acquire();
        let mut buffer = [0u8; 17];
        let mac = MacAddress([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        assert_eq!(mac.to_text(&mut buffer), "52:54:00:12:34:56");
        assert_eq!(buffer.len(), 17);
        // Every byte of the buffer was written; no gap was left behind.
        assert!(buffer.iter().all(|&byte| byte != 0));

        let mut zeros = [0u8; 17];
        assert_eq!(
            MacAddress([0x00, 0x00, 0x00, 0x00, 0x00, 0x00]).to_text(&mut zeros),
            "00:00:00:00:00:00"
        );
        let mut ones = [0u8; 17];
        assert_eq!(
            MacAddress([0xff; 6]).to_text(&mut ones),
            "ff:ff:ff:ff:ff:ff"
        );
    }

    #[test]
    fn only_station_addresses_are_valid() {
        let _lock = crate::test_lock::acquire();
        assert!(MacAddress([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]).is_valid());
        // An unprogrammed controller reads as zeros; a dead bus as ones.
        assert!(!MacAddress([0x00; 6]).is_valid());
        assert!(!MacAddress([0xff; 6]).is_valid());
        // A multicast or broadcast address is not a station address.
        assert!(!MacAddress([0x01, 0x00, 0x5e, 0x00, 0x00, 0x01]).is_valid());
        assert!(!MacAddress([0xff, 0xff, 0xff, 0xff, 0xff, 0xff]).is_valid());
        // The all-zero case must not be rescued by the unicast bit.
        assert_eq!(MacAddress([0x00; 6]).0[0] & 1, 0);
    }

    #[test]
    fn local_addresses_are_flagged() {
        let _lock = crate::test_lock::acquire();
        // 0x52 has the locally-administered bit set, as QEMU's does.
        assert!(MacAddress([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]).is_local());
        // A real vendor OUI does not.
        assert!(!MacAddress([0x00, 0x1a, 0x2b, 0x00, 0x00, 0x01]).is_local());
    }

    #[test]
    fn transmit_control_bits_sit_where_the_register_expects() {
        let _lock = crate::test_lock::acquire();
        // Enable and pad occupy single bits in the low byte.
        assert_eq!(TCTL_EN, 0x2);
        assert_eq!(TCTL_PSP, 0x8);
        assert_eq!(TCTL_EN.count_ones(), 1);
        assert_eq!(TCTL_PSP.count_ones(), 1);
        assert_eq!(TCTL_EN & TCTL_PSP, 0);
        // The collision fields are shifted into place, not raw values.
        assert_eq!(TCTL_CT_ETHERNET, 0x100);
        assert_eq!(TCTL_COLD_FULL, 0x4_0000);
        assert_eq!(TCTL_CT_ETHERNET & 0xf, 0, "threshold must be shifted up");
        assert_eq!(TCTL_COLD_FULL & 0xfff, 0, "distance must be shifted up");
        // Enabling the transmitter must not collide with either field.
        assert_eq!(TCTL_EN & (TCTL_CT_ETHERNET | TCTL_COLD_FULL), 0);
        // And the whole word must leave the reserved high bits clear.
        let control = TCTL_EN | TCTL_PSP | TCTL_CT_ETHERNET | TCTL_COLD_FULL;
        assert_eq!(control >> 22, 0);
        // The inter-packet gap is three 10-bit fields, so nothing may spill
        // past bit 30. The datasheet value is 10, 8 and 6.
        assert_eq!(TIPG_DEFAULT >> 30, 0);
        assert_eq!(TIPG_DEFAULT & 0x3ff, 10);
        assert_eq!((TIPG_DEFAULT >> 10) & 0x3ff, 8);
        assert_eq!((TIPG_DEFAULT >> 20) & 0x3ff, 6);
        // They are different bits in the same register, so they must not
        // overlap.
        assert_eq!(CTRL_SET_LINK_UP & CTRL_RESET, 0, "distinct bits in CTRL");
        assert_eq!(CTRL_SET_LINK_UP, 0x40);
    }

    #[test]
    fn receive_control_bits_are_single_and_distinct() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(RCTL_EN, 0x2);
        assert_eq!(RCTL_BAM, 0x8000);
        assert_eq!(RCTL_SECRC, 0x400_0000);
        for bit in [RCTL_EN, RCTL_BAM, RCTL_SECRC] {
            assert_eq!(bit.count_ones(), 1);
        }
        let control = RCTL_EN | RCTL_BAM | RCTL_SECRC;
        assert_eq!(control & RCTL_EN, RCTL_EN);
        assert_eq!(control & RCTL_BAM, RCTL_BAM);
        assert_eq!(control & RCTL_SECRC, RCTL_SECRC);
        // Receive enable and transmit enable are different registers, so the
        // same bit position in each is expected and must not be confused.
        assert_eq!(RCTL_EN, TCTL_EN);
    }

    #[test]
    fn only_the_8254x_family_is_claimed() {
        let _lock = crate::test_lock::acquire();
        assert!(is_supported(VENDOR_INTEL, 0x100e));
        assert!(is_supported(VENDOR_INTEL, 0x10d3));
        // Right vendor, wrong device.
        assert!(!is_supported(VENDOR_INTEL, 0x1234));
        // Right device, wrong vendor.
        assert!(!is_supported(0x1af4, 0x100e));
        assert!(!is_supported(0xffff, 0xffff));
        assert_eq!(VENDOR_INTEL, 0x8086);
        // Every listed device is distinct, so the lookup is meaningful.
        for (index, device) in DEVICES.iter().enumerate() {
            assert!(!DEVICES[..index].contains(device), "duplicate {device:#06x}");
        }
    }

    #[test]
    fn register_offsets_are_word_aligned_and_inside_the_mapped_window() {
        let _lock = crate::test_lock::acquire();
        // The whole register file is 128 KiB. The window mapped for the device
        // is one 2 MiB page, so every register has to fall inside it.
        const WINDOW: u32 = 0x2_0000;
        let registers = [
            REGISTER_CTRL,
            REGISTER_STATUS,
            REGISTER_IMS,
            REGISTER_IMC,
            REGISTER_RCTL,
            REGISTER_GPRC,
            REGISTER_GPTC,
            REGISTER_TCTL,
            REGISTER_TIPG,
            REGISTER_RDBAL,
            REGISTER_RDBAH,
            REGISTER_RDLEN,
            REGISTER_RDH,
            REGISTER_RDT,
            REGISTER_TDBAL,
            REGISTER_TDBAH,
            REGISTER_TDLEN,
            REGISTER_TDH,
            REGISTER_TDT,
            REGISTER_RAL0,
            REGISTER_RAH0,
        ];
        for offset in registers {
            assert_eq!(offset % 4, 0, "offset {offset:#06x} is not word aligned");
            assert!(u32::from(offset) < WINDOW, "offset {offset:#06x} is outside the mapped window");
        }
        // No two registers may share an address.
        for (index, offset) in registers.iter().enumerate() {
            assert!(
                !registers[..index].contains(offset),
                "offset {offset:#06x} is listed twice"
            );
        }
        // The ring registers are four bytes apart, in the order the device uses.
        assert_eq!(REGISTER_TDBAH, REGISTER_TDBAL + 4);
        assert_eq!(REGISTER_TDLEN, REGISTER_TDBAL + 8);
        assert_eq!(REGISTER_TDT, REGISTER_TDBAL + 0x18);
        assert_eq!(REGISTER_RDBAH, REGISTER_RDBAL + 4);
        // The reset bit is a single bit and must not collide with anything in
        // the low byte, which holds the control flags.
        assert_eq!(CTRL_RESET.count_ones(), 1);
        assert_eq!(CTRL_RESET & 0xff, 0);
        // The receive-address pair must be adjacent, high after low.
        assert_eq!(REGISTER_RAH0, REGISTER_RAL0 + 4);
        // And the status bits must be distinct.
        assert_ne!(STATUS_LINK_UP, STATUS_INIT_DONE);
        assert_eq!(STATUS_LINK_UP, 0x2);
        assert_eq!(STATUS_INIT_DONE, 0x80);
    }
}
