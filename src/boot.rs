use crate::{hw::*, range, Res};
pub fn linux(
    dm: &mut crate::dm::Model,
    p: usize,
    ramdisk: Option<&str>,
    args: Option<&str>,
) -> Res {
    let pair = ramdisk
        .filter(|v| *v != "-")
        .map(|arg| {
            let (a, b) = arg.split_once(':').ok_or("initrd addr:size")?;
            Ok((crate::num(a)?, crate::num(b)?))
        })
        .transpose()?;
    launch(dm, p, pair, args)
}
pub fn launch(
    dm: &mut crate::dm::Model,
    p: usize,
    ramdisk: Option<(usize, usize)>,
    args: Option<&str>,
) -> Res {
    if crate::enforce_boot() {
        return Err("secure boot requires signed FIT");
    }
    verified(dm, p, ramdisk, args)
}
pub fn verified(
    dm: &mut crate::dm::Model,
    p: usize,
    ramdisk: Option<(usize, usize)>,
    args: Option<&str>,
) -> Res {
    range(p, 64)?;
    if p & 7 != 0 || r(p + 56) != 0x644d5241 {
        return Err("Image or DTB");
    }
    let size = r64(p + 16) as usize;
    if size < 64 || p.wrapping_sub(r64(p + 8) as usize) & 0x1fffff != 0 {
        return Err("Image size or placement");
    }
    range(p, size)?;
    if let Some((d, n)) = ramdisk {
        range(d, n)?;
        if n == 0 || d < p + size && p < d + n {
            return Err("initrd overlaps kernel");
        }
    }
    let dt = crate::dtree::handoff(ramdisk, args)?;
    dm.quiesce()?;
    crate::arch::cache::enter_linux(p, dt)
}
