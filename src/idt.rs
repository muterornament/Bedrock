//! Kernel-owned interrupt descriptor table, CPU exception stubs and fault
//! recovery.
//!
//! The table is built from `bedrock::interrupts` encoders so the bit layout is
//! unit-tested on the host. The assembly stubs here are the only part that
//! cannot be: they build the frame the dispatcher reads.
//!
//! Two design points matter:
//!
//! * Every gate is an interrupt gate, so IF is clear while a handler runs and
//!   a fault inside a handler cannot re-enter it.
//! * The stubs save XMM0-XMM15. The timer fires in the middle of the inference
//!   kernels, which keep live values in vector registers, and a handler that
//!   clobbered them would corrupt results silently. The firmware target is
//!   also built without a red zone (see `.cargo/config.toml`) for the same
//!   reason.

use core::arch::{asm, global_asm};
use core::fmt::Write;
use core::ptr;
use bedrock::interrupts::{self, InterruptFrame, RecoveryPoint};
use crate::serial::Serial;
use crate::{pic, timer};

/// IDT slots: 32 CPU exceptions, the remapped request lines, then empty slots.
const VECTORS: usize = 256;
/// Stubs that exist: the 32 CPU exceptions plus timer line IRQ0.
const HANDLERS: usize = 33;
/// Master 8259A line the timer arrives on.
const TIMER_IRQ: u8 = 0;

#[repr(C, align(16))]
struct Table([u64; VECTORS * 2]);

#[repr(C, packed)]
struct DescriptorPointer {
    limit: u16,
    base: u64,
}

static mut TABLE: Table = Table([0; VECTORS * 2]);
static mut RECOVERY: *mut RecoveryPoint = ptr::null_mut();
/// The location of the last fault and how many times in a row it has repeated.
static mut REPEATED_FAULT: (u64, u64, u32) = (0, 0, 0);
/// How many times one fault may repeat before recovery is refused.
const REPEAT_LIMIT: u32 = 32;

extern "sysv64" {
    fn isr_0();
    fn isr_1();
    fn isr_2();
    fn isr_3();
    fn isr_4();
    fn isr_5();
    fn isr_6();
    fn isr_7();
    fn isr_8();
    fn isr_9();
    fn isr_10();
    fn isr_11();
    fn isr_12();
    fn isr_13();
    fn isr_14();
    fn isr_15();
    fn isr_16();
    fn isr_17();
    fn isr_18();
    fn isr_19();
    fn isr_20();
    fn isr_21();
    fn isr_22();
    fn isr_23();
    fn isr_24();
    fn isr_25();
    fn isr_26();
    fn isr_27();
    fn isr_28();
    fn isr_29();
    fn isr_30();
    fn isr_31();
    fn isr_32();
    fn bedrock_recover_capture(point: *mut RecoveryPoint) -> u64;
    fn bedrock_recover_resume(point: *const RecoveryPoint) -> u64;
}

/// Handler address for each vector the kernel can receive.
const STUBS: [unsafe extern "sysv64" fn(); HANDLERS] = [
    isr_0,
    isr_1,
    isr_2,
    isr_3,
    isr_4,
    isr_5,
    isr_6,
    isr_7,
    isr_8,
    isr_9,
    isr_10,
    isr_11,
    isr_12,
    isr_13,
    isr_14,
    isr_15,
    isr_16,
    isr_17,
    isr_18,
    isr_19,
    isr_20,
    isr_21,
    isr_22,
    isr_23,
    isr_24,
    isr_25,
    isr_26,
    isr_27,
    isr_28,
    isr_29,
    isr_30,
    isr_31,
    isr_32,
];

