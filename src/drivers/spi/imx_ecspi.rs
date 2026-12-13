//! ECSPI3. Stock QEMU lacks CS wiring, so its read-only profile streams
//! from a single READ. Managed mode requires a working CS boundary.
#[cfg(feature = "nor-managed")]
#[path = "nor.rs"]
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

#[cfg(feature = "nor-managed")]
impl Nor {
    // i.MX ECSPI right-aligns the first short FIFO word.
    fn xfer(&self, tx: &[u8], rx: &mut [u8]) -> Result<()> {
        let len = tx.len().max(rx.len());
        if !(1..=128).contains(&len) || (!tx.is_empty() && !rx.is_empty()) {
            return Err("spi transaction");
        }
        let mode = 0x11 | (((len * 8 - 1) as u32) << 20);
        self.write(8, mode);
        self.write(24, 0xc0);
        let words = len.div_ceil(4);
        for i in 0..words {
            let mut word = [0; 4];
            if !tx.is_empty() {
                let before = 4 * (words - i);
                let begin = len.saturating_sub(before);
                let end = len + 4 - before;
                word[4 - (end - begin)..].copy_from_slice(&tx[begin..end]);
            }
            self.write(4, u32::from_be_bytes(word));
        }
        self.write(8, mode | 4);
        for i in 0..words {
            let word = self.receive()?.to_be_bytes();
            if !rx.is_empty() {
                let before = 4 * (words - i);
                let begin = len.saturating_sub(before);
                let end = len + 4 - before;
                rx[begin..end].copy_from_slice(&word[4 - (end - begin)..]);
            }
        }
        for _ in 0..100000 {
            match self.read(24) & 0xc0 {
                0x80 => return Ok(()),
                0 => (),
                _ => return Err("spi overrun"),
            }
        }
        Err("spi completion timeout")
    }

    fn deselect(&self) -> Result<()> {
        self.write(8, 0);
        // Only the QTest build asks the host to pulse the missing CS line.
        // No payload or status travels over the bridge.
        #[cfg(feature = "qtest-cs")]
        unsafe {
            let ack = 0x948000 as *mut u32;
            core::ptr::write_volatile(ack, 0);
            super::say("\u{1e}");
            for _ in 0..50_000_000 {
                if core::ptr::read_volatile(ack) == 1 {
                    return Ok(());
                }
            }
            Err("spi cs timeout")
        }
        #[cfg(not(feature = "qtest-cs"))]
        Ok(())
    }
    fn command(&self, cmd: &[u8], tx: &[u8], rx: &mut [u8]) -> Result<()> {
        let result = (|| {
            self.xfer(cmd, &mut [])?;
            for part in tx.chunks(128) {
                self.xfer(part, &mut [])?
            }
            for part in rx.chunks_mut(128) {
                self.xfer(&[], part)?
            }
            Ok(())
        })();
        result.and(self.deselect())
    }
}
