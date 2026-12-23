#![no_std]

// Shared, host-testable components. The firmware binary uses exactly these
// implementations, rather than a separate simulation of the inference engine.
pub mod acpi;
pub mod arp;
pub mod dma;
pub mod ethernet;
pub mod e1000;
pub mod memory;
pub mod model;
pub mod neighbour;
pub mod net;
pub mod protocol;
pub mod qwen;
pub mod udp;
pub mod hardware;
pub mod heap;
pub mod interrupts;
pub mod ipv4;
pub mod page;
pub mod paging;
pub mod pci;

pub mod catalog;
pub mod safety;
pub mod sockets;
pub mod tcp;

/// Serialises tests that share a static memory pool or table, because the test
/// harness runs them on parallel threads and those statics are not synchronised.
#[cfg(test)]
pub mod test_lock {
    use core::sync::atomic::{AtomicBool, Ordering};

    static LOCK: AtomicBool = AtomicBool::new(false);

    pub struct Held;

    impl Drop for Held {
        fn drop(&mut self) {
            LOCK.store(false, Ordering::SeqCst);
        }
    }

    pub fn acquire() -> Held {
        while LOCK
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            core::hint::spin_loop();
        }
        Held
    }
}