global_asm!(
    r#"
.global isr_0
isr_0:
    push 0
    push 0
    jmp isr_common
.global isr_1
isr_1:
    push 0
    push 1
    jmp isr_common
.global isr_2
isr_2:
    push 0
    push 2
    jmp isr_common
.global isr_3
isr_3:
    push 0
    push 3
    jmp isr_common
.global isr_4
isr_4:
    push 0
    push 4
    jmp isr_common
.global isr_5
isr_5:
    push 0
    push 5
    jmp isr_common
.global isr_6
isr_6:
    push 0
    push 6
    jmp isr_common
.global isr_7
isr_7:
    push 0
    push 7
    jmp isr_common
.global isr_8
isr_8:
    push 8
    jmp isr_common
.global isr_9
isr_9:
    push 0
    push 9
    jmp isr_common
.global isr_10
isr_10:
    push 10
    jmp isr_common
.global isr_11
isr_11:
    push 11
    jmp isr_common
.global isr_12
isr_12:
    push 12
    jmp isr_common
.global isr_13
isr_13:
    push 13
    jmp isr_common
.global isr_14
isr_14:
    push 14
    jmp isr_common
.global isr_15
isr_15:
    push 0
    push 15
    jmp isr_common
.global isr_16
isr_16:
    push 0
    push 16
    jmp isr_common
.global isr_17
isr_17:
    push 17
    jmp isr_common
.global isr_18
isr_18:
    push 0
    push 18
    jmp isr_common
.global isr_19
isr_19:
    push 0
    push 19
    jmp isr_common
.global isr_20
isr_20:
    push 0
    push 20
    jmp isr_common
.global isr_21
isr_21:
    push 21
    jmp isr_common
.global isr_22
isr_22:
    push 0
    push 22
    jmp isr_common
.global isr_23
isr_23:
    push 0
    push 23
    jmp isr_common
.global isr_24
isr_24:
    push 0
    push 24
    jmp isr_common
.global isr_25
isr_25:
    push 0
    push 25
    jmp isr_common
.global isr_26
isr_26:
    push 0
    push 26
    jmp isr_common
.global isr_27
isr_27:
    push 0
    push 27
    jmp isr_common
.global isr_28
isr_28:
    push 0
    push 28
    jmp isr_common
.global isr_29
isr_29:
    push 29
    jmp isr_common
.global isr_30
isr_30:
    push 30
    jmp isr_common
.global isr_31
isr_31:
    push 0
    push 31
    jmp isr_common
.global isr_32
isr_32:
    push 0
    push 32
    jmp isr_common

isr_common:
    cld
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    sub rsp, 256
    movdqu [rsp], xmm0
    movdqu [rsp + 16], xmm1
    movdqu [rsp + 32], xmm2
    movdqu [rsp + 48], xmm3
    movdqu [rsp + 64], xmm4
    movdqu [rsp + 80], xmm5
    movdqu [rsp + 96], xmm6
    movdqu [rsp + 112], xmm7
    movdqu [rsp + 128], xmm8
    movdqu [rsp + 144], xmm9
    movdqu [rsp + 160], xmm10
    movdqu [rsp + 176], xmm11
    movdqu [rsp + 192], xmm12
    movdqu [rsp + 208], xmm13
    movdqu [rsp + 224], xmm14
    movdqu [rsp + 240], xmm15
    mov rbp, rdi
    and rsp, -16
    call interrupt_dispatch
    mov rsp, rbp
    sub rsp, 256
    movdqu xmm0, [rsp]
    movdqu xmm1, [rsp + 16]
    movdqu xmm2, [rsp + 32]
    movdqu xmm3, [rsp + 48]
    movdqu xmm4, [rsp + 64]
    movdqu xmm5, [rsp + 80]
    movdqu xmm6, [rsp + 96]
    movdqu xmm7, [rsp + 112]
    movdqu xmm8, [rsp + 128]
    movdqu xmm9, [rsp + 144]
    movdqu xmm10, [rsp + 160]
    movdqu xmm11, [rsp + 176]
    movdqu xmm12, [rsp + 192]
    movdqu xmm13, [rsp + 208]
    movdqu xmm14, [rsp + 224]
    movdqu xmm15, [rsp + 240]
    add rsp, 256
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq

.global bedrock_recover_capture
bedrock_recover_capture:
    mov qword ptr [rdi], rsp
    mov qword ptr [rdi + 8], rbp
    mov qword ptr [rdi + 16], rbx
    mov qword ptr [rdi + 24], r12
    mov qword ptr [rdi + 32], r13
    mov qword ptr [rdi + 40], r14
    mov qword ptr [rdi + 48], r15
    pushfq
    pop rax
    mov qword ptr [rdi + 56], rax
    xor eax, eax
    ret

.global bedrock_recover_resume
bedrock_recover_resume:
    mov rsp, qword ptr [rdi]
    mov rbp, qword ptr [rdi + 8]
    mov rbx, qword ptr [rdi + 16]
    mov r12, qword ptr [rdi + 24]
    mov r13, qword ptr [rdi + 32]
    mov r14, qword ptr [rdi + 40]
    mov r15, qword ptr [rdi + 48]
    mov rax, qword ptr [rdi + 56]
    push rax
    popfq
    mov eax, 1
    ret
    "#
);

/// Install the IDT. Must run after `gdt::init`, with interrupts disabled.
pub unsafe fn init() {
    let table = ptr::addr_of_mut!(TABLE);
    for vector in 0..VECTORS {
        let (low, high) = if vector < HANDLERS {
            // Only the double fault gets its own stack: it may be raised
            // precisely because the current stack is gone.
            let ist = if vector == 8 { interrupts::DOUBLE_FAULT_IST } else { 0 };
            interrupts::idt_entry(
                STUBS[vector] as usize as u64,
                interrupts::KERNEL_CODE,
                ist,
                interrupts::GATE_INTERRUPT,
            )
        } else {
            (0, 0)
        };
        (*table).0[vector * 2] = low;
        (*table).0[vector * 2 + 1] = high;
    }
    let pointer = DescriptorPointer {
        limit: (VECTORS * 16 - 1) as u16,
        base: table as u64,
    };
    asm!("lidt [{}]", in(reg) &pointer, options(readonly, nostack));
}

