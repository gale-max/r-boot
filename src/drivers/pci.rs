//! ECAM root bus enumeration, including multifunction devices.
use crate::fdt::{cell, number};
use crate::{
    fdt::{Node, Region},
    hw::*,
    say, Res,
};
#[derive(Clone, Copy)]
pub struct Function {
    pub bdf: usize,
    pub cfg: usize,
    pub id: u32,
    pub class: u32,
    bar: usize,
    wide: bool,
    bus_addr: usize,
}
impl Function {
    pub fn enable(self) -> Res {
        if r(self.cfg) != self.id {
            return Err("PCI function changed");
        }
        if self.bar == 0 {
            return Err("unbound PCI function");
        }
        w16(self.cfg + 4, 0);
        w(self.bar, self.bus_addr as u32);
        if self.wide {
            w(self.bar + 4, (self.bus_addr >> 32) as u32)
        }
        w16(self.cfg + 4, 6);
        sync();
        Ok(())
    }
    pub fn disable(self) {
        if self.bar != 0 && r(self.cfg) == self.id {
            w16(self.cfg + 4, 0);
            sync()
        }
    }
    pub fn show(self) {
        say!(
            "{:02x}:{:02x}.{} {:04x}:{:04x} {:06x}",
            self.bdf >> 8,
            (self.bdf >> 3) & 31,
            self.bdf & 7,
            self.id & 65535,
            self.id >> 16,
            self.class
        );
    }
}
pub struct Window {
    bus: usize,
    cpu: usize,
    remaining: usize,
}
impl Window {
    fn parse(n: Node) -> Result<Self, &'static str> {
        if n.width("#address-cells", 0)? != 3
            || n.width("#size-cells", 0)? != 2
            || !(1..=2).contains(&n.ac)
        {
            return Err("PCI range format");
        }
        for b in n
            .prop("ranges")
            .ok_or("PCI ranges")?
            .chunks_exact((5 + n.ac) * 4)
        {
            if cell(b, 0)? & 0x43000000 == 0x02000000 {
                let bus = number(&b[4..], 2)?;
                let cpu = number(&b[12..], n.ac)?;
                let remaining = number(&b[12 + 4 * n.ac..], 2)?;
                if bus.checked_add(remaining).is_none_or(|v| v > 0x100000000)
                    || cpu.checked_add(remaining).is_none()
                {
                    return Err("PCI range overflow");
                }
                return Ok(Self {
                    bus,
                    cpu,
                    remaining,
                });
            }
        }
        Err("no PCI MEM32 window")
    }
    pub fn allocate(&mut self, f: &mut Function, index: usize) -> Result<Region, &'static str> {
        let bar = f.cfg + 16 + index * 4;
        let old = r(bar);
        if old & 1 != 0 || !matches!(old & 6, 0 | 4) {
            return Err("BAR type");
        }
        let wide = old & 6 == 4;
        let cmd = r16(f.cfg + 4);
        w16(f.cfg + 4, 0);
        let high = if wide { r(bar + 4) } else { 0 };
        w(bar, !0);
        if wide {
            w(bar + 4, !0)
        }
        let mask = r(bar) & !15;
        let upper = if wide { r(bar + 4) } else { !0 };
        w(bar, old);
        if wide {
            w(bar + 4, high)
        }
        w16(f.cfg + 4, cmd);
        let size = mask.wrapping_neg() as usize;
        if upper != !0 || !size.is_power_of_two() {
            return Err("BAR sizing");
        }
        let pad = self.bus.wrapping_neg() & (size - 1);
        if pad + size > self.remaining {
            return Err("PCI window full");
        }
        f.bar = bar;
        f.wide = wide;
        f.bus_addr = self.bus + pad;
        let region = Region {
            base: self.cpu + pad,
            size,
        };
        self.bus += pad + size;
        self.cpu += pad + size;
        self.remaining -= pad + size;
        Ok(region)
    }
}
pub fn scan(n: Node, mut bind: impl FnMut(&mut Window, Function) -> Res) -> Res {
    let ecam = n.reg(0)?;
    let bus = n.width("bus-range", 0)?;
    if bus > 255 || ecam.size < 1 << 20 || !ecam.base.is_multiple_of(4096) {
        return Err("ECAM bounds");
    }
    let mut window = Window::parse(n)?;
    for slot in 0..32 {
        for func in 0..8 {
            let devfn = slot * 8 + func;
            let cfg = ecam.base + (devfn << 12);
            let id = r(cfg);
            if id & 65535 != 65535 {
                let class = r(cfg + 8) >> 8;
                let f = Function {
                    cfg,
                    id,
                    class,
                    bdf: (bus << 8) | devfn,
                    bar: 0,
                    wide: false,
                    bus_addr: 0,
                };
                bind(&mut window, f)?;
            }
            if func == 0 && (id & 65535 == 65535 || r8(cfg + 14) & 128 == 0) {
                break;
            }
        }
    }
    Ok(())
}
