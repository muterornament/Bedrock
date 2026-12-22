//! The kernel-owned stack and the one-way switch onto it.
//!
//! The stack lives in a static area with a whole page reserved below it. That
//! page is part of the same object, so clearing its page-table entry cannot
//! unmap anything else, and an overflow faults instead of quietly overwriting
//! whatever the linker put next.
//!
//! Switching stacks abandons the firmware stack, so the handoff carries the
//! remaining boot state in a structure that stays where it was built. The
//! firmware stack is never reused, which is what keeps that structure valid.

use core::arch::asm;
use core::ffi::c_void;
use core::ptr;
use bedrock::paging::PAGE_BYTES;

/// Size of the kernel stack proper.
pub const STACK_BYTES: usize = 32 * 1024;

#[repr(C, align(4096))]
struct Area {
    /// Reserved and unmapped: the guard page.
    guard: [u8; PAGE_BYTES as usize],
    stack: [u8; STACK_BYTES],
}

static mut AREA: Area = Area {
    guard: [0; PAGE_BYTES as usize],
    stack: [0; STACK_BYTES],
};

/// First address of the guard page. Its page-table entry is cleared, so any
/// access to it raises a page fault.
pub fn guard_address() -> u64 {
    ptr::addr_of!(AREA) as u64
}

/// One past the last usable byte of the kernel stack, 16-byte aligned.
pub fn stack_top() -> u64 {
    (guard_address() + PAGE_BYTES + STACK_BYTES as u64) & !0x0f
}

/// Move onto the kernel stack and call `entry`, which must never return.
///
/// # Safety
/// `top` must be the top of a mapped, writable stack, `entry` must diverge, and
/// everything `context` points at must outlive the call. The caller's stack is
/// abandoned and must not be reused afterwards.
pub unsafe fn switch(
    top: u64,
    entry: extern "sysv64" fn(*mut c_void) -> !,
    context: *mut c_void,
) -> ! {
    // rsp is 16-byte aligned at the call, so the callee sees the SysV layout it
    // expects. The context goes in rdi as a declared operand rather than a `mov`
    // inside the block: otherwise the allocator could put `entry` in rdi and the
    // write would destroy it before the call. Nothing else is touched, so no
    // register needs to be reserved. `ud2` is unreachable; it exists to turn a
    // returning entry point into a visible fault.
    asm!(
        "mov rsp, {stack}",
        "call {entry}",
        "ud2",
        stack = in(reg) top,
        entry = in(reg) entry as usize,
        in("rdi") context as usize,
        options(noreturn),
    );
}
