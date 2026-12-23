//! Descriptor-table, exception and timer encodings.
//!
//! Nothing in this module touches hardware. The firmware installs its GDT and
//! IDT from these encoders, and the host tests check the bit layout against the
//! Intel SDM, so a mistake in the split-field encoding is caught off-target.

/// Selector for the flat ring-0 code segment (GDT index 1).
pub const KERNEL_CODE: u16 = 0x08;
/// Selector for the flat ring-0 data segment (GDT index 2).
pub const KERNEL_DATA: u16 = 0x10;
/// Selector for the 64-bit task state segment (GDT index 3).
pub const TSS_SELECTOR: u16 = 0x18;
/// GDT slots: null, kernel code, kernel data, then the two halves of the TSS.
pub const GDT_ENTRIES: usize = 5;

/// Interrupt vector of the first remapped 8259A request line.
pub const IRQ_BASE: u8 = 0x20;
/// Timer interrupt: master 8259A IRQ0 after the remap.
pub const TIMER_VECTOR: u8 = IRQ_BASE;
/// First vector after the sixteen remapped request lines.
pub const IRQ_LIMIT: u8 = IRQ_BASE + 16;

/// IST slot reserved for the double-fault handler. IST indices are 1-based,
/// so this fills `interrupt_stack[0]`.
pub const DOUBLE_FAULT_IST: u8 = 1;
/// Size of the dedicated double-fault stack. A stack overflow must not fault
/// again on the stack that just overflowed.
pub const DOUBLE_FAULT_STACK_BYTES: usize = 16 * 1024;

/// Interrupt gate: clears IF on entry, so a fault handler cannot be re-entered.
pub const GATE_INTERRUPT: u8 = 0x8e;
/// Trap gate: leaves IF alone. Reserved for debugger-style vectors.
pub const GATE_TRAP: u8 = 0x8f;

/// Descriptor for a flat ring-0 64-bit code segment.
pub fn code_segment() -> u64 {
    0x00af_9a00_0000_ffff
}

/// Descriptor for a flat ring-0 data segment.
pub fn data_segment() -> u64 {
    0x00cf_9200_0000_ffff
}

/// The two 8-byte halves of a 64-bit task state segment descriptor.
///
/// The base is split across four non-contiguous fields and the limit across
/// two, which is why this is encoded once here instead of inline.
pub fn tss_descriptor(base: u64, limit: u32) -> (u64, u64) {
    let limit = u64::from(limit);
    let low = (limit & 0xffff)
        | ((base & 0x00ff_ffff) << 16)
        | (0x89 << 40) // present, DPL 0, available 64-bit TSS
        | (((limit >> 16) & 0x0f) << 48)
        | (((base >> 24) & 0xff) << 56);
    (low, base >> 32)
}

/// A single 16-byte IDT gate: offset split around the selector, IST index and
/// the type attributes.
pub fn idt_entry(handler: u64, selector: u16, ist: u8, gate: u8) -> (u64, u64) {
    let low = (handler & 0xffff)
        | (u64::from(selector) << 16)
        | (u64::from(ist & 0x07) << 32)
        | (u64::from(gate) << 40)
        | (((handler >> 16) & 0xffff) << 48);
    (low, handler >> 32)
}

/// One CPU exception vector.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Exception {
    pub vector: u8,
    pub name: &'static str,
    /// The CPU pushes an error code before the handler runs.
    pub pushes_error: bool,
    /// The kernel may abandon the faulting instruction and resume its caller.
    pub recoverable: bool,
}

const fn ex(vector: u8, name: &'static str, pushes_error: bool, recoverable: bool) -> Exception {
    Exception { vector, name, pushes_error, recoverable }
}

