//! VirtIO block, modern MMIO, one request in flight. No write-cache feature.
use super::{
    block::Disk,
    virtio_scsi::{desc, queue},
};
use crate::{hw::*, memory::dma, Res};
const CHUNK: usize = 65536;
pub fn open(b: usize) -> Result<Disk, &'static str> {
    let mut disk = queue(b, sector, 0, CHUNK + 0x5000)?;
    disk.blocks = Some(r(b + 256) as u64 | ((r(b + 260) as u64) << 32));
    Ok(disk)
}
fn submit(d: &mut Disk, lba: u64, write: bool, n: usize) -> Res {
    if !n.is_multiple_of(512) || n > CHUNK || lba + n as u64 / 512 > d.blocks.unwrap_or(0) {
        return Err("virtio bounds");
    }
    let a = d.workspace() + 4096;
    let req = a + 12288;
    w(req, u32::from(write));
    w(req + 4, 0);
    w64(req + 8, lba);
    w8(req + 16, 255);
    desc(a, 0, req, 16, 1);
    desc(
        a,
        1,
        d.data() + (if n == 512 { 0 } else { 0x5000 }),
        n as u32,
        if write { 1 } else { 3 },
    );
    desc(a, 2, req + 16, 1, 2);
    d.state += 1;
    let num = d.state as u16;
    dma::publish();
    w16(a + 4098, num);
    sync();
    w(d.base + 80, 0);
    wait(|| r16(a + 8194) == num)?;
    dma::complete();
    if r8(req + 16) != 0 {
        return Err("virtio block IO");
    }
    Ok(())
}
fn sector(d: &mut Disk, lba: u32, write: bool) -> Res {
    submit(d, lba as u64, write, 512)
}
fn buffer(d: &Disk, n: usize) -> *mut u8 {
    (d.data() + if n == 512 { 0 } else { 0x5000 }) as *mut u8
}
pub fn read(d: &mut Disk, lba: u64, data: &mut [u8]) -> Res {
    for (i, c) in data.chunks_mut(CHUNK).enumerate() {
        let n = c.len().next_multiple_of(512);
        submit(d, lba + i as u64 * 128, false, n)?;
        unsafe { core::ptr::copy_nonoverlapping(buffer(d, n), c.as_mut_ptr(), c.len()) }
    }
    Ok(())
}
pub fn write(d: &mut Disk, lba: u64, data: &[u8]) -> Res {
    for (i, c) in data.chunks(CHUNK).enumerate() {
        let n = c.len().next_multiple_of(512);
        let p = buffer(d, n);
        unsafe {
            core::ptr::copy_nonoverlapping(c.as_ptr(), p, c.len());
            core::ptr::write_bytes(p.add(c.len()), 0, n - c.len())
        }
        submit(d, lba + i as u64 * 128, true, n)?;
    }
    Ok(())
}
pub fn verify(d: &mut Disk, lba: u64, data: &[u8]) -> Res {
    for (i, c) in data.chunks(CHUNK).enumerate() {
        let n = c.len().next_multiple_of(512);
        submit(d, lba + i as u64 * 128, false, n)?;
        if unsafe { core::slice::from_raw_parts(buffer(d, n), c.len()) } != c {
            return Err("disk readback");
        }
    }
    Ok(())
}
