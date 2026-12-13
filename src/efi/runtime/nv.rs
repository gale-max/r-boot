//! Two reserved CFI eraseblocks following the system metadata pair.
//! Record header is published only after full data and CRC readback.
use super::*;
use crate::{
    drivers::cfi,
    hw::r,
    persist::{read, ERASE},
    Res,
};
pub const BASE: usize = 0x07f80000;
const MAGIC: u32 = 0x31564e45;
const STEP: usize = CAP + 152;
const SIZE: usize = 40 + STEP * (N - 3);
#[repr(align(8))]
pub struct Scratch(pub [u8; SIZE]);
impl Scratch {
    pub const fn new() -> Self {
        Self([0; SIZE])
    }
}
fn record(p: usize, b: &mut Scratch) -> Option<u32> {
    if r(p) != MAGIC {
        return None;
    }
    read(p + 8, &mut b.0);
    for x in &mut b.0 {
        *x = !*x
    }
    if crate::image::crc(&b.0) != r(p + 4) {
        return None;
    }
    Some(u32::from_le_bytes(b.0[..4].try_into().ok()?))
}
pub fn restore(s: &mut Data) -> Res {
    let mut newest = None;
    for p in [BASE, BASE + ERASE] {
        if let Some(seq) = record(p, &mut s.scratch) {
            newest = Some(newest.map_or((seq, p), |old: (u32, usize)| old.max((seq, p))));
        }
    }
    let Some((seq, addr)) = newest else {
        // Unbacked QEMU pflash starts zero-filled. Keep NV writes disabled.
        if (BASE..BASE + 2 * ERASE).step_by(4).all(|p| r(p) == 0) {
            return Ok(());
        }
        if r(BASE) != u32::MAX || r(BASE + ERASE) != u32::MAX {
            return Err("EFI variable store corrupt");
        }
        s.flash = BASE;
        s.next = BASE;
        return Ok(());
    };
    record(addr, &mut s.scratch).ok_or("EFI variable store read")?;
    let b = &s.scratch.0;
    for (n, t) in s.stamps.iter_mut().enumerate() {
        *t = u64::from_le_bytes(b[8 + n * 8..16 + n * 8].try_into().unwrap())
    }
    for (i, d) in b[40..].chunks_exact(STEP).enumerate() {
        let len = u32::from_le_bytes(d[..4].try_into().unwrap()) as usize;
        if len == 0 {
            continue;
        }
        let v = &mut s.vars[i + 3];
        v.attr = u32::from_le_bytes(d[4..8].try_into().unwrap());
        for (n, x) in v.id.iter_mut().enumerate() {
            *x = u64::from_le_bytes(d[8 + n * 8..16 + n * 8].try_into().unwrap())
        }
        for (n, x) in v.name.iter_mut().enumerate() {
            *x = u16::from_le_bytes([d[24 + n * 2], d[25 + n * 2]])
        }
        if len > CAP
            || v.name[63] != 0
            || v.name[0] == 0
            || if i < 4 {
                trust::index(v.id, &v.name) != Some(i) || v.attr != 39
            } else {
                v.attr != 7 || trust::index(v.id, &v.name).is_some()
            }
        {
            return Err("EFI variable record");
        }
        v.len = len;
        v.data[..len].copy_from_slice(&d[152..152 + len]);
    }
    s.flash = BASE;
    s.next = if addr == BASE { BASE + ERASE } else { BASE };
    s.seq = seq;
    Ok(())
}
pub fn commit(s: &mut Data) -> Res {
    if s.flash == 0 {
        return Err("EFI variable storage unavailable");
    }
    let p = s.next;
    let b = &mut s.scratch.0;
    b.fill(0);
    let seq = s.seq.checked_add(1).ok_or("EFI generation")?;
    b[..4].copy_from_slice(&seq.to_le_bytes());
    for (i, x) in s.stamps.iter().enumerate() {
        b[8 + i * 8..16 + i * 8].copy_from_slice(&x.to_le_bytes())
    }
    for (v, d) in s.vars[3..].iter().zip(b[40..].chunks_exact_mut(STEP)) {
        if v.len == 0 || v.attr & 1 == 0 {
            continue;
        }
        d[..4].copy_from_slice(&(v.len as u32).to_le_bytes());
        d[4..8].copy_from_slice(&v.attr.to_le_bytes());
        for (i, x) in v.id.iter().enumerate() {
            d[8 + i * 8..16 + i * 8].copy_from_slice(&x.to_le_bytes())
        }
        for (i, x) in v.name.iter().enumerate() {
            d[24 + i * 2..26 + i * 2].copy_from_slice(&x.to_le_bytes())
        }
        d[152..152 + v.len].copy_from_slice(&v.data[..v.len]);
    }
    let crc = crate::image::crc(b);
    let write = |at: usize, x: u32| (cfi::OPS.write)(&x as *const u32 as usize, at, 4);
    (cfi::OPS.erase)(p)?;
    // Zero-filled words are encoded as erased flash.
    for (i, d) in b.chunks_exact(4).enumerate() {
        let x = u32::from_le_bytes(d.try_into().unwrap());
        if x != 0 {
            write(p + 8 + i * 4, !x)?
        }
    }
    write(p + 4, crc)?;
    write(p, MAGIC)?;
    s.next = if p == s.flash { p + ERASE } else { s.flash };
    s.seq = seq;
    Ok(())
}
