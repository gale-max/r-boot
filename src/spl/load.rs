//! SPL handoff checks for a preloaded ARM64 RBoot payload.
use crate::{Ready, Region};
#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    Layout,
    Header,
    Checksum,
    Dtb,
}
pub fn check_dtb(header: &[u8], capacity: usize) -> Result<(), LoadError> {
    if header.len() < 40 || header[..4] != [0xd0, 0x0d, 0xfe, 0xed] {
        return Err(LoadError::Dtb);
    }
    let word = |at: usize| u32::from_be_bytes(header[at..at + 4].try_into().unwrap()) as usize;
    let size = word(4);
    let inside = |off: usize, n: usize| off >= 40 && off <= size && n <= size - off;
    if size > capacity
        || word(20) < 17
        || word(24) > 17
        || word(8) % 4 != 0
        || word(16) % 8 != 0
        || !inside(word(8), word(36))
        || !inside(word(12), word(32))
        || !inside(word(16), 16)
        || word(36) < 4
    {
        return Err(LoadError::Dtb);
    }
    Ok(())
}
pub fn layout(
    ready: &Ready,
    src: Region,
    dst: Region,
    reserved: &[Region],
) -> Result<(), LoadError> {
    let limit = ready.bank.end().ok_or(LoadError::Layout)?;
    let overlap = |a: Region, b: Region| match (a.end(), b.end()) {
        (Some(x), Some(y)) => a.start < y && b.start < x,
        _ => true,
    };
    if src.bytes != dst.bytes
        || !dst.start.is_multiple_of(4)
        || overlap(src, dst)
        || [src, dst].iter().any(|&r| {
            r.start < ready.bank.start
                || r.end().is_none_or(|e| e > limit)
                || overlap(r, ready.tested)
                || reserved.iter().any(|&other| overlap(r, other))
        })
    {
        return Err(LoadError::Layout);
    }
    Ok(())
}
pub fn crc32(data: &[u8], kick: &mut impl FnMut()) -> u32 {
    let mut crc = !0u32;
    for chunk in data.chunks(4096) {
        kick();
        for v in chunk {
            // Force a new memory read even when the copy has been inlined.
            crc ^= unsafe { core::ptr::read_volatile(v) } as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1))
            }
        }
    }
    !crc
}
pub fn load(
    src: &[u8],
    dst: &mut [u8],
    expected: u32,
    mut kick: impl FnMut(),
) -> Result<(), LoadError> {
    if src.len() != dst.len()
        || src.len() < 28
        || src[..4] != 0x14000006u32.to_le_bytes()
        || &src[4..12] != b"RBOOT64!"
        || src[16..20] != 3u32.to_le_bytes()
    {
        return Err(LoadError::Header);
    }
    if crc32(src, &mut kick) != expected {
        return Err(LoadError::Checksum);
    }
    for (s, d) in src.chunks(4096).zip(dst.chunks_mut(4096)) {
        kick();
        d.copy_from_slice(s);
    }
    if crc32(dst, &mut kick) != expected {
        return Err(LoadError::Checksum);
    }
    Ok(())
}
