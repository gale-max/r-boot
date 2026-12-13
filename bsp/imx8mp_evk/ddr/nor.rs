//! QEMU imx.spi + W25Q64. Single READ stream with CS held across FIFO bursts.
use super::media::{Media, Result};
use core::ptr::{read_volatile, write_volatile};
pub struct Nor {
    base: usize,
    cursor: Option<u32>,
}
impl Nor {
    pub fn open(base: usize) -> Result<Self> {
        if base != 0x30840000 {
            return Err("spi controller");
        }
        let dev = Self { base, cursor: None };
        dev.write(8, 0);
        dev.write(8, 0x11);
        Ok(dev)
    }
    fn write(&self, reg: usize, value: u32) {
        unsafe { write_volatile((self.base + reg) as *mut u32, value) }
    }
    fn read(&self, reg: usize) -> u32 {
        unsafe { read_volatile((self.base + reg) as *const u32) }
    }
    fn burst(&self, word: u32, out: &mut [u8]) -> Result<()> {
        let mode = 0x11 | (((out.len() * 8 - 1) as u32) << 20);
        self.write(8, mode);
        for _ in out.chunks_exact(4) {
            self.write(4, word)
        }
        self.write(8, mode | 4);
        for chunk in out.chunks_exact_mut(4) {
            let mut limit = 100000;
            while self.read(24) & 8 == 0 {
                limit -= 1;
                if limit == 0 {
                    return Err("spi timeout");
                }
            }
            chunk.copy_from_slice(&self.read(0).to_be_bytes());
        }
        Ok(())
    }
    fn next(&mut self, out: &mut [u8]) -> Result<()> {
        for chunk in out.chunks_exact_mut(128) {
            self.burst(0, chunk)?
        }
        self.cursor = Some(self.cursor.unwrap() + 1);
        Ok(())
    }
}
impl Media for Nor {
    fn capacity(&self) -> u64 {
        8 << 20
    }
    fn sector(&mut self, lba: u32, out: &mut [u8]) -> Result<()> {
        if out.len() != 512 || lba >= 16384 {
            return Err("spi range");
        }
        if self.cursor.is_none() {
            self.burst(0x03000000 | (lba * 512), &mut [0; 4])?;
            self.cursor = Some(lba)
        }
        if self.cursor.unwrap() > lba {
            return Err("spi backwards");
        }
        while self.cursor.unwrap() < lba {
            self.next(out)?
        }
        self.next(out)
    }
}