/// Vectors 0..=31 in order, as defined by the Intel SDM.
///
/// Only faults that can be produced by the *contents* of a request — a bad
/// operand, an illegal opcode, a breakpoint — are recoverable. Anything that
/// implies the kernel's own state is suspect (#DF, #TS, #NP, #SS, #GP, #PF,
/// #MC) halts instead, because resuming would run on state the kernel can no
/// longer trust.
pub const EXCEPTIONS: [Exception; 32] = [
    ex(0, "divide-error", false, true),
    ex(1, "debug", false, false),
    ex(2, "nmi", false, false),
    ex(3, "breakpoint", false, true),
    ex(4, "overflow", false, true),
    ex(5, "bound-range", false, true),
    ex(6, "invalid-opcode", false, true),
    ex(7, "device-not-available", false, false),
    ex(8, "double-fault", true, false),
    ex(9, "coprocessor-segment", false, false),
    ex(10, "invalid-tss", true, false),
    ex(11, "segment-not-present", true, false),
    ex(12, "stack-segment", true, false),
    ex(13, "general-protection", true, false),
    ex(14, "page-fault", true, false),
    ex(15, "reserved-15", false, false),
    ex(16, "x87-float", false, false),
    ex(17, "alignment-check", true, false),
    ex(18, "machine-check", false, false),
    ex(19, "simd-float", false, false),
    ex(20, "virtualization", false, false),
    ex(21, "control-protection", true, false),
    ex(22, "reserved-22", false, false),
    ex(23, "reserved-23", false, false),
    ex(24, "reserved-24", false, false),
    ex(25, "reserved-25", false, false),
    ex(26, "reserved-26", false, false),
    ex(27, "reserved-27", false, false),
    ex(28, "reserved-28", false, false),
    ex(29, "vmm-communication", true, false),
    ex(30, "security", true, false),
    ex(31, "reserved-31", false, false),
];

/// Metadata for a CPU exception vector, or `None` for anything above 31.
pub fn exception(vector: u8) -> Option<Exception> {
    if (vector as usize) < EXCEPTIONS.len() {
        Some(EXCEPTIONS[vector as usize])
    } else {
        None
    }
}

/// Decoded `#PF` error code.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PageFault {
    pub present: bool,
    pub write: bool,
    pub user: bool,
    pub reserved_bit: bool,
    pub instruction_fetch: bool,
}

impl PageFault {
    pub fn decode(error: u64) -> Self {
        PageFault {
            present: error & 0x01 != 0,
            write: error & 0x02 != 0,
            user: error & 0x04 != 0,
            reserved_bit: error & 0x08 != 0,
            instruction_fetch: error & 0x10 != 0,
        }
    }
}

/// Register state captured by an interrupt gate, in ascending stack order.
///
/// The field order is the stack layout the assembly stubs build, so it must not
/// be rearranged: `tests::frame_layout` pins every offset.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl InterruptFrame {
    /// Privilege level the fault interrupted, from the low two bits of CS.
    pub fn privilege(&self) -> u8 {
        (self.cs & 0x03) as u8
    }

    /// Interrupts were enabled at the point of the fault.
    pub fn interrupts_enabled(&self) -> bool {
        self.rflags & 0x200 != 0
    }

    pub fn page_fault(&self) -> Option<PageFault> {
        if self.vector == 14 {
            Some(PageFault::decode(self.error))
        } else {
            None
        }
    }
}

/// Saved stack pointer and callee-saved registers for fault recovery.
///
/// `capture` records this, a recovered fault restores it, and execution
/// continues immediately after the capture call with a non-zero result. The
/// field offsets are pinned by `tests::recovery_layout` because the assembly
/// side addresses them by literal offset.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RecoveryPoint {
    pub rsp: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rflags: u64,
    /// Where the capture call returns to.
    ///
    /// This is kept here rather than left on the stack, which is where a
    /// `ret` would normally find it. The saved stack pointer sits only a few
    /// bytes above the stack the interrupted code was using, so the frame the
    /// CPU pushes on the way into the fault handler lands exactly on top of
    /// that return address: the fault destroyed the record of where to resume.
    /// Keeping it in the structure puts it somewhere no fault frame reaches.
    pub return_address: u64,
}

impl RecoveryPoint {
    pub const EMPTY: RecoveryPoint = RecoveryPoint {
        rsp: 0,
        rbp: 0,
        rbx: 0,
        r12: 0,
        r13: 0,
        r14: 0,
        r15: 0,
        rflags: 0,
        return_address: 0,
    };

    /// A point that has never been captured cannot be resumed.
    pub fn is_armed(&self) -> bool {
        self.rsp != 0
    }
}

