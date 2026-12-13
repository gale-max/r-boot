//! EL1 identity map for a 4 KiB translation granule, 39-bit VA and 40-bit PA.
use crate::{bsp, hw::*, say, Res};
use core::arch::asm;
const GIB: usize = 1 << 30;
const BLOCK: usize = 1 << 21;
const PAGE: usize = 4096;
const AF: u64 = 1 << 10;
const XN: u64 = 3 << 53;
const DEV: u64 = AF | XN | 1;
const RAM: u64 = AF | (3 << 8) | (1 << 2) | 1;
const NC: u64 = AF | (3 << 8) | (2 << 2) | XN | 1;
const ROOT: usize = bsp::TABLES;
pub fn control() -> u64 {
    let v: u64;
    unsafe { asm!("mrs {},sctlr_el1",out(reg)v) }
    v
}
fn set(table: usize, index: usize, desc: u64) {
    w64(table + index * 8, desc)
}
pub fn enable() -> Res {
    let el: u64;
    unsafe { asm!("mrs {},CurrentEL",out(reg)el) }
    if el != 4 || control() & 1 != 0 {
        return Err("expected EL1 with translation off");
    }
    let end = bsp::memory_end();
    if !end.is_multiple_of(PAGE) || end > 4 * GIB {
        return Err("RAM alignment");
    }
    // L1, three L2 tables, then L3 tables for no-map holes and the RAM tail.
    unsafe { core::ptr::write_bytes(ROOT as *mut u8, 0, PAGE * 4) }
    set(ROOT, 0, DEV);
    bsp::fdt()?.walk(|n| {
        if n.enabled
            && n.depth == 1
            && n.prop("compatible")
                .is_some_and(|s| s.split(|b| *b == 0).any(|v| v == b"pci-host-ecam-generic"))
        {
            let ecam = n.reg(0)?;
            let last = (ecam.base + ecam.size - 1) / GIB;
            if last >= 512 {
                return Err("ECAM outside VA");
            }
            for i in ecam.base / GIB..=last {
                if i != 0 && i < 4 {
                    return Err("ECAM overlaps RAM aperture");
                }
                set(ROOT, i, (i * GIB) as u64 | DEV)
            }
        }
        Ok(())
    })?;
    let mut next = ROOT + 4 * PAGE;
    for addr in (bsp::DT..end).step_by(BLOCK) {
        let l1 = addr / GIB;
        let l2 = ROOT + PAGE * l1;
        let idx = addr / BLOCK % 512;
        set(ROOT, l1, l2 as u64 | 3);
        let attrs = if addr == bsp::DMA {
            NC
        } else if addr == bsp::TEXT {
            RAM
        } else {
            RAM | XN
        };
        if addr + BLOCK <= end && !crate::memory::lmb::nomap(addr, BLOCK) {
            set(l2, idx, addr as u64 | attrs)
        } else {
            if next >= bsp::DMA {
                return Err("L3 capacity");
            }
            let l3 = next;
            next += PAGE;
            unsafe { core::ptr::write_bytes(l3 as *mut u8, 0, PAGE) }
            set(l2, idx, l3 as u64 | 3);
            for p in (addr..end.min(addr + BLOCK)).step_by(PAGE) {
                if crate::memory::lmb::nomap(p, PAGE) {
                    continue;
                }
                set(l3, (p - addr) / PAGE, p as u64 | attrs | 2)
            }
        }
    }
    // Attr0 Device-nGnRnE, Attr1 Normal WBWA, Attr2 Normal non-cacheable.
    let tcr: u64 = (2 << 32) | (1 << 23) | (3 << 12) | (1 << 10) | (1 << 8) | 25;
    let ctl = control() | 0x1005;
    unsafe {
        asm!("dsb sy","msr mair_el1,{mair}","msr tcr_el1,{tcr}","msr ttbr0_el1,{root}",
 "isb","tlbi vmalle1","ic iallu","dsb sy","isb","msr sctlr_el1,{ctl}","isb",
 mair=in(reg)0x44ff00u64,tcr=in(reg)tcr,root=in(reg)ROOT,ctl=in(reg)ctl)
    }
    Ok(())
}
pub fn translate(p: usize) -> Result<(usize, u8), &'static str> {
    let par: u64;
    unsafe { asm!("at s1e1r,{}","isb","mrs {},par_el1",in(reg)p,out(reg)par) }
    if par & 1 != 0 {
        return Err("translation fault");
    }
    Ok((
        (par as usize & 0x0000_ffff_ffff_f000) | (p & 4095),
        (par >> 56) as u8,
    ))
}
pub fn info() -> Res {
    let s = control();
    say!(
        "EL1 MMU={} ICache={} DCache={} line={}",
        s & 1,
        (s >> 12) & 1,
        (s >> 2) & 1,
        super::cache::line()
    );
    for va in [bsp::EARLY_UART, bsp::TEXT, bsp::DMA, bsp::HEAP, bsp::LOAD] {
        let (pa, attr) = translate(va)?;
        say!("{:08x} -> {:08x} attr={:02x}", va, pa, attr);
    }
    Ok(())
}

#[cfg(CONFIG_EFI_LOADER)]
pub fn efi_execute(base: usize, on: bool) -> Res {
    let addr = ROOT + PAGE * (base / GIB) + 8 * ((base / BLOCK) % 512);
    let desc = r64(addr);
    if desc & 3 != 1 || desc & !XN != base as u64 | RAM {
        return Err("EFI mapping");
    }
    // Single-core EL1, dedicated block. Break before make and synchronize instruction fetch.
    unsafe {
        if on {
            for p in (base..base + BLOCK).step_by(super::cache::line()) {
                asm!("dc cvau,{}",in(reg)p)
            }
        }
        w64(addr, 0);
        asm!("dsb sy", "tlbi vmalle1", "dsb sy", "isb");
        w64(addr, if on { desc & !XN } else { desc | XN });
        asm!("dsb sy", "ic iallu", "dsb sy", "isb")
    }
    if (r64(addr) & XN == 0) != on {
        return Err("EFI execution permissions");
    }
    Ok(())
}
