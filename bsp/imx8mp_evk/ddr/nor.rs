//! ECSPI3. Stock QEMU lacks CS wiring, so its read-only profile streams
//! from a single READ. Managed mode requires a working CS boundary.
#[cfg(feature = "nor-managed")]
#[path = "ecspi_flash.rs"]
mod flash;
use super::media::{Media, Result};
use core::ptr::{read_volatile, write_volatile};
pub struct Nor {
    base: usize,
    cursor: Option<u32>,
    size: u64,
}
impl Nor {
    pub fn open(base: usize) -> Result<Self> {
        if base != 0x30840000 {
            return Err("spi controller");
        }
        let mut dev = Self {
            base,
            cursor: None,
            size: 0,
        };
        dev.write(8, 0);
        dev.write(8, 0x11);
        #[cfg(feature = "nor-managed")]
        {
            dev.probe()?;
        }
        #[cfg(not(feature = "nor-managed"))]
        {
            // Consume all six ID bytes before starting the continuous READ.
            let mut id = [0; 4];
            dev.burst(0x9f000000, &mut id)?;
            dev.write(8, 0x11 | (23 << 20));
            dev.write(4, 0);
            dev.write(8, 0x15 | (23 << 20));
            dev.receive()?;
            dev.size = match id[1..] {
                [0xef, 0x40, 0x17] => {
                    super::say("spi nor w25q64 jedec=ef4017\n");
                    8 << 20
                }
                [0xef, 0x40, 0x19] => {
                    super::say("spi nor w25q256 jedec=ef4019\n");
                    32 << 20
                }
                _ => return Err("spi jedec"),
            };
        }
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
            chunk.copy_from_slice(&self.receive()?.to_be_bytes());
        }
        Ok(())
    }
    fn receive(&self) -> Result<u32> {
        let mut limit = 100000;
        while self.read(24) & 8 == 0 {
            limit -= 1;
            if limit == 0 {
                return Err("spi timeout");
            }
        }
        Ok(self.read(0))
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
        if cfg!(feature = "nor-managed") {
            self.size
        } else {
            self.size.min(1 << 24)
        }
    }
    fn sector(&mut self, lba: u32, out: &mut [u8]) -> Result<()> {
        if out.len() != 512 || u64::from(lba) * 512 >= self.capacity() {
            return Err("spi range");
        }
        #[cfg(feature = "nor-managed")]
        if self.cursor != Some(lba) {
            self.finish_read()?;
            self.begin_read(lba * 512)?;
            self.cursor = Some(lba);
        }
        #[cfg(not(feature = "nor-managed"))]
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