/// Input clock of the 8254 programmable interval timer.
pub const PIT_INPUT_HZ: u32 = 1_193_182;
/// Tick rate the kernel programs the timer for.
pub const TIMER_HZ: u32 = 100;
/// The 8254 counts down from a 16-bit divisor, so it cannot be programmed
/// below this rate.
pub const MIN_TIMER_HZ: u32 = 19;
/// The smallest usable divisor of 1 is faster than the input clock allows
/// meaningfully; rates above the input clock are rejected.
pub const MAX_TIMER_HZ: u32 = PIT_INPUT_HZ;

/// Divisor for a requested tick rate, rounded to the nearest count.
///
/// Returns `None` for a rate the 8254 cannot produce, so callers cannot
/// silently program a divisor of zero (which reads as 65536).
pub fn pit_divisor(hz: u32) -> Option<u16> {
    if hz < MIN_TIMER_HZ || hz > MAX_TIMER_HZ {
        return None;
    }
    let divisor = (PIT_INPUT_HZ + hz / 2) / hz;
    if divisor == 0 || divisor > 0xffff {
        None
    } else {
        Some(divisor as u16)
    }
}

/// Rate actually produced by a programmed divisor.
pub fn pit_frequency(divisor: u16) -> u32 {
    match divisor {
        0 => 0,
        divisor => PIT_INPUT_HZ / u32::from(divisor),
    }
}

