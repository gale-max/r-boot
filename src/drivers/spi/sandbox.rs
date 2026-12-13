//! Volatile and virtio-backed SPI emulation.
use super::{Bus, Result, NAND, NOR, PAGE};
use crate::Res;
use alloc::{boxed::Box, collections::BTreeMap};
type Page = [u8; PAGE + 64];
use crate::drivers::{block::Disk, virtio_blk as io};
pub(super) fn check_disk(d: &mut Disk, nand: bool) -> Res {
    let mut head = [0; 512];
    d.read_sector(0, &mut head)?;
    let pages = if nand { NAND / PAGE } else { NOR / PAGE };
    if &head[..8] != b"RBSPI001" || head[8] != nand as u8 || d.blocks != Some(1 + pages as u64 * 5)
    {
        return Err("dedicated SPI disk required");
    }
    Ok(())
}
pub(super) struct Sim {
    disk: Option<usize>,
    nand: bool,
    pages: BTreeMap<usize, Box<Page>>,
    cache: Box<Page>,
    wel: bool,
}
impl Sim {
    pub(super) fn new(disk: Option<usize>, nand: bool) -> Self {
        Self {
            disk,
            nand,
            pages: BTreeMap::new(),
            cache: Box::new([255; PAGE + 64]),
            wel: false,
        }
    }
    fn backing(&self) -> Result<Option<Disk>> {
        let Some(base) = self.disk else {
            return Ok(None);
        };
        let mut d = io::open(base)?;
        check_disk(&mut d, self.nand)?;
        Ok(Some(d))
    }
    fn page(&mut self, i: usize) -> Res {
        self.cache.fill(255);
        if let Some(mut d) = self.backing()? {
            io::read(&mut d, 1 + 5 * i as u64, &mut self.cache[..])?;
            for x in self.cache.iter_mut() {
                *x = !*x
            }
        } else if let Some(p) = self.pages.get(&i) {
            self.cache.copy_from_slice(&**p)
        }
        Ok(())
    }
    fn persist(&mut self, i: usize, col: usize, src: &[u8]) -> Res {
        if let Some(mut d) = self.backing()? {
            let mut bytes = [0u8; 2560];
            let lba = 1 + i as u64 * 5;
            io::read(&mut d, lba, &mut bytes)?;
            for (x, y) in bytes[col..].iter_mut().zip(src) {
                *x |= !*y
            }
            io::write(&mut d, lba, &bytes)?;
            io::verify(&mut d, lba, &bytes)
        } else {
            if self.pages.len() >= 256 && !self.pages.contains_key(&i) {
                return Err("sandbox page limit");
            }
            let p = self
                .pages
                .entry(i)
                .or_insert_with(|| Box::new([255; PAGE + 64]));
            for (x, y) in p[col..].iter_mut().zip(src) {
                *x &= *y
            }
            Ok(())
        }
    }
}
impl Bus for Sim {
    fn xfer(&mut self, c: &[u8], tx: &[u8], rx: &mut [u8]) -> Res {
        let a = c[1..].iter().fold(0usize, |x, b| (x << 8) | *b as usize);
        match c[0] {
            0x9f => rx.copy_from_slice(if self.nand {
                &[0xef, 0xaa, 0x21]
            } else {
                &[0xef, 0x40, 0x17]
            }),
            6 => self.wel = true,
            5 | 15 => rx[0] = if self.wel { 2 } else { 0 },
            0x13 if self.nand => self.page(a)?,
            3 if self.nand => rx.copy_from_slice(&self.cache[a >> 8..(a >> 8) + rx.len()]),
            3 => {
                self.page(a / PAGE)?;
                rx.copy_from_slice(&self.cache[a % PAGE..a % PAGE + rx.len()])
            }
            2 if self.nand && self.wel => {
                self.cache.fill(255);
                self.cache[a..a + tx.len()].copy_from_slice(tx)
            }
            2 | 16 if self.wel => {
                if self.nand {
                    let data = *self.cache;
                    self.persist(a, 0, &data)?
                } else {
                    self.persist(a / PAGE, a % PAGE, tx)?
                }
                self.wel = false
            }
            0x20 | 0xd8 if self.wel => {
                let (first, n) = if self.nand { (a, 64) } else { (a / PAGE, 2) };
                if let Some(mut d) = self.backing()? {
                    let empty = [0; 2560];
                    for i in first..first + n {
                        io::write(&mut d, 1 + i as u64 * 5, &empty)?
                    }
                }
                self.pages.retain(|i, _| !(*i >= first && *i < first + n));
                self.wel = false
            }
            _ => return Err("spi transaction"),
        }
        Ok(())
    }
}
