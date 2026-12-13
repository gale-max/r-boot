//! QEMU virt EL2 board entry.
pub const NAME: &str = "ARM64 virt EL2 GICv3";
core::arch::global_asm!(include_str!("../qemu_virt/start.S"),el=const 2, secure=const cfg!(CONFIG_SECURE_BOOT) as u32,auth=const cfg!(CONFIG_EFI_LOADER) as u32);
include!("../qemu_virt/common.rs");
fn reset_board() -> ! {
    unsafe { core::arch::asm!("smc #0",in("x0")0x84000009u64,options(noreturn)) }
}

#[cfg(CONFIG_EFI_LOADER)]
pub fn poweroff() -> ! {
    unsafe { core::arch::asm!("smc #0",in("x0")0x84000008u64,options(noreturn)) }
}
