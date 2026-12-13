//! Runtime SPI NOR and NAND operations shared by all bus adapters.
use super::{Bus, Result, BLOCK, NAND, NOR, PAGE};
use crate::{hw::ms, range, say, Res};
use alloc::boxed::Box;
pub(super) struct Chip {
    pub(super) bus: Box<dyn Bus>,
    pub(super) nand: bool,
}
fn cmd(op: u8, a: usize) -> [u8; 4] {
    [op, (a >> 16) as u8, (a >> 8) as u8, a as u8]
}
impl Chip {
    pub(super) fn probe(&mut self) -> Res {
        let mut id = [0; 3];
        let c: &[u8] = if self.nand { &[0x9f, 0] } else { &[0x9f] };
        self.bus.xfer(c, &[], &mut id)?;
        if id
            != if self.nand {
                [0xef, 0xaa, 0x21]
            } else {
                [0xef, 0x40, 0x17]
            }
        {
            return Err("spi jedec id");
        }
        say!(
            "{} jedec {:02x}{:02x}{:02x}",
            if self.nand { "spi-nand" } else { "spi-nor" },
            id[0],
            id[1],
            id[2]
        );
        Ok(())
    }
    fn ready(&mut self, mask: u8) -> Res {
        let until = ms() + 3000;
        let mut s = [0];
        loop {
            self.bus
                .xfer(if self.nand { &[15, 0xc0] } else { &[5] }, &[], &mut s)?;
            if s[0] & 1 == 0 {
                return if s[0] & mask == 0 {
                    Ok(())
                } else {
                    Err("flash status or ECC")
                };
            }
            if ms() > until {
                return Err("spi timeout");
            }
        }
    }
    fn read(&mut self, row: usize, col: usize, b: &mut [u8]) -> Res {
        if self.nand {
            self.bus.xfer(&cmd(0x13, row), &[], &mut [])?;
            self.ready(0x20)?;
            self.bus.xfer(&[3, (col >> 8) as u8, col as u8, 0], &[], b)
        } else {
            self.bus.xfer(&cmd(3, row * PAGE + col), &[], b)
        }
    }
    pub(super) fn bad(&mut self, a: usize) -> Result<bool> {
        let mut x = [255];
        self.read(a / BLOCK * 64, PAGE, &mut x)?;
        Ok(x[0] != 255)
    }
    pub(super) fn program(&mut self, row: usize, col: usize, b: &[u8]) -> Res {
        self.bus.xfer(&[6], &[], &mut [])?;
        if self.nand {
            self.bus
                .xfer(&[2, (col >> 8) as u8, col as u8], b, &mut [])?;
            self.bus.xfer(&cmd(16, row), &[], &mut [])?;
        } else {
            self.bus.xfer(&cmd(2, row * PAGE + col), b, &mut [])?
        }
        self.ready(if self.nand { 8 } else { 0 })
    }
    // Preserve both edges of an unaligned update. Verify the entire sector,
    // including untouched bytes, before starting the next erase.
    fn update(&mut self, a: usize, data: &[u8]) -> Res {
        const SECTOR: usize = 4096;
        let mut image = Box::new([0u8; SECTOR]);
        let mut check = [0; 256];
        let (mut erased, mut skipped, mut pages) = (0, 0, 0);
        let end = a + data.len();
        for base in (a / SECTOR * SECTOR..end).step_by(SECTOR) {
            for (i, dst) in image.chunks_mut(PAGE).enumerate() {
                self.read(base / PAGE + i, 0, dst)?;
            }
            let start = a.max(base);
            let stop = end.min(base + SECTOR);
            let old = &mut image[start - base..stop - base];
            let new = &data[start - a..stop - a];
            if old == new {
                skipped += 1;
                continue;
            }
            let erase = old.iter().zip(new).any(|(x, y)| x & y != *y);
            old.copy_from_slice(new);
            if erase {
                self.bus.xfer(&[6], &[], &mut [])?;
                self.bus.xfer(&cmd(0x20, base), &[], &mut [])?;
                self.ready(0)?;
                erased += 1;
            }
            for (i, page) in image.chunks_exact(256).enumerate() {
                let x = base + i * 256;
                self.read(x / PAGE, x % PAGE, &mut check)?;
                if check != page {
                    if check.iter().zip(page).any(|(x, y)| x & y != *y) {
                        return Err("flash erase verify");
                    }
                    self.program(x / PAGE, x % PAGE, page)?;
                    pages += 1;
                }
            }
            for (i, page) in image.chunks_exact(256).enumerate() {
                let x = base + i * 256;
                self.read(x / PAGE, x % PAGE, &mut check)?;
                if check != page {
                    return Err("flash verify");
                }
            }
        }
        say!(
            "update {} bytes erased={} pages={} skipped={}",
            data.len(),
            erased,
            pages,
            skipped
        );
        Ok(())
    }
    pub(super) fn io(&mut self, op: &str, mem: usize, a: usize, n: usize) -> Res {
        let erase = if self.nand { BLOCK } else { 4096 };
        let cap = if self.nand { NAND } else { NOR };
        if n == 0 || a > cap || n > cap - a {
            return Err("flash bounds");
        }
        if op == "erase" {
            if !(a | n).is_multiple_of(erase) {
                return Err("erase alignment");
            }
        } else {
            range(mem, n)?
        }
        if op == "update" {
            if self.nand {
                return Err("update requires nor");
            }
            return self.update(a, unsafe {
                core::slice::from_raw_parts(mem as *const u8, n)
            });
        }
        if self.nand {
            for b in (a / BLOCK)..=((a + n - 1) / BLOCK) {
                if self.bad(b * BLOCK)? {
                    return Err("nand bad block");
                }
            }
        }
        if op == "erase" {
            for x in (a..a + n).step_by(erase) {
                self.bus.xfer(&[6], &[], &mut [])?;
                self.bus.xfer(
                    &if self.nand {
                        cmd(0xd8, x / PAGE)
                    } else {
                        cmd(0x20, x)
                    },
                    &[],
                    &mut [],
                )?;
                self.ready(if self.nand { 4 } else { 0 })?
            }
        } else {
            let buf = unsafe { core::slice::from_raw_parts_mut(mem as *mut u8, n) };
            let step = if self.nand { PAGE } else { 256 };
            if self.nand && op == "write" && !(a | n).is_multiple_of(PAGE) {
                return Err("nand page alignment");
            }
            for pass in 0..if op == "write" { 2 } else { 1 } {
                let mut i = 0;
                let mut temp = [0u8; PAGE];
                while i < n {
                    let x = a + i;
                    let size = (n - i).min(step - x % step);
                    let data = &mut buf[i..i + size];
                    let t = &mut temp[..size];
                    if op == "read" {
                        self.read(x / PAGE, x % PAGE, data)?
                    } else if pass == 0 {
                        self.read(x / PAGE, x % PAGE, t)?;
                        if t.iter()
                            .zip(data.iter())
                            .any(|(v, w)| v & w != *w || self.nand && *v != 255)
                        {
                            return Err("erase first");
                        }
                    } else {
                        self.program(x / PAGE, x % PAGE, data)?;
                        self.read(x / PAGE, x % PAGE, t)?;
                        if t != data {
                            return Err("flash verify");
                        }
                    }
                    i += size
                }
            }
        }
        say!("{} {} bytes", op, n);
        Ok(())
    }
}