/// Record a resumable point in the caller's frame.
///
/// Returns 0 when called normally. A recovered fault restores the recorded
/// stack pointer and callee-saved registers and returns 1 from this same call,
/// so the caller continues as if the fault had been an ordinary early return.
pub unsafe fn capture(point: *mut RecoveryPoint) -> u64 {
    RECOVERY = point;
    let resumed = bedrock_recover_capture(point);
    if resumed != 0 {
        RECOVERY = ptr::null_mut();
    }
    resumed
}

/// Whether a fault right now would be resumed instead of halting the machine.
pub fn recovery_armed() -> bool {
    unsafe { !RECOVERY.is_null() }
}

/// Number of stubs installed, for the boot report.
pub const fn handlers() -> usize {
    HANDLERS
}

/// Entry point from every stub. Runs with interrupts disabled.
#[no_mangle]
pub extern "sysv64" fn interrupt_dispatch(frame: *mut InterruptFrame) {
    // SAFETY: the stub passes the address of the frame it just built on the
    // interrupted stack; that memory stays valid for the length of this call.
    let frame = unsafe { &mut *frame };
    if frame.vector == u64::from(interrupts::TIMER_VECTOR) {
        timer::tick();
        unsafe { pic::eoi(TIMER_IRQ) };
        return;
    }
    handle_exception(frame);
}

fn handle_exception(frame: &mut InterruptFrame) {
    let mut uart = Serial;
    let entry = interrupts::exception(frame.vector as u8);
    let name = entry.map(|e| e.name).unwrap_or("reserved");
    let _ = writeln!(
        uart,
        "ERR cpu-exception vector={} name={} error={:#x} rip={:#x} cs={:#x} rflags={:#x} rsp={:#x}",
        frame.vector, name, frame.error, frame.rip, frame.cs, frame.rflags, frame.rsp
    );
    if let Some(fault) = frame.page_fault() {
        let _ = writeln!(
            uart,
            "ERR page-fault address={:#x} present={} write={} user={} reserved={} fetch={}",
            read_cr2(),
            fault.present as u8,
            fault.write as u8,
            fault.user as u8,
            fault.reserved_bit as u8,
            fault.instruction_fetch as u8
        );
    }
    // Fail closed: only faults that a bad request can cause are resumed. A
    // fault that implicates kernel state halts, because continuing would run
    // on state the kernel can no longer trust.
    let recoverable = entry.map(|e| e.recoverable).unwrap_or(false);
    let point = unsafe { RECOVERY };
    if recoverable && !point.is_null() {
        // A fault that repeats at the same instruction with the same stack is
        // not being recovered from: resuming simply runs it again. Allow a few
        // repeats and then stop, so a broken recovery path produces a
        // diagnostic instead of a machine that appears to hang.
        let key = (frame.rip, frame.rsp);
        let repeated = unsafe {
            if REPEATED_FAULT.0 == key.0 && REPEATED_FAULT.1 == key.1 {
                REPEATED_FAULT.2 = REPEATED_FAULT.2.saturating_add(1);
            } else {
                REPEATED_FAULT = (key.0, key.1, 1);
            }
            REPEATED_FAULT.2
        };
        if repeated > REPEAT_LIMIT {
            let _ = writeln!(
                uart,
                "ERR fault-loop rip={:#x} rsp={:#x} repeats={} action=halt",
                frame.rip, frame.rsp, repeated
            );
        } else {
            // Report what the resume is about to use, because the failure mode
            // of a broken longjmp is a jump to a nonsense address with no clue
            // as to which value was wrong.
            let saved = unsafe { (*point).rsp };
            let return_address = if saved >= 0x1000 && saved % 8 == 0 {
                unsafe { ptr::read_volatile(saved as *const u64) }
            } else {
                0
            };
            let _ = writeln!(
                uart,
                "OK fault-recovered vector={} name={} action=resume point={:#x} saved-rsp={:#x} return={:#x}",
                frame.vector, name, point as u64, saved, return_address
            );
            // Does not return here: it restores the recorded frame and
            // continues in the caller that armed the recovery point.
            unsafe { bedrock_recover_resume(point) };
        }
    }
    let _ = writeln!(
        uart,
        "FATAL cpu-fault vector={} name={} action=halt",
        frame.vector, name
    );
    halt();
}

fn read_cr2() -> u64 {
    let value: u64;
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn halt() -> ! {
    loop {
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
