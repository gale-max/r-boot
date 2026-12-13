//! QEMU imx8mp-evk only. QEMU supplies RAM and preloads BL33 and DTB.
#![no_std]
#![no_main]
use core::{
    arch::asm,
    ptr::{read_volatile, write_volatile},
};
use ddr::{Memory, Plan, Region, Source};
core::arch::global_asm!(include_str!("entry.S"));
#[cfg(ddr_sim)]
#[path = "../../../ddr_sim.rs"]
mod sim;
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
#[cfg(not(feature = "sd"))]
include!(env!("SPL_MANIFEST"));
#[cfg(feature = "sd")]
#[path = "../../../src/spl/sd.rs"]
mod sd;
#[cfg(feature = "sd")]
mod usdhc;
const SOURCE: usize = 0x45000000;
const NEXT: usize = 0x40200000;
#[no_mangle]
extern "C" fn stage() -> ! {
    use ddr::{boot, early, handoff, spl::LoadError};
    let ticks = || {
        let t: u64;
        unsafe { asm!("isb","mrs {},cntpct_el0",out(reg)t,options(nostack)) }
        t
    };
    let hz: u64;
    unsafe { asm!("mrs {},cntfrq_el0",out(reg)hz,options(nostack)) }
    #[cfg(feature = "sd")]
    let mut mmc = None;
    let mut console = false;
    let boot = boot::Boot::discover(include_bytes!(env!("SPL_DTB")), hz, ticks, |kind, node| {
        #[cfg(feature = "sd")]
        if node.depth == 1 && kind == early::Kind::Mmc {
            let reg = node.reg(0)?;
            if reg.size >= 0xc4 {
                mmc = Some(reg.base)
            }
        }
        if kind == early::Kind::Serial && node.depth == 1 && node.reg(0)?.contains(0x30890000, 0xb8)
        {
            console = true
        }
        Ok(())
    })
    .expect("early graph");
    if !console
        || boot.bank().start != DTB as u64
        || !(0x6000000..=0x40000000).contains(&boot.bank().bytes)
    {
        stop("spl unsupported board\n")
    }
    uart();
    #[cfg(ddr_sim)]
    sim::run();
    say("ddr ocram prepared\n");
    let plan = Plan {
        source: Source::Prepared,
        bank: boot.bank(),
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
    let Ok(ready) = ddr::prepared(&plan, &mut Ram, || {}) else {
        stop("ddr probe failed\n")
    };
    #[cfg(feature = "sd")]
    let bank = ready.bank;
    let boot = boot.tested(ready, ticks()).expect("ram layout");
    say("ddr probe ok 1m\n");
    #[cfg(not(feature = "sd"))]
    let (src, size, crc) = (SOURCE, SIZE, CRC);
    #[cfg(feature = "sd")]
    let (src, size, crc, slot, version) = from_card(mmc.expect("sd node"), bank);
    #[cfg(feature = "sd")]
    let media_done = ticks();
    let region = |a: usize| Region {
        start: a as u64,
        bytes: size as u64,
    };
    let protected = [
        Region {
            start: DTB as u64,
            bytes: 0x200000,
        },
        Region {
            start: 0x42000000,
            bytes: 0x2000000,
        },
    ];
    let image = boot::Payload {
        source: region(src),
        destination: region(NEXT),
        protected: &protected,
        crc,
    };
    unsafe {
        let blob = core::slice::from_raw_parts(DTB as *const u8, 0x200000);
        let report = match boot.relocate(blob, image, ticks, || {}) {
            Ok(report) => report,
            Err(LoadError::Dtb) => stop("ddr invalid dtb\n"),
            Err(LoadError::Layout) => stop("spl invalid layout\n"),
            Err(LoadError::Checksum) => stop("spl crc failed\n"),
            Err(LoadError::Header) => stop("ddr invalid stage\n"),
        };
        #[cfg(feature = "sd")]
        let report = handoff::Report {
            slot,
            version,
            media_done,
            ..report
        };
        say("spl copied crc ok\n");
        write_volatile(
            handoff::ADDRESS as *mut [u64; handoff::WORDS],
            report.encode(),
        );
        asm!("dsb sy","ic iallu","dsb sy","isb","br x9",in("x9")NEXT,in("x0")DTB,in("x1")handoff::ADDRESS,options(noreturn))
    }
}

#[cfg(feature = "sd")]
fn from_card(base: usize, bank: Region) -> (usize, usize, u32, u64, u64) {
    // The board's minimum bank covers both buffers and the 1 MiB probe.
    let buf = unsafe { core::slice::from_raw_parts_mut(SOURCE as *mut u8, sd::SLOT_SIZE) };
    for (i, lba) in sd::SLOTS.iter().enumerate() {
        let card = match usdhc::Card::open(base) {
            Ok(c) => c,
            Err(e) => {
                say(e);
                say("\n");
                continue;
            }
        };
        match sd::read_slot(buf, *lba, bank, |sector, out| card.sector(sector, out)) {
            Ok(image) => {
                let dst =
                    unsafe { core::slice::from_raw_parts_mut(DTB as *mut u8, image.dtb.len()) };
                dst.copy_from_slice(image.dtb);
                if dst != image.dtb {
                    stop("sd dtb copy failed\n")
                }
                say(if i == 0 {
                    "sd slot=a version="
                } else {
                    "sd slot=b version="
                });
                let mut digits = [0u8; 10];
                let mut n = image.version;
                for digit in digits.iter_mut().rev() {
                    *digit = b'0' + (n % 10) as u8;
                    n /= 10
                }
                say(core::str::from_utf8(&digits)
                    .unwrap()
                    .trim_start_matches('0'));
                say(" verified\n");
                return (
                    image.code.as_ptr() as usize,
                    image.code.len(),
                    ddr::spl::crc32(image.code, &mut || {}),
                    i as u64 + 1,
                    image.version as u64,
                );
            }
            Err(e) => {
                say(if i == 0 { "sd a: " } else { "sd b: " });
                say(e);
                say("\n");
            }
        }
    }
    stop("sd recovery required\n")
}
