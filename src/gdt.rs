//! Kernel-owned GDT, installed after the boot-services handoff.
//!
//! The firmware's descriptor tables are not ours to rely on: it may keep its
//! own segment layout and it owns no double-fault stack. Bedrock installs a
//! flat ring-0 code/data pair plus a 64-bit TSS whose IST1 entry points at a
//! dedicated stack, so a stack overflow raises #DF on a working stack instead
//! of triple-faulting the machine.

use core::arch::asm;
use core::mem::size_of;
use core::ptr;
use bedrock::interrupts;

#[repr(C, align(16))]
struct Table([u64; interrupts::GDT_ENTRIES]);

/// 64-bit task state segment, in the SDM layout. It is packed because RSP0
/// sits at offset 4, immediately after a 4-byte reserved field.
#[repr(C, packed)]
struct TaskStateSegment {
    reserved0: u32,
    privilege_stack: [u64; 3],
    reserved1: u64,
    interrupt_stack: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    io_map_base: u16,
}

#[repr(C, align(16))]
struct Stack([u8; interrupts::DOUBLE_FAULT_STACK_BYTES]);

#[repr(C, packed)]
struct DescriptorPointer {
    limit: u16,
    base: u64,
}

static mut TABLE: Table = Table([0; interrupts::GDT_ENTRIES]);
static mut TSS: TaskStateSegment = TaskStateSegment {
    reserved0: 0,
    privilege_stack: [0; 3],
    reserved1: 0,
    interrupt_stack: [0; 7],
    reserved2: 0,
    reserved3: 0,
    io_map_base: 0,
};
static mut DOUBLE_FAULT_STACK: Stack = Stack([0; interrupts::DOUBLE_FAULT_STACK_BYTES]);

/// Install the GDT, reload every segment register and load the task register.
///
/// Must run at ring 0 with interrupts disabled, after `ExitBootServices`.
pub unsafe fn init() {
    let tss = ptr::addr_of_mut!(TSS);
    let stack = ptr::addr_of_mut!(DOUBLE_FAULT_STACK) as u64;
    let stack_top = (stack + interrupts::DOUBLE_FAULT_STACK_BYTES as u64) & !0x0f;
    // Write through raw pointers: taking a reference to a packed field is not
    // allowed, and both of these live at unaligned offsets.
    let ist = ptr::addr_of_mut!((*tss).interrupt_stack).cast::<u64>();
    ptr::write_unaligned(ist.add(interrupts::DOUBLE_FAULT_IST as usize - 1), stack_top);
    ptr::write_unaligned(
        ptr::addr_of_mut!((*tss).io_map_base),
        size_of::<TaskStateSegment>() as u16,
    );

    let (low, high) = interrupts::tss_descriptor(
        tss as u64,
        size_of::<TaskStateSegment>() as u32 - 1,
    );
    let table = ptr::addr_of_mut!(TABLE);
    (*table).0[0] = 0;
    (*table).0[1] = interrupts::code_segment();
    (*table).0[2] = interrupts::data_segment();
    (*table).0[3] = low;
    (*table).0[4] = high;

    let pointer = DescriptorPointer {
        limit: (interrupts::GDT_ENTRIES * size_of::<u64>() - 1) as u16,
        base: table as u64,
    };
    asm!("lgdt [{}]", in(reg) &pointer, options(readonly, nostack));

    // A far return is the only way to reload CS with the new descriptor.
    asm!(
        "push {selector}",
        "lea {target}, [rip + 2f]",
        "push {target}",
        "retfq",
        "2:",
        selector = in(reg) u64::from(interrupts::KERNEL_CODE),
        target = out(reg) u64,
    );
    // DS, ES and SS must name the new data segment; FS and GS are untouched
    // because nothing in the kernel uses them.
    asm!(
        "mov ds, {0:x}",
        "mov es, {0:x}",
        "mov ss, {0:x}",
        in(reg) interrupts::KERNEL_DATA,
    );
    asm!("ltr {0:x}", in(reg) interrupts::TSS_SELECTOR, options(nostack));
}

/// Top of the double-fault stack, for the boot report.
pub fn double_fault_stack_top() -> u64 {
    let base = ptr::addr_of!(DOUBLE_FAULT_STACK) as u64;
    (base + interrupts::DOUBLE_FAULT_STACK_BYTES as u64) & !0x0f
}
