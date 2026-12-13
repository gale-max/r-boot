//! Two page pools. Ownership of a run is released on Drop, never by address.
use crate::{bsp, say, Res};
use core::sync::atomic::{AtomicU64, Ordering::*};
pub mod dma;
pub mod heap;
pub mod lmb;
pub const PAGE: usize = 4096;
const WORDS: usize = 8;
pub struct Pool {
    base: usize,
    bits: [AtomicU64; WORDS],
}
pub static HEAP: Pool = Pool::new(bsp::HEAP);
static DMA: Pool = Pool::new(bsp::DMA);
pub struct Pages {
    owner: &'static Pool,
    index: usize,
    mask: u64,
    addr: usize,
    len: usize,
}
impl Pool {
    const fn new(base: usize) -> Self {
        Self {
            base,
            bits: [const { AtomicU64::new(0) }; WORDS],
        }
    }
    pub fn alloc(&'static self, len: usize) -> Result<Pages, &'static str> {
        let pages = len.div_ceil(PAGE);
        if !(1..=64).contains(&pages) {
            return Err("allocation size");
        }
        let bits = u64::MAX >> (64 - pages);
        for (index, word) in self.bits.iter().enumerate() {
            for first in 0..=64 - pages {
                let mask = bits << first;
                if word
                    .fetch_update(AcqRel, Acquire, |v| (v & mask == 0).then_some(v | mask))
                    .is_ok()
                {
                    let addr = self.base + (index * 64 + first) * PAGE;
                    unsafe { core::ptr::write_bytes(addr as *mut u8, 0, pages * PAGE) }
                    return Ok(Pages {
                        owner: self,
                        index,
                        mask,
                        addr,
                        len,
                    });
                }
            }
        }
        Err("pool exhausted")
    }
    fn used(&self) -> u32 {
        self.bits.iter().map(|w| w.load(Acquire).count_ones()).sum()
    }
}
impl Pages {
    pub fn slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.addr as *mut u8, self.len) }
    }
}
impl Drop for Pages {
    fn drop(&mut self) {
        self.owner.bits[self.index].fetch_and(!self.mask, Release);
    }
}
pub fn info() {
    heap::info();
    say!(
        "RAM {:#x}..{:#x} load {:#x}",
        bsp::DT,
        bsp::memory_end(),
        bsp::LOAD
    );
    say!(
        "heap pages {}/512 DMA pages {}/512",
        HEAP.used(),
        DMA.used()
    );
}
pub fn test() -> Res {
    heap::test()?;
    let a = HEAP.alloc(1)?;
    let mut b = HEAP.alloc(2 * PAGE)?;
    b.slice().fill(0x5a);
    let ptr = a.addr;
    drop(a);
    let c = HEAP.alloc(PAGE)?;
    if ptr != c.addr
        || b.slice().iter().any(|&v| v != 0x5a)
        || HEAP.alloc(0).is_ok()
        || HEAP.alloc(64 * PAGE + 1).is_ok()
    {
        return Err("page reuse");
    }
    let mut full = [const { None }; WORDS];
    for slot in &mut full {
        *slot = Some(dma::Buffer::new(PAGE * 64)?)
    }
    if dma::Buffer::new(1).is_ok() {
        return Err("DMA overcommit");
    }
    drop(full);
    if DMA.used() != 0 {
        return Err("DMA leak");
    }
    say!("allocator reuse and exhaustion OK");
    Ok(())
}
