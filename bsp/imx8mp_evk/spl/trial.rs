//! Board-specific console, SD wiring and trial watchdog for the SPL update path.
use super::{reg, say, usdhc};

pub(super) fn update_card() -> Result<usdhc::Card, &'static str> {
    usdhc::Card::open(0x30b40000)
}

pub(super) fn action() -> u8 {
    say("nor action [u=sd c=confirm enter=boot]\n");
    let now = || {
        let t: u64;
        unsafe { core::arch::asm!("mrs {},cntpct_el0",out(reg)t) }
        t
    };
    let hz: u64;
    unsafe { core::arch::asm!("mrs {},cntfrq_el0",out(reg)hz) }
    let start = now();
    while now().wrapping_sub(start) < hz {
        unsafe {
            if core::ptr::read_volatile(reg(0x98)) & 1 != 0 {
                return core::ptr::read_volatile(reg(0)) as u8;
            }
        }
    }
    0
}

pub(super) fn arm_watchdog() {
    // WCR WT uses half-second units. Keep SRS/WDA deasserted.
    let ticks = if cfg!(feature = "qtest-cs") {
        12u16
    } else {
        60u16
    };
    unsafe {
        core::ptr::write_volatile(0x30280000 as *mut u16, ((ticks - 1) << 8) | 0x34);
        core::arch::asm!("dsb sy");
    }
}
