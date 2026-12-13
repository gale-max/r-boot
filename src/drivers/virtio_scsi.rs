//! Modern VirtIO MMIO transport for a single SCSI request queue.
use super::block::Disk;
use crate::{hw::*, memory::dma, say, Res};
pub(super) fn desc(table: usize, i: usize, p: usize, n: u32, flags: u16) {
    let a = table + i * 16;
    w64(a, p as u64);
    w(a + 8, n);
    w16(a + 12, flags);
    w16(a + 14, (i + 1) as u16)
}
pub fn open(b: usize, sector: fn(&mut Disk, u32, bool) -> Res) -> Result<Disk, &'static str> {
    queue(b, sector, 2, 0x5000)
}
pub(super) fn queue(
    b: usize,
    sector: fn(&mut Disk, u32, bool) -> Res,
    index: u32,
    size: usize,
) -> Result<Disk, &'static str> {
    if r(b + 4) != 2 {
        return Err("need modern virtio");
    }
    w(b + 112, 0);
    wait(|| r(b + 112) == 0)?;
    let d = Disk::new(b, size, sector, stop)?;
    let a = d.workspace() + 4096;
    w(b + 112, 3);
    w(b + 36, 0);
    w(b + 32, 0);
    w(b + 36, 1);
    w(b + 32, 1);
    w(b + 112, 11);
    if r(b + 112) & 8 == 0 {
        return Err("features");
    }
    w(b + 48, index);
    if r(b + 52) < 8 {
        return Err("virtio queue too small");
    }
    w(b + 56, 8);
    for (off, p) in [(128, a), (144, a + 4096), (160, a + 8192)] {
        w(b + off, p as u32);
        w(b + off + 4, 0)
    }
    w(b + 68, 1);
    w(b + 112, 15);
    Ok(d)
}
fn stop(b: usize) -> Res {
    w(b + 112, 0);
    wait(|| r(b + 112) == 0)
}
pub fn submit(d: &mut Disk, cdb: &[u8; 10], write: bool, len: u32) -> Res {
    let b = d.base;
    let a = d.workspace() + 4096;
    let buf = d.data();
    let req = a + 12288;
    let resp = req + 256;
    w8(req, 1);
    w8(req + 2, 0x40);
    for (i, v) in cdb.iter().enumerate() {
        w8(req + 19 + i, *v)
    }
    desc(a, 0, req, 51, 1);
    if write {
        desc(a, 1, buf, len, 1);
        desc(a, 2, resp, 108, 2);
    } else {
        desc(a, 1, resp, 108, 3);
        desc(a, 2, buf, len, 2);
    }
    // A new target may report UNIT ATTENTION on its first command.
    for _ in 1..=3 {
        d.state += 1;
        let num = d.state as u16;
        dma::publish();
        w16(a + 4098, num);
        sync();
        w(b + 80, 2);
        wait(|| r16(a + 8194) == num)?;
        dma::complete();
        if r16(resp + 10) == 0 && r(resp + 4) == 0 {
            return Ok(());
        }
        if r8(resp + 14) & 15 != 6 {
            say!("SCSI status {:x} sense {:x}", r16(resp + 10), r8(resp + 14));
            break;
        }
    }
    Err("SCSI command")
}
