//! MMC card enumeration, addressing and block commands.
use super::{
    block::Disk,
    sdhci::{self, cmd},
};
use crate::{hw::*, Res};
pub fn open(b: usize) -> Result<Disk, &'static str> {
    sdhci::init(b)?;
    cmd(b, 0, 0, 0)?;
    let end = ms() + 1000;
    let ocr = loop {
        let v = cmd(b, 1, 0x40ff8000, 2)?;
        if v >> 31 != 0 {
            break v;
        }
        if ms() > end {
            return Err("OCR");
        }
    };
    cmd(b, 2, 0, 1)?;
    cmd(b, 3, 1 << 16, 2)?;
    cmd(b, 7, 1 << 16, 3)?;
    cmd(b, 16, 512, 2)?;
    let mut disk = Disk::new(b, 4096, sector, |_| Ok(()))?;
    disk.state = ocr as usize;
    sdhci::transfer(b, 8, 0, disk.data(), false)?;
    let sectors = r(disk.data() + 212);
    if sectors != 0 {
        disk.blocks = Some(sectors as u64)
    }
    Ok(disk)
}
fn sector(d: &mut Disk, lba: u32, write: bool) -> Res {
    let arg = if d.state & 0x40000000 != 0 {
        lba
    } else {
        lba.checked_mul(512).ok_or("offset")?
    };
    sdhci::transfer(d.base, if write { 24 } else { 17 }, arg, d.data(), write)
}
