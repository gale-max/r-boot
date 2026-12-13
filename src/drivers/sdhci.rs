//! SDHCI host. Handles register sequencing and PIO, independent of the card protocol.
use crate::{hw::*, say, Res};
pub fn init(b: usize) -> Res {
    w8(b + 47, 1);
    wait(|| r8(b + 47) == 0)?;
    w8(b + 41, 15);
    w16(b + 44, 0x101);
    wait(|| r16(b + 44) & 2 != 0)?;
    w16(b + 44, 0x105);
    w8(b + 46, 14);
    w(b + 52, !0);
    Ok(())
}
pub fn cmd(b: usize, n: u16, arg: u32, flags: u16) -> Result<u32, &'static str> {
    w(b + 48, !0);
    w(b + 8, arg);
    w16(b + 14, (n << 8) | flags);
    wait(|| r(b + 48) & 0x8001 != 0)?;
    if r(b + 48) & 0x8000 != 0 {
        say!("CMD{} {:x}", n, r(b + 48));
        return Err("SDHCI command");
    }
    Ok(r(b + 16))
}
fn read_fifo(b: usize, buf: usize) -> Res {
    wait(|| r(b + 36) & 2048 != 0)?;
    for i in 0..128 {
        w(buf + i * 4, r(b + 32))
    }
    Ok(())
}
pub fn transfer(b: usize, opcode: u16, arg: u32, buf: usize, write: bool) -> Res {
    w16(b + 4, 512);
    w16(b + 6, 1);
    w16(b + 12, if write { 0 } else { 16 });
    cmd(b, opcode, arg, 34)?;
    if write {
        wait(|| r(b + 36) & 1024 != 0)?;
        for i in 0..128 {
            w(b + 32, r(buf + i * 4))
        }
        wait(|| r(b + 48) & 0x8002 != 0)?;
        if r(b + 48) & 0x8000 != 0 {
            return Err("MMC transfer");
        }
        return Ok(());
    }
    read_fifo(b, buf)
}
