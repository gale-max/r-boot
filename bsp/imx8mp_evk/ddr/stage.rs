//! QEMU imx8mp-evk only. QEMU supplies RAM and preloads BL33 and DTB.
#![no_std]
#![no_main]
use core::{
    arch::asm,
    ptr::{read_volatile, write_volatile},
};
use ddr::{Memory, Plan, Region, Source};
core::arch::global_asm!(include_str!("entry.S"));
struct Ram;
impl Memory for Ram {
    fn load(&mut self, a: u64) -> u64 {
        unsafe { read_volatile(a as *const u64) }
    }
    fn store(&mut self, a: u64, v: u64) {
        unsafe { write_volatile(a as *mut u64, v) }
    }
    fn barrier(&mut self) {
        unsafe { asm!("dsb sy") }
    }
}
fn reg(offset: usize) -> *mut u32 {
    (0x30890000 + offset) as *mut u32
}
fn uart() {
    unsafe {
        write_volatile(reg(0x84), read_volatile(reg(0x84)) | 0x4027);
        if read_volatile(reg(0x80)) & 1 == 0 {
            for (off, v) in [
                (0x84, 0x4027),
                (0x88, 0x704),
                (0x90, 0xa81),
                (0xa4, 15),
                (0xa8, 207),
                (0x80, 1),
            ] {
                write_volatile(reg(off), v);
            }
        }
    }
}
fn say(msg: &str) {
    for b in msg.bytes() {
        unsafe {
            for _ in 0..100000 {
                if read_volatile(reg(0xb4)) & 16 == 0 {
                    write_volatile(reg(0x40), b as u32);
                    break;
                }
            }
        }
    }
}
fn stop(msg: &str) -> ! {
    say(msg);
    loop {
        unsafe { asm!("wfe") }
    }
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    stop("ddr panic\n")
}
const DTB: usize = 0x40000000;
const NEXT: usize = 0x40200000;
#[no_mangle]
extern "C" fn stage() -> ! {
    uart();
    say("ddr ocram prepared\n");
    let plan = Plan {
        source: Source::Prepared,
        bank: Region {
            start: DTB as u64,
            bytes: 0x10000000,
        },
        scratch: Region {
            start: 0x44000000,
            bytes: 0x100000,
        },
        reserved: &[Region {
            start: DTB as u64,
            bytes: 0x4000000,
        }],
        timeout_us: 0,
        poll_limit: 0,
    };
    if ddr::prepared(&plan, &mut Ram, || {}).is_err() {
        stop("ddr probe failed\n")
    }
    say("ddr probe ok 1m\n");
    unsafe {
        if read_volatile(DTB as *const u32) != 0xedfe0dd0 {
            stop("ddr invalid dtb\n")
        }
        if read_volatile(NEXT as *const u32) != 0x14000006
            || read_volatile((NEXT + 4) as *const [u8; 8]) != *b"RBOOT64!"
            || read_volatile((NEXT + 16) as *const u32) != 3
        {
            stop("ddr invalid stage\n")
        }
        asm!("dsb sy","isb","br x9",in("x9")NEXT,in("x0")DTB,options(noreturn))
    }
}
