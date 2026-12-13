//! QEMU virt: two interleaved x16 CFI NOR chips on a 32-bit bank.
use crate::{hw::*, Res};
pub static OPS: super::mtd::Ops = super::mtd::Ops {
    identify,
    erase,
    write,
    read,
    width: 4,
};
fn identify(base: usize) -> Result<usize, &'static str> {
    w(base + 0x154, 0x00980098);
    let query = |i: usize| r8(base + 4 * i);
    let sig = [query(0x10), query(0x11), query(0x12)];
    let regions = query(0x2c);
    let units = u16::from_le_bytes([query(0x2f), query(0x30)]) as usize;
    w(base, 0x00ff00ff);
    if sig != *b"QRY" || regions != 1 {
        return Err("CFI query");
    }
    Ok(units * 256 * 2)
}
fn read(addr: usize, p: usize, n: usize) {
    for i in 0..n {
        w8(addr + i, r8(p + i))
    }
}
fn complete(p: usize) -> Res {
    let done = wait(|| r(p) & 0x80 != 0);
    let status = r(p);
    w(p, 0x00ff00ff);
    done?;
    if status & 0x3a != 0 {
        return Err("CFI status");
    }
    Ok(())
}
fn erase(p: usize) -> Res {
    w(p, 0x00200020);
    w(p, 0x00d000d0);
    complete(p)?;
    if r(p) != !0 {
        return Err("CFI erase verify");
    }
    Ok(())
}
fn write(addr: usize, p: usize, n: usize) -> Res {
    for i in (0..n).step_by(4) {
        let v = r(addr + i);
        w(p + i, 0x00400040);
        w(p + i, v);
        complete(p + i)?;
        if r(p + i) != v {
            return Err("CFI verify");
        }
    }
    Ok(())
}
