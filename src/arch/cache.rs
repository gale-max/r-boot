use crate::{bsp, range, Res};
use core::arch::asm;
pub fn line() -> usize {
    let ctr: usize;
    unsafe { asm!("mrs {},ctr_el0",out(reg)ctr) }
    4 << ((ctr >> 16) & 15)
}
pub fn clean_invalidate(p: usize, n: usize) -> Res {
    range(p, n)?;
    if n == 0 {
        return Ok(());
    }
    let size = line();
    for addr in (p & !(size - 1)..p + n).step_by(size) {
        unsafe { asm!("dc civac,{}",in(reg)addr) }
    }
    unsafe { asm!("dsb sy") };
    Ok(())
}
// Keep the entire final sweep and transition stack-free. No Rust stores
// may dirty a line again between the clean to PoC and disabling SCTLR.C.
pub fn enter_linux(image: usize, fdt: usize) -> ! {
    unsafe {
        asm!(
 "msr daifset,#15","dsb sy",
 "2:","at s1e1r,x5","isb","mrs x9,par_el1","tbnz x9,#0,4f",
 "3:","dc civac,x5","add x5,x5,x6","tst x5,#4095","b.ne 3b","b 5f",
 "4:","add x5,x5,#4096",
 "5:","cmp x5,x7","b.lo 2b",
 "dsb sy","ic iallu","dsb sy","isb",
 "msr sctlr_el1,x8","isb","tlbi vmalle1","dsb sy","isb","br x4",
 in("x0")fdt,in("x1")0usize,in("x2")0usize,in("x3")0usize,in("x4")image,
 in("x5")bsp::DT,in("x6")line(),in("x7")bsp::memory_end(),in("x8")super::mmu::control()&!0x1005,
 options(noreturn,nostack))
    }
}
