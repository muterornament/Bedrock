//! 8259A interrupt controller, remapped off the CPU exception vectors.
//!
//! Firmware commonly leaves the master controller based at vector 0x08, where
//! it collides with the exception range. Bedrock moves both controllers to
//! 0x20/0x28 and then leaves only timer line IRQ0 unmasked.

use core::arch::asm;

const MASTER_COMMAND: u16 = 0x20;
const MASTER_DATA: u16 = 0x21;
const SLAVE_COMMAND: u16 = 0xa0;
const SLAVE_DATA: u16 = 0xa1;
/// Unused port used purely to give the older controllers time to settle.
const SETTLE: u16 = 0x80;

/// ICW1: begin initialisation, expect ICW4.
const ICW1_INIT: u8 = 0x11;
/// ICW4: 8086 mode.
const ICW4_8086: u8 = 0x01;

unsafe fn outb(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

unsafe fn settle() {
    outb(SETTLE, 0);
}

/// Remap the master and slave controllers onto `master_base` and `slave_base`.
///
/// Must run with interrupts disabled, before the timer is unmasked.
pub unsafe fn remap(master_base: u8, slave_base: u8) {
    // Start the initialisation sequence on both controllers first, so neither
    // can deliver a request while the cascade is being rewired.
    outb(MASTER_COMMAND, ICW1_INIT);
    settle();
    outb(SLAVE_COMMAND, ICW1_INIT);
    settle();
    outb(MASTER_DATA, master_base);
    settle();
    outb(SLAVE_DATA, slave_base);
    settle();
    // The slave arrives on master line 2.
    outb(MASTER_DATA, 0x04);
    settle();
    outb(SLAVE_DATA, 0x02);
    settle();
    outb(MASTER_DATA, ICW4_8086);
    settle();
    outb(SLAVE_DATA, ICW4_8086);
    settle();
    // Everything masked until the caller opens exactly what it needs.
    outb(MASTER_DATA, 0xff);
    outb(SLAVE_DATA, 0xff);
}

/// Open one request line and leave every other line masked.
pub unsafe fn unmask_only(line: u8) {
    let (port, bit) = if line < 8 {
        (MASTER_DATA, line)
    } else {
        (SLAVE_DATA, line - 8)
    };
    let mut mask = inb(port);
    mask &= !(1 << bit);
    outb(port, mask);
    if line >= 8 {
        // The slave only reaches the CPU through master line 2.
        let mut master = inb(MASTER_DATA);
        master &= !(1 << 2);
        outb(MASTER_DATA, master);
    }
}

/// Current mask of one controller: a set bit means the line is masked.
pub unsafe fn mask(master: bool) -> u8 {
    inb(if master { MASTER_DATA } else { SLAVE_DATA })
}

/// End of interrupt for a request line, cascading through the slave.
pub unsafe fn eoi(line: u8) {
    if line >= 8 {
        outb(SLAVE_COMMAND, 0x20);
    }
    outb(MASTER_COMMAND, 0x20);
}

unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    value
}
