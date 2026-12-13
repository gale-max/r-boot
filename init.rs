#![no_std]
#![no_main]
// Test-only AArch64 Linux PID 1. fd 1 is the kernel's /dev/console.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let msg = b"RBOOT_USERSPACE_OK\n";
    unsafe {
        core::arch::asm!("svc #0",in("x8")64usize,inout("x0")1usize=>_,in("x1")msg.as_ptr(),in("x2")msg.len());
        loop {
            core::arch::asm!("svc #0",in("x8")106usize,inout("x0")0usize=>_);
        }
    }
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop()
    }
}
