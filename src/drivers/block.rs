//! Block uclass. A session owns its bounce buffer and controller workspace.
use crate::{memory::dma, range, say, Res};
pub type Open = fn(usize) -> Result<Disk, &'static str>;
pub struct Disk {
    pub base: usize,
    pub blocks: Option<u64>,
    pub state: usize,
    arena: Option<dma::Buffer>,
    sector: fn(&mut Disk, u32, bool) -> Res,
    stop: fn(usize) -> Res,
}
impl Disk {
    pub fn new(
        base: usize,
        size: usize,
        sector: fn(&mut Self, u32, bool) -> Res,
        stop: fn(usize) -> Res,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            base,
            blocks: None,
            state: 0,
            arena: Some(dma::Buffer::new(size)?),
            sector,
            stop,
        })
    }
    pub fn workspace(&self) -> usize {
        self.arena.as_ref().unwrap().base()
    }
    pub fn data(&self) -> usize {
        self.workspace()
    }
    pub fn info(&self) {
        match self.blocks {
            Some(n) => say!("{} blocks x 512 bytes", n),
            None => say!("512 byte sectors, capacity not reported"),
        }
    }
    pub fn read_sector(&mut self, lba: u64, dst: &mut [u8; 512]) -> Res {
        if lba >= self.blocks.unwrap_or(0) || lba > u32::MAX as u64 {
            return Err("disk bounds");
        }
        (self.sector)(self, lba as u32, false)?;
        unsafe { core::ptr::copy_nonoverlapping(self.data() as *const u8, dst.as_mut_ptr(), 512) }
        Ok(())
    }
    pub fn write_sector(&mut self, lba: u64, data: &[u8; 512]) -> Res {
        if lba >= self.blocks.unwrap_or(0) || lba > u32::MAX as u64 {
            return Err("disk bounds");
        }
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.data() as *mut u8, 512) }
        (self.sector)(self, lba as u32, true)
    }
    pub fn transfer(mut self, lba: u32, addr: usize, count: usize, write: bool) -> Res {
        let bytes = count.checked_mul(512).ok_or("block count")?;
        range(addr, bytes)?;
        if count == 0 || lba as u64 + count as u64 > self.blocks.unwrap_or(1 << 32).min(1 << 32) {
            return Err("block range");
        }
        for i in 0..count {
            let mem = (addr + i * 512) as *mut u8;
            let data = self.data() as *mut u8;
            if write {
                unsafe { core::ptr::copy_nonoverlapping(mem, data, 512) }
            }
            (self.sector)(&mut self, lba + i as u32, write)?;
            if !write {
                unsafe { core::ptr::copy_nonoverlapping(data, mem, 512) }
            }
        }
        self.close()
    }
    fn close(&mut self) -> Res {
        if let Some(arena) = self.arena.take() {
            if (self.stop)(self.base).is_err() {
                // A late DMA completion must never overwrite a future owner's memory.
                core::mem::forget(arena);
                return Err("controller busy, DMA quarantined");
            }
            dma::complete()
        }
        Ok(())
    }
}
impl Drop for Disk {
    fn drop(&mut self) {
        if self.close().is_err() {
            say!("DMA quarantined")
        }
    }
}
