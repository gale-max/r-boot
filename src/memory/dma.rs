use super::{Pages, DMA};
use crate::{arch::mmu, hw::sync};
// QEMU virt has an identity DMA aperture and no IOMMU in this BSP.
pub struct Buffer(Pages);
impl Buffer {
    pub fn new(bytes: usize) -> Result<Self, &'static str> {
        let pages = DMA.alloc(bytes)?;
        let (pa, attr) = mmu::translate(pages.addr)?;
        if pa != pages.addr || attr != 0x44 || pa + bytes > 1 << 32 {
            return Err("DMA mapping");
        }
        sync();
        Ok(Self(pages))
    }
    pub fn base(&self) -> usize {
        self.0.addr
    }
}
pub fn idle() -> bool {
    DMA.used() == 0
}
pub fn publish() {
    sync()
}
pub fn complete() {
    sync()
}
