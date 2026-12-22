#![no_std]

// Shared, host-testable components. The firmware binary uses exactly these
// implementations, rather than a separate simulation of the inference engine.
pub mod acpi;
pub mod memory;
pub mod model;
pub mod protocol;
pub mod qwen;
pub mod hardware;
pub mod heap;
pub mod interrupts;
pub mod page;
pub mod paging;

pub mod catalog;
pub mod safety;
