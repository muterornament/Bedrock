//! Descriptor rings and the legacy 8254x descriptor format.
//!
//! The controller reads and writes fixed 16-byte descriptors from memory in a
//! ring, and the driver's only job is to move two indices: the device owns
//! everything between head and tail, the driver owns the rest. That index
//! arithmetic is where a ring driver usually breaks — an off-by-one wraps a
//! packet over a descriptor that is still in flight — so it lives here as plain
//! data, tested on the host, rather than tangled up with register writes.
//!
//! One slot is always left empty, which is what distinguishes a full ring from
//! an empty one when both indices are equal.

/// Bytes per descriptor in the legacy format.
pub const DESCRIPTOR_BYTES: usize = 16;
/// Descriptors in the receive ring.
pub const RX_DESCRIPTORS: usize = 32;
/// Descriptors in the transmit ring.
pub const TX_DESCRIPTORS: usize = 32;
/// Smallest ring this module will build, since one slot is always reserved.
pub const MIN_DESCRIPTORS: usize = 2;

/// Command bit: this descriptor ends the packet.
pub const COMMAND_EOP: u8 = 1 << 0;
/// Command bit: pad short frames and append the checksum.
pub const COMMAND_IFCS: u8 = 1 << 1;
/// Command bit: report status when the descriptor is done.
pub const COMMAND_RS: u8 = 1 << 3;
/// Command bit: report the packet status of this one.
pub const COMMAND_RPS: u8 = 1 << 4;

/// Status bit: the device is finished with this descriptor.
pub const STATUS_DD: u8 = 1 << 0;
/// Status bit: the frame was received with an error.
pub const STATUS_EC: u8 = 1 << 1;

/// One legacy-format descriptor, in the layout the controller expects.
///
/// The field order and widths are fixed by the device, so the offsets are
/// pinned by a test rather than left to the compiler.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Descriptor {
    /// Physical address of the buffer.
    pub address: u64,
    /// Bytes to send, or bytes received.
    pub length: u16,
    /// Checksum offset, unused unless checksum offload is enabled.
    pub checksum_offset: u8,
    /// `COMMAND_*` bits.
    pub command: u8,
    /// `STATUS_*` bits, written by the device.
    pub status: u8,
    /// Checksum start, unused unless checksum offload is enabled.
    pub checksum_start: u8,
    /// Reserved in this format.
    pub special: u16,
}

impl Descriptor {
    /// A transmit descriptor for one whole packet.
    pub fn transmit(address: u64, length: u16) -> Self {
        Descriptor {
            address,
            length,
            command: COMMAND_EOP | COMMAND_IFCS | COMMAND_RS,
            ..Descriptor::default()
        }
    }

    /// A receive descriptor: an empty buffer the device may fill.
    pub fn receive(address: u64, length: u16) -> Self {
        Descriptor { address, length, ..Descriptor::default() }
    }

    /// Whether the device has finished with this descriptor.
    pub fn done(&self) -> bool {
        self.status & STATUS_DD != 0
    }

    /// Whether the device reported an error for it.
    pub fn failed(&self) -> bool {
        self.status & STATUS_EC != 0
    }
}

/// Head and tail indices for one ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    length: usize,
    head: usize,
    tail: usize,
}

impl Ring {
    /// A ring of `length` descriptors. Below two, the ring is raised to two:
    /// with one slot reserved for the full/empty distinction, a one-slot ring
    /// could never hold anything.
    pub const fn new(length: usize) -> Self {
        let length = if length < MIN_DESCRIPTORS { MIN_DESCRIPTORS } else { length };
        Ring { length, head: 0, tail: 0 }
    }

    pub const fn length(&self) -> usize {
        self.length
    }

    pub const fn head(&self) -> usize {
        self.head
    }

    pub const fn tail(&self) -> usize {
        self.tail
    }

    /// Descriptors the device has been given but not yet returned.
    pub fn used(&self) -> usize {
        (self.tail + self.length - self.head) % self.length
    }

    /// Descriptors the driver can still fill.
    pub fn free(&self) -> usize {
        self.length - 1 - self.used()
    }

    pub fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    /// Take the next slot to fill. `None` when the ring is full.
    pub fn push(&mut self) -> Option<usize> {
        if self.free() == 0 {
            return None;
        }
        let slot = self.tail;
        self.tail = (self.tail + 1) % self.length;
        Some(slot)
    }

    /// Release the oldest filled slot. `None` when there is nothing to take.
    pub fn pop(&mut self) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let slot = self.head;
        self.head = (self.head + 1) % self.length;
        Some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn descriptor_layout_is_pinned_to_the_device_format() {
        let _lock = crate::test_lock::acquire();
        assert_eq!(size_of::<Descriptor>(), DESCRIPTOR_BYTES);
        assert_eq!(offset_of!(Descriptor, address), 0);
        assert_eq!(offset_of!(Descriptor, length), 8);
        assert_eq!(offset_of!(Descriptor, checksum_offset), 10);
        assert_eq!(offset_of!(Descriptor, command), 11);
        assert_eq!(offset_of!(Descriptor, status), 12);
        assert_eq!(offset_of!(Descriptor, checksum_start), 13);
        assert_eq!(offset_of!(Descriptor, special), 14);
        // A ring must be a whole number of descriptors with no padding.
        assert_eq!(DESCRIPTOR_BYTES % 8, 0);
    }

