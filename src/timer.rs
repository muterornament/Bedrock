//! 8254 programmable interval timer, channel 0.
//!
//! The tick counter is the kernel's only clock. It is advanced from the timer
//! interrupt handler, so it also proves the IDT and the PIC are wired up.

use core::arch::asm;
use bedrock::interrupts;

const CHANNEL0: u16 = 0x40;
const COMMAND: u16 = 0x43;
/// Channel 0, access low byte then high byte, mode 2 (rate generator), binary.
const MODE_RATE_GENERATOR: u8 = 0x36;

/// Tick rate the kernel runs at.
pub const FREQUENCY: u32 = interrupts::TIMER_HZ;

static mut TICKS: u64 = 0;

unsafe fn outb(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

/// Program channel 0 for `hz`, returning the divisor actually loaded.
///
/// `None` means the 8254 cannot produce that rate and nothing was written, so
/// a bad request cannot leave the timer counting at an unintended rate.
pub unsafe fn program(hz: u32) -> Option<u16> {
    let divisor = interrupts::pit_divisor(hz)?;
    outb(COMMAND, MODE_RATE_GENERATOR);
    outb(CHANNEL0, divisor as u8);
    outb(CHANNEL0, (divisor >> 8) as u8);
    Some(divisor)
}

/// Advance the tick counter. Called from the timer interrupt only.
pub fn tick() {
    unsafe { TICKS = TICKS.wrapping_add(1) };
}

pub fn ticks() -> u64 {
    unsafe { TICKS }
}

/// Milliseconds since the timer was programmed.
pub fn millis() -> u64 {
    interrupts::ticks_to_millis(ticks(), FREQUENCY)
}

/// Divisor for the configured rate, for the boot report.
pub fn divisor() -> u16 {
    interrupts::pit_divisor(FREQUENCY).unwrap_or(0)
}
