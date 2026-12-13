//! Page runs for large allocations, single-page slabs for 16..2048 byte objects.
//! Metadata lives outside the managed region. Only free slots contain links.
use super::PAGE;
use crate::{bsp::DYNAMIC, say, Res};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
const COUNT: usize = 1024;
#[derive(Clone, Copy, Default)]
struct Page {
    size: u16,
    used: u16,
    head: u16,
}
struct Heap {
    pages: [Page; COUNT],
    peak: usize,
    live: usize,
}
struct Global {
    busy: AtomicBool,
    heap: UnsafeCell<Heap>,
}
unsafe impl Sync for Global {}
#[global_allocator]
static GLOBAL: Global = Global {
    busy: AtomicBool::new(false),
    heap: UnsafeCell::new(Heap {
        pages: [Page {
            size: 0,
            used: 0,
            head: 0,
        }; COUNT],
        live: 0,
        peak: 0,
    }),
};
impl Global {
    fn with<R>(&self, f: impl FnOnce(&mut Heap) -> R) -> R {
        while self.busy.swap(true, Ordering::Acquire) {
            core::hint::spin_loop()
        }
        let r = f(unsafe { &mut *self.heap.get() });
        self.busy.store(false, Ordering::Release);
        r
    }
}
impl Heap {
    fn run(&self, count: usize, align: usize) -> Option<usize> {
        let mut free = 0;
        for (i, p) in self.pages.iter().enumerate() {
            if p.size != 0 {
                free = 0;
                continue;
            }
            if free == 0 && !(DYNAMIC + i * PAGE).is_multiple_of(align) {
                continue;
            }
            free += 1;
            if free == count {
                return Some(i + 1 - count);
            }
        }
        None
    }
    fn allocate(&mut self, layout: Layout) -> Option<usize> {
        let unit = layout.size().max(layout.align()).max(16);
        let addr = if unit <= 2048 {
            let size = unit.next_power_of_two();
            let index = match self
                .pages
                .iter()
                .position(|p| p.size as usize == size && p.head < PAGE as u16)
            {
                Some(i) => i,
                None => {
                    let i = self.run(1, PAGE)?;
                    let start = DYNAMIC + i * PAGE;
                    for offset in (0..PAGE).step_by(size) {
                        unsafe { ptr::write((start + offset) as *mut u16, (offset + size) as u16) }
                    }
                    self.pages[i] = Page {
                        size: size as u16,
                        used: 0,
                        head: 0,
                    };
                    i
                }
            };
            let slab = &mut self.pages[index];
            let addr = DYNAMIC + index * PAGE + slab.head as usize;
            slab.head = unsafe { ptr::read(addr as *const u16) };
            slab.used += 1;
            addr
        } else {
            let n = layout.size().div_ceil(PAGE).max(1);
            let i = self.run(n, layout.align())?;
            self.pages[i..i + n].fill(Page {
                size: PAGE as u16,
                used: 1,
                head: 0,
            });
            DYNAMIC + i * PAGE
        };
        self.live += layout.size();
        self.peak = self.peak.max(self.live);
        Some(addr)
    }
    fn free(&mut self, addr: usize, layout: Layout) {
        let i = (addr - DYNAMIC) / PAGE;
        let page = &mut self.pages[i];
        if page.size == PAGE as u16 {
            self.pages[i..i + layout.size().div_ceil(PAGE).max(1)].fill(Page::default())
        } else {
            unsafe { ptr::write(addr as *mut u16, page.head) }
            page.head = (addr % PAGE) as u16;
            page.used -= 1;
            if page.used == 0 {
                *page = Page::default()
            }
        }
        self.live -= layout.size()
    }
}
unsafe impl GlobalAlloc for Global {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        self.with(|h| h.allocate(l).unwrap_or(0) as *mut u8)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        self.with(|h| h.free(p as usize, l))
    }
}
pub fn info() {
    let (live, peak, n) = GLOBAL.with(|h| {
        (
            h.live,
            h.peak,
            h.pages
                .iter()
                .filter(|p| p.size > 0 && p.size < PAGE as u16)
                .count(),
        )
    });
    say!("dynamic live={} peak={} slab_pages={}", live, peak, n)
}
pub fn test() -> Res {
    use alloc::vec::Vec;
    let before = GLOBAL.with(|h| h.live);
    {
        // Cross slab boundaries, release alternate slots, then force page reuse.
        for power in 4..=11 {
            let unit = 1usize << power;
            let mut items = Vec::new();
            for id in 0..=(PAGE / unit) {
                items.push(alloc::vec![id as u8;unit])
            }
            for i in (0..items.len()).step_by(2) {
                items[i] = Vec::new()
            }
            for (id, item) in items.iter().enumerate() {
                if !item.is_empty() && item[unit - 1] != id as u8 {
                    return Err("slab class");
                }
            }
        }
        let mut objects = Vec::new();
        for i in 0..320 {
            objects.push(alloc::vec![i as u8;23])
        }
        for (i, o) in objects.iter().enumerate() {
            if o[22] != i as u8 {
                return Err("slab data");
            }
        }
        let first = objects.swap_remove(1);
        let p = first.as_ptr();
        drop(first);
        let reused = alloc::vec![51u8;23];
        if reused.as_ptr() != p {
            return Err("slab reuse");
        }
        let mut large = alloc::vec![0x55u8;300000];
        large.resize(520000, 42);
        if large[299999] != 0x55 || large[519999] != 42 {
            return Err("realloc");
        }
        let aligned = Layout::from_size_align(12289, 65536).unwrap();
        unsafe {
            let p = GLOBAL.alloc(aligned);
            if p.is_null() || !(p as usize).is_multiple_of(65536) {
                return Err("alignment");
            }
            GLOBAL.dealloc(p, aligned)
        }
    }
    let full = Layout::from_size_align(COUNT * PAGE, PAGE).unwrap();
    unsafe {
        let p = GLOBAL.alloc(full);
        if p.is_null() {
            return Err("heap coalescing");
        }
        let extra = GLOBAL.alloc(Layout::new::<usize>());
        GLOBAL.dealloc(p, full);
        if !extra.is_null() {
            return Err("heap overcommit");
        }
    }
    if GLOBAL.with(|h| h.live) != before {
        return Err("heap leak");
    }
    say!("slab reuse, alignment and realloc OK");
    Ok(())
}
