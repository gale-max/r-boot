//! Load and verify selected FIT slots, then stage BL31 and the DTB.
use super::{fit, media, say, stop, Region, DTB, SOURCE};
pub(super) struct Loaded {
    pub(super) src: usize,
    pub(super) size: usize,
    pub(super) crc: u32,
    pub(super) slot: u64,
    pub(super) version: u64,
    pub(super) medium: u8,
    pub(super) bl31: usize,
}
pub(super) fn attempt(
    dev: &mut impl media::Media,
    kind: media::Device,
    bank: Region,
) -> Option<Loaded> {
    attempt_slots(
        dev,
        kind,
        bank,
        kind.locations().iter().copied().enumerate(),
    )
}
pub(super) fn attempt_slots(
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
