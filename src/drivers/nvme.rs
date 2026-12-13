use super::block::Disk;
use crate::{hw::*, memory::dma, say, Res};
struct Queue {
    arena: usize,
    bar: usize,
    id: usize,
    tail: usize,
}
impl Queue {
    fn submit(&mut self, op: u32, ns: u32, ptr: usize, cdw10: u32, cdw11: u32) -> Res {
        let idx = self.tail % 8;
        let phase = (self.tail / 8 + 1) & 1;
        let sq = self.arena + self.id * 8192 + idx * 64;
        let cq = self.arena + self.id * 8192 + 4096 + idx * 16;
        unsafe { core::ptr::write_bytes(sq as *mut u8, 0, 64) }
        w(sq, op | ((self.tail as u32) << 16));
        w(sq + 4, ns);
        w64(sq + 24, ptr as u64);
        w(sq + 40, cdw10);
        w(sq + 44, cdw11);
        let bell = self.bar + 4096 + 8 * self.id;
        self.tail += 1;
        dma::publish();
        w(bell, (self.tail % 8) as u32);
        wait(|| (r(cq + 12) >> 16) & 1 == phase as u32)?;
        dma::complete();
        let status = r(cq + 12) >> 17;
        w(bell + 4, (self.tail % 8) as u32);
        if status != 0 {
            say!("NVMe op {:x} status {:x}", op, status);
            return Err("NVMe completion");
        }
        Ok(())
    }
}
pub fn open(b: usize) -> Result<Disk, &'static str> {
    if r(b + 4) & 15 != 0 {
        return Err("doorbell stride");
    }
    w(b + 20, 0);
    wait(|| r(b + 28) & 1 == 0)?;
    let mut d = Disk::new(b, 0x5000, sector, stop)?;
    let a = d.workspace() + 4096;
    let buf = d.data();
    w(b + 36, 0x70007);
    w64(b + 40, a as u64);
    w64(b + 48, (a + 4096) as u64);
    w(b + 20, 0x460001);
    wait(|| r(b + 28) & 1 == 1)?;
    let mut admin = Queue {
        arena: a,
        bar: b,
        id: 0,
        tail: 0,
    };
    admin.submit(6, 1, buf, 0, 0)?;
    let fmt = (r8(buf + 26) & 15) as usize;
    d.blocks = Some(r64(buf));
    say!("NVMe ns1 blocks {}", r64(buf));
    if r8(buf + 130 + 4 * fmt) != 9 {
        return Err("expected 512B LBA");
    }
    admin.submit(5, 0, a + 12288, 0x70001, 1)?;
    admin.submit(1, 0, a + 8192, 0x70001, 0x10001)?;
    Ok(d)
}
fn sector(d: &mut Disk, lba: u32, write: bool) -> Res {
    let mut q = Queue {
        bar: d.base,
        arena: d.workspace() + 4096,
        id: 1,
        tail: d.state,
    };
    q.submit(if write { 1 } else { 2 }, 1, d.data(), lba, 0)?;
    d.state = q.tail;
    Ok(())
}
fn stop(b: usize) -> Res {
    w(b + 20, 0);
    wait(|| r(b + 28) & 1 == 0)
}
