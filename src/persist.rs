//! Two alternating CFI erase blocks per record. Commit word is written last.
use crate::{dm::Model, hw::*, image::crc, Res};
pub const START: usize = 0x07c00000;
pub const ERASE: usize = 0x40000;
pub const ENV: usize = START;
pub const STATE: usize = START + 2 * ERASE;
pub const SLOTS: usize = START + 4 * ERASE;
const MAGIC: u32 = 0x52424f54;
pub fn exists(dm: &mut Model) -> bool {
    dm.mtd(START, 0x400000).is_ok()
}
pub fn read(addr: usize, out: &mut [u8]) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = r8(addr + i)
    }
}
pub fn erase(dm: &mut Model, p: usize) -> Res {
    let d = dm.mtd(p, ERASE)?;
    if p < START || !p.is_multiple_of(ERASE) || (d.ops.identify)(d.reg.base)? != ERASE {
        return Err("flash geometry");
    }
    (d.ops.erase)(p)
}
pub fn write(dm: &mut Model, p: usize, data: &[u8]) -> Res {
    if p < START || !p.is_multiple_of(4) {
        return Err("flash address");
    }
    let d = dm.mtd(p, data.len().next_multiple_of(4))?;
    for (i, c) in data.chunks(4).enumerate() {
        let mut v = 0xffffffffu32;
        unsafe { core::ptr::copy_nonoverlapping(c.as_ptr(), (&mut v as *mut u32).cast(), c.len()) }
        if v != u32::MAX {
            (d.ops.write)(&v as *const u32 as usize, p + i * 4, 4)?
        }
    }
    Ok(())
}
fn valid(p: usize) -> Option<u32> {
    if r(p) != MAGIC {
        return None;
    }
    let mut buf = [0; 2040];
    read(p + 8, &mut buf);
    (r(p + 4) == crc(&buf)).then(|| r(p + 8))
}
fn latest(base: usize) -> Option<(usize, u32)> {
    [base, base + ERASE]
        .into_iter()
        .filter_map(|p| valid(p).map(|seq| (p, seq)))
        .max_by_key(|v| v.1)
}
pub fn load(base: usize, out: &mut [u8]) -> bool {
    if let Some((p, _)) = latest(base) {
        read(p + 12, out);
        true
    } else {
        false
    }
}
pub fn save(dm: &mut Model, base: usize, data: &[u8]) -> Res {
    if data.len() > 2036 {
        return Err("record too large");
    }
    let (p, seq) = latest(base).unwrap_or((base + ERASE, 0));
    let next = if p == base { base + ERASE } else { base };
    let seq = seq.checked_add(1).ok_or("record generation")?;
    let mut buf = [255; 2048];
    buf[8..12].copy_from_slice(&seq.to_le_bytes());
    buf[12..12 + data.len()].copy_from_slice(data);
    let checksum = crc(&buf[8..]);
    buf[4..8].copy_from_slice(&checksum.to_le_bytes());
    erase(dm, next)?;
    write(dm, next + 4, &buf[4..])?;
    write(dm, next, &MAGIC.to_le_bytes())?;
    if valid(next) != Some(seq) {
        return Err("record verify");
    }
    Ok(())
}
