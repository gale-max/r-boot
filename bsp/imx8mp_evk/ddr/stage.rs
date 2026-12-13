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
#[path = "../../../src/spl/atf.rs"]
mod atf;
#[cfg(feature = "sd")]
#[path = "../../../src/spl/fit.rs"]
mod fit;
#[cfg(feature = "sd")]
#[path = "../../../src/spl/media.rs"]
mod media;
#[cfg(feature = "sd")]
mod nor;
#[cfg(feature = "nor-managed")]
mod nor_boot;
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
    let mut ports = [None; 3];
    #[cfg(feature = "sd")]
    let mut policy = None;
    let mut console = false;
    let boot = boot::Boot::discover(include_bytes!(env!("SPL_DTB")), hz, ticks, |kind, node| {
        #[cfg(feature = "sd")]
        if node.depth == 1 && node.name == "chosen" {
            policy = node.prop("u-boot,spl-boot-order");
        }
        #[cfg(feature = "sd")]
        if node.depth == 1 && matches!(kind, early::Kind::Mmc | early::Kind::Spi) {
            let reg = node.reg(0)?;
            match (kind, reg.base) {
                (early::Kind::Mmc, 0x30b40000) if reg.size >= 0xc4 => {
                    ports[0] = Some((node.name, reg.base))
                }
                (early::Kind::Mmc, 0x30b60000) if reg.size >= 0xc4 => {
                    ports[1] = Some((node.name, reg.base))
                }
                (early::Kind::Spi, 0x30840000) if reg.size >= 28 => {
                    ports[2] = Some((node.name, reg.base))
                }
                _ => {}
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
    let Loaded {
        src,
        size,
        crc,
        slot,
        version,
        medium,
        bl31,
    } = from_media(
        media::order(policy.unwrap_or_default(), ports).unwrap_or_else(|e| stop(e)),
        bank,
    );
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
            medium,
            via_atf: bl31 != 0,
            ..report
        };
        say("spl copied crc ok\n");
        write_volatile(
            handoff::ADDRESS as *mut [u64; handoff::WORDS],
            report.encode(),
        );
        #[cfg(feature = "sd")]
        if bl31 != 0 {
            say("spl entering bl31\n");
            atf::enter(bl31, size)
        }
        asm!("dsb sy","ic iallu","dsb sy","isb","br x9",in("x9")NEXT,in("x0")DTB,in("x1")handoff::ADDRESS,options(noreturn))
    }
}

#[cfg(feature = "sd")]
struct Loaded {
    src: usize,
    size: usize,
    crc: u32,
    slot: u64,
    version: u64,
    medium: u8,
    bl31: usize,
}
#[cfg(feature = "sd")]
fn attempt(dev: &mut impl media::Media, kind: media::Device, bank: Region) -> Option<Loaded> {
    attempt_slots(
        dev,
        kind,
        bank,
        kind.locations().iter().copied().enumerate(),
    )
}
#[cfg(feature = "sd")]
fn attempt_slots(
    dev: &mut impl media::Media,
    kind: media::Device,
    bank: Region,
    slots: impl Iterator<Item = (usize, u32)>,
) -> Option<Loaded> {
    // Minimum bank covers both buffers. No references survive a rejected copy.
    let buf = unsafe { core::slice::from_raw_parts_mut(SOURCE as *mut u8, media::SLOT_SIZE) };
    for (i, lba) in slots {
        let image = match media::read(dev, buf, lba, bank) {
            Ok(v) => v,
            Err(e) => {
                say(kind.name());
                say(if i == 0 { " a: " } else { " b: " });
                say(e);
                say("\n");
                continue;
            }
        };
        let bl31 = if let Some(code) = image.bl31 {
            let dst = unsafe { core::slice::from_raw_parts_mut(fit::BL31 as *mut u8, code.len()) };
            dst.copy_from_slice(code);
            if dst != code {
                stop("bl31 copy failed\n")
            }
            code.len()
        } else {
            0
        };
        let dst = unsafe { core::slice::from_raw_parts_mut(DTB as *mut u8, image.dtb.len()) };
        dst.copy_from_slice(image.dtb);
        if dst != image.dtb {
            stop("dtb copy failed\n")
        }
        say(kind.name());
        say(if i == 0 {
            " slot=a version="
        } else {
            " slot=b version="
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
        return Some(Loaded {
            src: image.code.as_ptr() as usize,
            size: image.code.len(),
            crc: ddr::spl::crc32(image.code, &mut || {}),
            slot: i as u64 + 1,
            version: image.version as u64,
            medium: kind as u8,
            bl31,
        });
    }
    None
}
#[cfg(feature = "sd")]
fn from_media(ports: [Option<usize>; 3], bank: Region) -> Loaded {
    use media::Device::*;
    for base in ports.into_iter().flatten() {
        match base {
            0x30b40000 => match usdhc::Card::open(base) {
                Ok(mut dev) => {
                    if let Some(image) = attempt(&mut dev, Sd, bank) {
                        return image;
                    }
                }
                Err(e) => {
                    say(e);
                    say("\n")
                }
            },
            0x30b60000 => match usdhc::Card::emmc(base) {
                Ok((mut dev, orig)) => {
                    let order = if orig >> 3 & 7 == 2 {
                        [(2, Boot1), (1, Boot0)]
                    } else {
                        [(1, Boot0), (2, Boot1)]
                    };
                    for (access, kind) in order {
                        let image = match dev.select(orig, access) {
                            Ok(()) => attempt(&mut dev, kind, bank),
                            Err(e) => {
                                say(e);
                                say("\n");
                                None
                            }
                        };
                        if dev.select(orig, orig & 7).is_err() {
                            stop("emmc restore failed\n")
                        }
                        say("emmc partition restored\n");
                        if let Some(image) = image {
                            return image;
                        }
                    }
                }
                Err(e) => {
                    say("emmc: ");
                    say(e);
                    say("\n")
                }
            },
            0x30840000 => match nor::Nor::open(base) {
                Ok(mut dev) => {
                    #[cfg(feature = "nor-managed")]
                    let choice = nor_boot::boot(&mut dev, bank).unwrap_or_else(|e| {
                        say(e);
                        say("\n");
                        None
                    });
                    #[cfg(not(feature = "nor-managed"))]
                    let choice = attempt(&mut dev, Nor, bank);
                    if let Some(image) = choice {
                        return image;
                    }
                }
                Err(e) => {
                    say(e);
                    say("\n");
                }
            },
            _ => stop("unknown boot controller\n"),
        }
    }
    stop("spl recovery required\n")
}