    #[test]
    fn transmit_descriptors_end_the_packet_and_report() {
        let _lock = crate::test_lock::acquire();
        let descriptor = Descriptor::transmit(0x1000, 60);
        assert_eq!(descriptor.address, 0x1000);
        assert_eq!(descriptor.length, 60);
        assert_eq!(descriptor.command & COMMAND_EOP, COMMAND_EOP);
        assert_eq!(descriptor.command & COMMAND_IFCS, COMMAND_IFCS);
        assert_eq!(descriptor.command & COMMAND_RS, COMMAND_RS);
        // A fresh descriptor is not done and has no error.
        assert!(!descriptor.done());
        assert!(!descriptor.failed());
    }

    #[test]
    fn receive_descriptors_start_idle() {
        let _lock = crate::test_lock::acquire();
        let descriptor = Descriptor::receive(0x2000, 2048);
        assert_eq!(descriptor.address, 0x2000);
        assert_eq!(descriptor.length, 2048);
        // The device fills the command and status in, so the driver sets none.
        assert_eq!(descriptor.command, 0);
        assert_eq!(descriptor.status, 0);
        assert!(!descriptor.done());
    }

    #[test]
    fn status_bits_are_read_from_the_descriptor() {
        let _lock = crate::test_lock::acquire();
        let mut descriptor = Descriptor::transmit(0x1000, 64);
        descriptor.status = STATUS_DD;
        assert!(descriptor.done());
        assert!(!descriptor.failed());
        descriptor.status = STATUS_DD | STATUS_EC;
        assert!(descriptor.done());
        assert!(descriptor.failed());
        // An error without completion is not "done".
        descriptor.status = STATUS_EC;
        assert!(!descriptor.done());
        assert!(descriptor.failed());
    }

    #[test]
    fn a_new_ring_is_empty_and_fully_free() {
        let _lock = crate::test_lock::acquire();
        let ring = Ring::new(8);
        assert_eq!(ring.length(), 8);
        assert_eq!(ring.head(), 0);
        assert_eq!(ring.tail(), 0);
        assert!(ring.is_empty());
        assert_eq!(ring.used(), 0);
        // One slot is always reserved, so a ring of eight holds seven.
        assert_eq!(ring.free(), 7);
    }

    #[test]
    fn pushing_and_popping_walks_the_ring_in_order() {
        let _lock = crate::test_lock::acquire();
        let mut ring = Ring::new(4);
        assert_eq!(ring.push(), Some(0));
        assert_eq!(ring.push(), Some(1));
        assert_eq!(ring.push(), Some(2));
        // Three of four slots used, the fourth reserved.
        assert_eq!(ring.used(), 3);
        assert_eq!(ring.free(), 0);
        assert_eq!(ring.push(), None, "a full ring must refuse");

        assert_eq!(ring.pop(), Some(0));
        assert_eq!(ring.pop(), Some(1));
        assert_eq!(ring.pop(), Some(2));
        assert_eq!(ring.pop(), None, "an empty ring must refuse");
        assert!(ring.is_empty());
    }

    #[test]
    fn indices_wrap_without_skipping_a_slot() {
        let _lock = crate::test_lock::acquire();
        let mut ring = Ring::new(3);
        // Push and pop in lockstep so the ring never fills, and watch it wrap.
        let mut seen = [0usize; 6];
        for slot in seen.iter_mut() {
            *slot = ring.push().expect("space available");
            assert_eq!(ring.pop(), Some(*slot));
        }
        assert_eq!(seen, [0, 1, 2, 0, 1, 2]);
        assert!(ring.is_empty());
    }

    #[test]
    fn a_partly_used_ring_reports_both_ends() {
        let _lock = crate::test_lock::acquire();
        let mut ring = Ring::new(4);
        ring.push();
        ring.push();
        ring.push();
        assert_eq!(ring.used(), 3);
        assert_eq!(ring.free(), 0);
        ring.pop();
        assert_eq!(ring.used(), 2);
        assert_eq!(ring.free(), 1);
        // The next slot to fill is still the one at the tail, which is 3 here;
        // filling it wraps the tail back to the start.
        assert_eq!(ring.push(), Some(3));
        assert_eq!(ring.tail(), 0);
        assert_eq!(ring.used(), 3);
        assert_eq!(ring.free(), 0);
    }

    #[test]
    fn rings_below_two_slots_are_raised() {
        let _lock = crate::test_lock::acquire();
        // A one-slot ring could never hold anything, so it is raised to two.
        let mut ring = Ring::new(1);
        assert_eq!(ring.length(), 2);
        assert_eq!(ring.push(), Some(0));
        assert_eq!(ring.push(), None);
        let zero = Ring::new(0);
        assert_eq!(zero.length(), 2);
        assert_eq!(MIN_DESCRIPTORS, 2);
    }

    #[test]
    fn command_and_status_bits_do_not_collide() {
        let _lock = crate::test_lock::acquire();
        let commands = [COMMAND_EOP, COMMAND_IFCS, COMMAND_RS, COMMAND_RPS];
        for (index, bit) in commands.iter().enumerate() {
            assert_eq!(bit.count_ones(), 1, "command {index} is not a single bit");
            assert!(!commands[..index].contains(bit), "command {index} repeats");
        }
        assert_ne!(STATUS_DD, STATUS_EC);
        assert_eq!(STATUS_DD.count_ones(), 1);
        assert_eq!(STATUS_EC.count_ones(), 1);
        // The rings the driver builds are whole descriptors, with room to spare.
        assert!(RX_DESCRIPTORS >= MIN_DESCRIPTORS);
        assert!(TX_DESCRIPTORS >= MIN_DESCRIPTORS);
        assert_eq!(RX_DESCRIPTORS * DESCRIPTOR_BYTES % 8, 0);
        assert_eq!(TX_DESCRIPTORS * DESCRIPTOR_BYTES % 8, 0);
    }
}
