//! Byte-addressed MTD devices. policy and bounds are independent of CFI commands.
use crate::{dm::Model, fdt::Region, range, say, Res};
pub struct Ops {
    pub identify: fn(usize) -> Result<usize, &'static str>,
    pub read: fn(usize, usize, usize),
    pub write: fn(usize, usize, usize) -> Res,
    pub erase: fn(usize) -> Res,
    pub width: usize,
}
pub struct Device {
    pub reg: Region,
    pub ops: &'static Ops,
}
impl Device {
    fn writable(&self) -> bool {
        self.reg.base != crate::bsp::BOOT_FLASH
    }
    fn geometry(&self) -> Result<usize, &'static str> {
        let n = (self.ops.identify)(self.reg.base)?;
        if n == 0 || !self.reg.size.is_multiple_of(n) {
            return Err("MTD geometry");
        }
        Ok(n)
    }
}
pub fn info(dm: &mut Model) -> Res {
    let mut seq = 0;
    while let Some(device) = dm.mtd_index(seq)? {
        let unit = device.geometry()?;
        say!(
            "mtd{} {:08x} {} MiB CFI QRY erase={:x} {}",
            seq,
            device.reg.base,
            device.reg.size >> 20,
            unit,
            if device.writable() { "rw" } else { "ro" }
        );
        seq += 1;
    }
    if seq == 0 {
        return Err("flash missing");
    }
    Ok(())
}
pub fn erase(dm: &mut Model, p: usize) -> Res {
    let d = dm.mtd(p, 1)?;
    if !d.writable() {
        return Err("align or protected bank");
    }
    if p >= crate::persist::START {
        return Err("upgrade region");
    }
    let unit = d.geometry()?;
    if !(p - d.reg.base).is_multiple_of(unit) || !d.reg.contains(p, unit) {
        return Err("align erase block");
    }
    (d.ops.erase)(p)
}
pub fn transfer(dm: &mut Model, addr: usize, p: usize, n: usize, write: bool) -> Res {
    range(addr, n)?;
    if !write {
        dm.readable_flash(p, n)?;
        let mut pos = 0;
        while pos < n {
            let d = dm.mtd(p + pos, 1)?;
            let count = (d.reg.base + d.reg.size - p - pos).min(n - pos);
            (d.ops.read)(addr + pos, p + pos, count);
            pos += count;
        }
        return Ok(());
    }
    let d = dm.mtd(p, n)?;
    if p + n > crate::persist::START {
        return Err("upgrade region");
    }
    if !d.writable() || !(addr | p | n).is_multiple_of(d.ops.width) {
        return Err("bank1 word alignment");
    }
    (d.ops.write)(addr, p, n)
}