/// Milliseconds elapsed for a tick count at a given rate.
pub fn ticks_to_millis(ticks: u64, hz: u32) -> u64 {
    if hz == 0 {
        return 0;
    }
    ticks.saturating_mul(1000) / u64::from(hz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn code_and_data_descriptors_are_flat_ring0() {
        // Present, DPL 0, executable/readable, long mode, 4 KiB granularity.
        assert_eq!(code_segment(), 0x00af_9a00_0000_ffff);
        assert_eq!((code_segment() >> 40) as u8, 0x9a);
        assert_eq!((code_segment() >> 53) & 1, 1, "long-mode bit");
        // Present, DPL 0, writable data, 32-bit default operand size.
        assert_eq!(data_segment(), 0x00cf_9200_0000_ffff);
        assert_eq!((data_segment() >> 40) as u8, 0x92);
        assert_eq!(KERNEL_CODE >> 3, 1);
        assert_eq!(KERNEL_DATA >> 3, 2);
        assert_eq!(TSS_SELECTOR >> 3, 3);
        assert!(GDT_ENTRIES >= 5, "null, code, data and a 16-byte TSS");
    }

    #[test]
    fn tss_descriptor_splits_the_base_across_four_fields() {
        let base = 0x0000_0001_2345_6780u64;
        let limit = 0x67u32;
        let (low, high) = tss_descriptor(base, limit);
        assert_eq!(high, base >> 32);
        assert_eq!(low & 0xffff, u64::from(limit), "limit 0..16");
        assert_eq!((low >> 16) & 0x00ff_ffff, base & 0x00ff_ffff, "base 0..24");
        assert_eq!((low >> 40) as u8, 0x89, "present 64-bit available TSS");
        assert_eq!((low >> 48) & 0x0f, (u64::from(limit) >> 16) & 0x0f, "limit 16..20");
        assert_eq!((low >> 56) & 0xff, (base >> 24) & 0xff, "base 24..32");
        // Round trip the base back out of the two halves.
        let rebuilt = (low >> 16 & 0x00ff_ffff) | ((low >> 56 & 0xff) << 24) | (high << 32);
        assert_eq!(rebuilt, base);
    }

    #[test]
    fn idt_entry_splits_the_handler_offset() {
        let handler = 0x0000_0000_1234_5678u64;
        let (low, high) = idt_entry(handler, KERNEL_CODE, DOUBLE_FAULT_IST, GATE_INTERRUPT);
        assert_eq!(high, handler >> 32);
        assert_eq!(low & 0xffff, handler & 0xffff, "offset 0..16");
        assert_eq!((low >> 16) & 0xffff, u64::from(KERNEL_CODE));
        assert_eq!((low >> 32) & 0x07, u64::from(DOUBLE_FAULT_IST));
        assert_eq!((low >> 40) as u8, GATE_INTERRUPT);
        assert_eq!((low >> 48) & 0xffff, (handler >> 16) & 0xffff, "offset 16..32");
        // A present ring-0 interrupt gate has the P bit and DPL 0.
        assert_eq!(GATE_INTERRUPT & 0x80, 0x80);
        assert_eq!((GATE_INTERRUPT >> 5) & 0x03, 0, "DPL 0");
        // The IST field is three bits wide and must be masked, not truncated.
        let (masked, _) = idt_entry(handler, KERNEL_CODE, 0xff, GATE_INTERRUPT);
        assert_eq!((masked >> 32) & 0x07, 0x07);
    }

    #[test]
    fn idt_entry_round_trips_a_high_half_offset() {
        let handler = 0xffff_ffff_8000_1abcu64;
        let (low, high) = idt_entry(handler, KERNEL_CODE, 0, GATE_INTERRUPT);
        let rebuilt = (low & 0xffff) | ((low >> 48 & 0xffff) << 16) | (high << 32);
        assert_eq!(rebuilt, handler);
    }

    #[test]
    fn exception_table_matches_the_error_code_convention() {
        // Every vector the SDM defines as pushing an error code.
        const WITH_ERROR: [u8; 10] = [8, 10, 11, 12, 13, 14, 17, 21, 29, 30];
        for vector in WITH_ERROR {
            assert!(exception(vector).unwrap().pushes_error, "vector {vector}");
        }
        // Every other vector, including all the reserved ones, does not.
        for vector in 0u8..32 {
            if !WITH_ERROR.contains(&vector) {
                assert!(!exception(vector).unwrap().pushes_error, "vector {vector}");
            }
        }
        assert!(exception(32).is_none());
        assert!(exception(255).is_none());
        assert_eq!(exception(0).unwrap().name, "divide-error");
        assert_eq!(exception(14).unwrap().name, "page-fault");
    }

    #[test]
    fn only_data_level_faults_are_recoverable() {
        for vector in 0u8..32 {
            let entry = exception(vector).unwrap();
            if entry.recoverable {
                assert!(
                    [0u8, 3, 4, 5, 6].contains(&vector),
                    "unexpected recoverable vector {vector}"
                );
            }
        }
        // Anything that implicates kernel state must halt.
        for vector in [2u8, 7, 8, 13, 14, 18] {
            assert!(!exception(vector).unwrap().recoverable, "vector {vector}");
        }
        assert_eq!(exception(0).unwrap().vector, 0);
        assert_eq!(exception(31).unwrap().vector, 31);
    }

    #[test]
    fn frame_layout_is_pinned_to_the_stack_order() {
        assert_eq!(offset_of!(InterruptFrame, r15), 0);
        assert_eq!(offset_of!(InterruptFrame, r8), 8 * 7);
        assert_eq!(offset_of!(InterruptFrame, rdi), 8 * 8);
        assert_eq!(offset_of!(InterruptFrame, rax), 8 * 14);
        assert_eq!(offset_of!(InterruptFrame, vector), 8 * 15);
        assert_eq!(offset_of!(InterruptFrame, error), 8 * 16);
        assert_eq!(offset_of!(InterruptFrame, rip), 8 * 17);
        assert_eq!(offset_of!(InterruptFrame, cs), 8 * 18);
        assert_eq!(offset_of!(InterruptFrame, rflags), 8 * 19);
        assert_eq!(offset_of!(InterruptFrame, rsp), 8 * 20);
        assert_eq!(offset_of!(InterruptFrame, ss), 8 * 21);
        assert_eq!(size_of::<InterruptFrame>(), 8 * 22);
    }

    #[test]
    fn recovery_layout_is_pinned_to_the_assembly_offsets() {
        assert_eq!(offset_of!(RecoveryPoint, rsp), 0);
        assert_eq!(offset_of!(RecoveryPoint, rbp), 8);
        assert_eq!(offset_of!(RecoveryPoint, rbx), 16);
        assert_eq!(offset_of!(RecoveryPoint, r12), 24);
        assert_eq!(offset_of!(RecoveryPoint, r13), 32);
        assert_eq!(offset_of!(RecoveryPoint, r14), 40);
        assert_eq!(offset_of!(RecoveryPoint, r15), 48);
        assert_eq!(offset_of!(RecoveryPoint, rflags), 56);
        assert_eq!(offset_of!(RecoveryPoint, return_address), 64);
        assert_eq!(size_of::<RecoveryPoint>(), 72);
        assert!(!RecoveryPoint::EMPTY.is_armed());
    }

    #[test]
    fn frame_helpers_decode_privilege_and_flags() {
        let mut frame: InterruptFrame = unsafe { core::mem::zeroed() };
        frame.cs = KERNEL_CODE as u64;
        assert_eq!(frame.privilege(), 0);
        frame.cs = 0x1b;
        assert_eq!(frame.privilege(), 3);
        frame.rflags = 0x202;
        assert!(frame.interrupts_enabled());
        frame.rflags = 0x002;
        assert!(!frame.interrupts_enabled());
    }

    #[test]
    fn page_fault_error_code_bits() {
        let fault = PageFault::decode(0x07);
        assert!(fault.present && fault.write && fault.user);
        assert!(!fault.reserved_bit && !fault.instruction_fetch);
        let missing = PageFault::decode(0x00);
        assert!(!missing.present && !missing.write);
        let fetch = PageFault::decode(0x11);
        assert!(fetch.present && fetch.instruction_fetch);
        let reserved = PageFault::decode(0x08);
        assert!(reserved.reserved_bit);

        let mut frame: InterruptFrame = unsafe { core::mem::zeroed() };
        frame.vector = 14;
        frame.error = 0x02;
        assert_eq!(frame.page_fault().map(|f| f.write), Some(true));
        frame.vector = 13;
        assert!(frame.page_fault().is_none());
    }

    #[test]
    fn pit_divisor_rounds_and_rejects_unusable_rates() {
        assert_eq!(pit_divisor(100), Some(11932));
        assert_eq!(pit_divisor(50), Some(23864));
        assert_eq!(pit_divisor(1000), Some(1193));
        // 18 Hz needs a divisor of 66288, past the 16-bit counter.
        assert_eq!(pit_divisor(18), None);
        assert_eq!(pit_divisor(19), Some(62799));
        assert_eq!(pit_divisor(0), None);
        assert_eq!(pit_divisor(PIT_INPUT_HZ + 1), None);
        // Every accepted rate must produce a non-zero divisor in range.
        for hz in MIN_TIMER_HZ..=2000 {
            let divisor = pit_divisor(hz).expect("rate in range");
            assert!(divisor >= 1);
            let actual = pit_frequency(divisor);
            assert!(actual > 0);
            assert!(
                actual.abs_diff(hz) * 100 <= hz * 100,
                "{hz} Hz produced {actual} Hz"
            );
        }
    }

    #[test]
    fn timer_math_converts_ticks_to_millis() {
        assert_eq!(ticks_to_millis(0, TIMER_HZ), 0);
        assert_eq!(ticks_to_millis(1, TIMER_HZ), 10);
        assert_eq!(ticks_to_millis(100, TIMER_HZ), 1000);
        assert_eq!(ticks_to_millis(250, TIMER_HZ), 2500);
        // Saturating multiply, then divide: the result cannot overflow.
        assert_eq!(ticks_to_millis(u64::MAX, TIMER_HZ), u64::MAX / 100);
        assert_eq!(ticks_to_millis(5, 0), 0);
        assert_eq!(pit_divisor(TIMER_HZ), Some(11932));
        // The rounded divisor is a shade long, so the rate it produces
        // truncates to 99 Hz rather than 100. That is the real rate.
        assert_eq!(pit_frequency(11932), 99);
        assert_eq!(pit_divisor(99), Some(12052));
    }

    #[test]
    fn vectors_do_not_overlap_the_remapped_irq_range() {
        assert_eq!(TIMER_VECTOR, 32);
        assert_eq!(IRQ_LIMIT, 48);
        assert!(IRQ_BASE as usize >= EXCEPTIONS.len());
        assert!((TIMER_VECTOR as usize) < 256);
    }
}
