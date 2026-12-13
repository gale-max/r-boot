//! Logical memory blocks for the single-core monitor. Half-open ranges only.
use crate::{
    bsp,
    fdt::{cell, number},
    say, Res,
};
use core::cell::UnsafeCell;
#[derive(Clone, Copy)]
enum Owner {
    Firmware,
    Fdt,
    Manual,
}
#[derive(Clone, Copy)]
struct Span {
    owner: Owner,
    start: usize,
    end: usize,
    tag: &'static str,
    nomap: bool,
}
const EMPTY: Span = Span {
    owner: Owner::Fdt,
    start: 0,
    end: 0,
    tag: "",
    nomap: false,
};
const MAX: usize = 96;
struct Map {
    regions: [Span; MAX],
}
struct Global(UnsafeCell<Map>);
// Only boot initialization and the synchronous command loop enter this module.
// No interrupts, secondary CPUs or reentrant callbacks access this map.
unsafe impl Sync for Global {}
static LMB: Global = Global(UnsafeCell::new(Map {
    regions: [EMPTY; MAX],
}));
fn map() -> &'static Map {
    unsafe { &*LMB.0.get() }
}
impl Map {
    fn add(
        &mut self,
        start: usize,
        len: usize,
        tag: &'static str,
        nomap: bool,
        owner: Owner,
    ) -> Res {
        let end = start.checked_add(len).ok_or("reservation overflow")?;
        if len == 0 {
            return Err("zero reservation");
        }
        if end <= bsp::DT || start >= bsp::memory_end() {
            return Ok(());
        }
        if !matches!(owner, Owner::Firmware) && start < bsp::LOAD {
            return Err("reservation conflicts with firmware");
        }
        let (start, end) = if nomap {
            (
                start & !4095,
                end.min(bsp::memory_end()).next_multiple_of(4096),
            )
        } else {
            (start, end)
        };
        let slot = self
            .regions
            .iter_mut()
            .find(|s| s.end == 0)
            .ok_or("LMB full")?;
        *slot = Span {
            owner,
            start,
            end,
            tag,
            nomap,
        };
        Ok(())
    }
    fn find(&self, size: usize, align: usize, lo: usize, hi: usize) -> Result<usize, &'static str> {
        if size == 0 || !align.is_power_of_two() {
            return Err("LMB size or alignment");
        }
        let mut top = hi.min(bsp::memory_end());
        while let Some(base) = top.checked_sub(size) {
            let p = base & !(align - 1);
            if p < lo.max(bsp::LOAD) {
                break;
            }
            if let Some(s) = self
                .regions
                .iter()
                .find(|s| p < s.end && s.start < p + size)
            {
                top = s.start
            } else {
                return Ok(p);
            }
        }
        Err("no free LMB range")
    }
}
pub fn init() -> Res {
    let mut m = Map {
        regions: [EMPTY; MAX],
    };
    m.add(
        bsp::DT,
        bsp::LOAD - bsp::DT,
        "firmware",
        false,
        Owner::Firmware,
    )?;
    let blob = bsp::blob();
    let mut at = cell(blob, 16)?;
    let stop = cell(blob, 8)?;
    if at < 40 || !at.is_multiple_of(8) {
        return Err("FDT reservation offset");
    }
    loop {
        if at + 16 > stop {
            return Err("FDT reservation terminator");
        }
        let p = number(&blob[at..], 2)?;
        let len = number(&blob[at + 8..], 2)?;
        if p == 0 && len == 0 {
            break;
        }
        m.add(p, len, "memreserve", false, Owner::Fdt)?;
        at += 16;
    }
    // Fixed reg entries have priority over size-based requests.
    for dynamic in [false, true] {
        let mut reserved = false;
        bsp::fdt()?.walk(|n| {
            if n.depth == 1 {
                reserved = n.enabled && n.name == "reserved-memory";
                if reserved && n.prop("ranges").is_some_and(|r| !r.is_empty()) {
                    return Err("reserved-memory ranges");
                }
            }
            if !reserved || !n.enabled || n.depth != 2 {
                return Ok(());
            }
            if !(1..=2).contains(&n.ac) || !(1..=2).contains(&n.sc) {
                return Err("reserved cells");
            }
            let step = (n.ac + n.sc) * 4;
            let nomap = n.prop("no-map").is_some();
            if let Some(reg) = n.prop("reg") {
                if dynamic {
                    return Ok(());
                }
                if reg.is_empty() || !reg.len().is_multiple_of(step) {
                    return Err("reserved reg");
                }
                for i in 0..reg.len() / step {
                    let r = n.reg(i)?;
                    m.add(r.base, r.size, n.name, nomap, Owner::Fdt)?
                }
            } else if dynamic {
                let len = number(n.prop("size").ok_or("reserved size")?, n.sc)?;
                let align = n
                    .prop("alignment")
                    .map(|b| number(b, n.sc))
                    .transpose()?
                    .unwrap_or(4096);
                let base = if let Some(ranges) = n.prop("alloc-ranges") {
                    if !ranges.len().is_multiple_of(step) {
                        return Err("alloc-ranges");
                    }
                    let mut selected = None;
                    for pair in ranges.chunks_exact(step) {
                        let start = number(pair, n.ac)?;
                        let size = number(&pair[4 * n.ac..], n.sc)?;
                        if let Ok(p) = m.find(
                            len,
                            align,
                            start,
                            start.checked_add(size).ok_or("alloc range overflow")?,
                        ) {
                            selected = Some(p);
                            break;
                        }
                    }
                    selected.ok_or("dynamic reservation failed")?
                } else {
                    m.find(len, align, bsp::LOAD, bsp::memory_end())?
                };
                m.add(base, len, n.name, nomap, Owner::Fdt)?;
            }
            Ok(())
        })?;
    }
    unsafe { *LMB.0.get() = m };
    Ok(())
}
pub fn excluded(p: usize, n: usize) -> bool {
    let Some(end) = p.checked_add(n) else {
        return true;
    };
    map().regions.iter().any(|s| s.end > p && s.start < end)
}
pub fn nomap(p: usize, n: usize) -> bool {
    map()
        .regions
        .iter()
        .any(|s| s.nomap && s.end > p && s.start < p.saturating_add(n))
}
pub fn find(size: usize, align: usize, lo: usize, hi: usize) -> Result<usize, &'static str> {
    map().find(size, align, lo, hi)
}
fn reserve(p: usize, n: usize) -> Res {
    crate::range(p, n)?;
    unsafe { (&mut *LMB.0.get()).add(p, n, "manual", false, Owner::Manual) }
}
pub fn command(mut args: core::str::SplitAsciiWhitespace) -> Res {
    let op = args.next().unwrap_or("list");
    let mut next = || crate::num(args.next().unwrap_or(""));
    match op {
        "list" => {
            for s in &map().regions {
                if s.end != 0 {
                    say!(
                        "{:08x}..{:08x} {} {}",
                        s.start,
                        s.end,
                        s.tag,
                        if s.nomap { "no-map" } else { "" }
                    )
                }
            }
        }
        "reserve" => reserve(next()?, next()?)?,
        "alloc" => {
            let n = next()?;
            let p = find(n, next()?, bsp::LOAD, bsp::memory_end())?;
            reserve(p, n)?;
            say!("allocated {:x}", p)
        }
        "free" => {
            let p = next()?;
            let m = unsafe { &mut *LMB.0.get() };
            let s = m
                .regions
                .iter_mut()
                .find(|s| matches!(s.owner, Owner::Manual) && s.start == p)
                .ok_or("manual reservation missing")?;
            *s = EMPTY;
        }
        _ => return Err("lmb list|alloc|reserve|free"),
    }
    Ok(())
}

pub fn first_fit(size: usize, align: usize) -> Result<usize, &'static str> {
    let mut p = bsp::LOAD;
    loop {
        if p > bsp::memory_end() || size > bsp::memory_end() - p {
            return Err("no free LMB range");
        }
        if let Some(s) = map()
            .regions
            .iter()
            .find(|s| p < s.end && s.start < p + size)
        {
            p = s
                .end
                .checked_next_multiple_of(align)
                .ok_or("LMB overflow")?;
        } else {
            return Ok(p);
        }
    }
}
