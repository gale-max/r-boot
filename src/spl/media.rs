//! SPL block reader. Sector offsets are relative to the selected hardware partition.
use super::fit::{self, Image};
use ddr::{fdt::cell, Region};
pub type Result<T> = core::result::Result<T, &'static str>;
pub const SLOT_SIZE: usize = 2 << 20;
pub const SECTOR: usize = 512;
pub trait Media {
    fn capacity(&self) -> u64;
    fn sector(&mut self, lba: u32, out: &mut [u8]) -> Result<()>;
}
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Device {
    Sd = 0,
    Boot0 = 1,
    Boot1 = 2,
    Nor = 3,
}
impl Device {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sd => "sd",
            Self::Boot0 => "emmc-boot0",
            Self::Boot1 => "emmc-boot1",
            Self::Nor => "spi-nor",
        }
    }
    pub fn locations(self) -> &'static [u32] {
        match self {
            Self::Sd | Self::Nor => &[2048, 8192],
            Self::Boot0 | Self::Boot1 => &[0],
        }
    }
}
pub fn read<'a>(
    dev: &mut impl Media,
    buf: &'a mut [u8],
    lba: u32,
    bank: Region,
) -> Result<Image<'a>> {
    let end = (lba as u64 + 1) * SECTOR as u64;
    if buf.len() != SLOT_SIZE || end > dev.capacity() {
        return Err("slot extent");
    }
    dev.sector(lba, &mut buf[..SECTOR])?;
    let size = cell(buf, 4)?;
    if cell(buf, 0)? != 0xd00dfeed || !(56..=SLOT_SIZE).contains(&size) {
        return Err("fit header");
    }
    if (lba as u64 + size.div_ceil(SECTOR) as u64) * SECTOR as u64 > dev.capacity() {
        return Err("slot extent");
    }
    for i in 1..size.div_ceil(SECTOR) {
        dev.sector(
            lba.checked_add(i as u32).ok_or("lba overflow")?,
            &mut buf[i * SECTOR..(i + 1) * SECTOR],
        )?;
    }
    let total = fit::verified_extent(&buf[..size])?;
    if total > buf.len()
        || (u64::from(lba) + total.div_ceil(SECTOR) as u64) * SECTOR as u64 > dev.capacity()
    {
        return Err("slot extent");
    }
    for i in size.div_ceil(SECTOR)..total.div_ceil(SECTOR) {
        dev.sector(
            lba.checked_add(i as u32).ok_or("lba overflow")?,
            &mut buf[i * SECTOR..(i + 1) * SECTOR],
        )?;
    }
    fit::parse_verified(&buf[..total], bank)
}

/// Resolve absolute paths in /chosen against enabled, tagged root controllers.
/// Only the early tree embedded in SPL supplies policy; media cannot change it.
pub fn order<T: Copy, const N: usize>(
    raw: &[u8],
    ports: [Option<(&str, T)>; N],
) -> Result<[Option<T>; N]> {
    let paths = raw.strip_suffix(&[0]).ok_or("boot order terminator")?;
    let mut result = [None; N];
    let mut used = [false; N];
    for (i, path) in paths.split(|v| *v == 0).enumerate() {
        let name = path.strip_prefix(b"/").ok_or("boot order path")?;
        let j = ports
            .iter()
            .position(|p| p.is_some_and(|(s, _)| s.as_bytes() == name))
            .ok_or("boot order controller")?;
        if i >= N || used[j] {
            return Err("boot order duplicate");
        }
        used[j] = true;
        result[i] = ports[j].map(|(_, p)| p);
    }
    Ok(result)
}
