//! i.MX 8M Plus EVK second stage. DDR, UART2 pads and clock prepared by SPL.
pub const NAME: &str = "NXP i.MX8MP EVK";
pub const EARLY_UART: usize = 0x30890000;
core::arch::global_asm!(include_str!("../qemu_virt/start.S"),el=const 3,secure=const cfg!(CONFIG_SECURE_BOOT) as u32,auth=const cfg!(CONFIG_EFI_LOADER) as u32);
include!("../qemu_virt/common.rs");
fn reset_board() -> ! {
    unsafe { core::arch::asm!("smc #0",in("x0")0x84000009u64,options(noreturn)) }
}
#[cfg(CONFIG_EFI_LOADER)]
pub fn poweroff() -> ! {
    unsafe { core::arch::asm!("smc #0",in("x0")0x84000008u64,options(noreturn)) }
}
pub fn serial_init() {
    use crate::hw::{r, w};
    let b = EARLY_UART;
    w(b + 0x84, r(b + 0x84) | 0x4027);
    if r(b + 0x80) & 1 == 0 {
        w(b + 0x84, 0x4027);
        w(b + 0x88, 0x704);
        w(b + 0x90, 0xa81);
        w(b + 0xa4, 15);
        w(b + 0xa8, 207);
        w(b + 0x80, 1);
    }
}
