pub(crate) mod runtime;
mod services;
mod trust;
use crate::{arch::mmu, bsp, hw::*, range, say, Res};
pub use services::run;
type Result<T> = core::result::Result<T, &'static str>;
fn bytes<const N: usize>(s: &[u8], i: usize) -> Result<[u8; N]> {
    s.get(i..i + N)
        .ok_or("truncated PE")?
        .try_into()
        .map_err(|_| "PE field")
}
fn half(s: &[u8], i: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes(s, i)?))
}
fn word(s: &[u8], i: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(bytes(s, i)?) as usize)
}
fn map(src: &[u8], dst: &mut [u8], load_base: usize) -> Result<usize> {
    if !src.starts_with(b"MZ") {
        return Err("EFI DOS signature");
    }
    let pe = word(src, 60)?;
    if bytes::<4>(src, pe)? != *b"PE\0\0" || half(src, pe + 4)? != 0xaa64 {
        return Err("EFI machine");
    }
    let opt = pe + 24;
    let hdr = half(src, pe + 20)? as usize;
    let count = half(src, pe + 6)? as usize;
    if hdr < 112
        || half(src, opt)? != 0x20b
        || half(src, opt + 68)? != 10
        || !(1..=96).contains(&count)
    {
        return Err("EFI application header");
    }
    let image = word(src, opt + 56)?;
    let headers = word(src, opt + 60)?;
    let entry = word(src, opt + 16)?;
    let base = u64::from_le_bytes(bytes(src, opt + 24)?);
    if image > dst.len()
        || headers > image
        || headers > src.len()
        || headers < opt + hdr + count * 40
        || entry >= image
        || entry % 4 != 0
    {
        return Err("EFI image bounds");
    }
    let dst = &mut dst[..image];
    dst.fill(0);
    dst[..headers].copy_from_slice(&src[..headers]);
    let mut exec = false;
    let mut end = headers;
    for i in 0..count {
        let h = opt + hdr + i * 40;
        let va = word(src, h + 12)?;
        let len = word(src, h + 16)?;
        let raw = word(src, h + 20)?;
        end = if va < end {
            return Err("EFI section overlap");
        } else {
            va + len.max(word(src, h + 8)?)
        };
        if end > image || raw + len > src.len() {
            return Err("EFI section bounds");
        }
        dst[va..va + len].copy_from_slice(&src[raw..raw + len]);
        if (va..va + len).contains(&entry) && word(src, h + 36)? & 0x20000000 != 0 {
            exec = true
        }
    }
    if !exec {
        return Err("EFI entry");
    }
    if load_base as u64 != base {
        if half(src, pe + 22)? & 1 != 0 {
            return Err("fixed EFI image");
        }
        if word(src, opt + 108)? > 5 {
            if hdr < 160 {
                return Err("EFI directories");
            }
            let mut i = word(src, opt + 152)?;
            let stop = i + word(src, opt + 156)?;
            if stop > image {
                return Err("EFI relocation table");
            }
            while i < stop {
                let page = word(dst, i)?;
                let n = word(dst, i + 4)?;
                if n < 8 || n % 2 != 0 || i + n > stop {
                    return Err("EFI relocation block");
                }
                for j in (i + 8..i + n).step_by(2) {
                    let item = half(dst, j)?;
                    if item == 0 {
                        continue;
                    }
                    if item >> 12 != 10 {
                        return Err("EFI relocation type");
                    }
                    let p = page + (item & 4095) as usize;
                    let old = u64::from_le_bytes(bytes(dst, p)?);
                    dst[p..p + 8].copy_from_slice(
                        &old.wrapping_sub(base)
                            .wrapping_add(load_base as u64)
                            .to_le_bytes(),
                    )
                }
                i += n
            }
        }
    }
    Ok(load_base + entry)
}
extern "efiapi" fn unsupported() -> usize {
    (1usize << 63) | 3
}
extern "efiapi" fn output(_: usize, s: *const u16) -> usize {
    for i in 0..32768 {
        let c = unsafe { *s.add(i) };
        if c == 0 {
            return 0;
        }
        put(if c < 128 { c as u8 } else { b'?' })
    }
    unsupported()
}
extern "efiapi" fn stall(us: usize) -> usize {
    let start = ms();
    while ms() - start < us.div_ceil(1000) as i64 {}
    0
}
extern "efiapi" fn copy(d: *mut u8, s: *const u8, n: usize) {
    unsafe { core::ptr::copy(s, d, n) }
}
extern "efiapi" fn fill(d: *mut u8, n: usize, b: u8) {
    unsafe { core::ptr::write_bytes(d, b, n) }
}
extern "efiapi" fn crc(p: *const u8, n: usize, v: *mut u32) -> usize {
    unsafe { *v = crate::image::crc(core::slice::from_raw_parts(p, n)) }
    0
}
fn header(t: &mut [usize], sig: &[u8; 8]) {
    let n = core::mem::size_of_val(t);
    t[0] = usize::from_le_bytes(*sig);
    t[1] = (n << 32) | 0x20000;
    t[2] = 0;
    t[2] = crate::image::crc(unsafe { core::slice::from_raw_parts(t.as_ptr().cast(), n) }) as usize;
}
