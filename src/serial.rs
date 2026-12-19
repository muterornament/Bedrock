//! Polled COM1 (16550-compatible) transport, independent of firmware.

use core::{arch::asm, fmt};

const BASE: u16 = 0x3f8;
const POLL_LIMIT: usize = 1_000_000;

pub struct Serial;

impl Serial {
    /// Configure COM1 for 115200 baud, eight data bits, no parity, one stop bit.
    /// Must be called at ring 0, on the boot CPU, with a compatible UART.
    pub unsafe fn init() -> Self {
        outb(BASE + 1, 0);
        outb(BASE + 3, 0x80);
        outb(BASE, 1);
        outb(BASE + 1, 0);
        outb(BASE + 3, 0x03);
        outb(BASE + 2, 0xc7);
        outb(BASE + 4, 0x03);
        Self
    }

    pub fn try_read(&mut self) -> Option<u8> {
        if unsafe { inb(BASE + 5) } & 1 != 0 { Some(unsafe { inb(BASE) }) } else { None }
    }
    pub fn read(&mut self) -> u8 {
        loop {
            // Polling is intentional until the kernel owns an IDT.
            if unsafe { inb(BASE + 5) } & 1 != 0 {
                return unsafe { inb(BASE) };
            }
            core::hint::spin_loop();
        }
    }

    fn send(&mut self, byte: u8) -> fmt::Result {
        for _ in 0..POLL_LIMIT {
            if unsafe { inb(BASE + 5) } & 0x20 != 0 {
                unsafe { outb(BASE, byte) };
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(fmt::Error)
    }
}

impl fmt::Write for Serial {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for b in text.bytes() {
            if b == b'\n' {
                self.send(b'\r')?;
            }
            self.send(b)?;
        }
        Ok(())
    }
}

unsafe fn outb(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    value
}
