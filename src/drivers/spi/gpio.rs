//! GPIO-backed SPI master on PL061.
use super::{Bus, Result};
use crate::{bsp, fdt::cell, hw::*, Res};
pub(super) struct Pins {
    base: usize,
    clk: u8,
    mosi: u8,
    miso: u8,
    cs: u8,
}
impl Pins {
    pub(super) fn open(cs: usize) -> Result<Self> {
        let tree = bsp::fdt()?;
        let mut bus = None;
        tree.walk(|n| {
            if n.enabled
                && n.prop("compatible")
                    .is_some_and(|p| p.starts_with(b"spi-gpio\0"))
            {
                bus = Some(n)
            }
            Ok(())
        })?;
        let n = bus.ok_or("spi-gpio missing")?;
        let id = cell(n.prop("cs-gpios").ok_or("spi cs")?, 0)?;
        let pin = |prop: &str, i: usize| -> Result<u8> {
            let b = n.prop(prop).ok_or("spi gpio")?;
            let p = cell(b, i + 4)?;
            if cell(b, i)? != id || p > 7 || cell(b, i + 8)? != usize::from(prop == "cs-gpios") {
                return Err("spi gpio flags");
            }
            Ok(1 << p)
        };
        let mut base = 0;
        tree.walk(|v| {
            if v.enabled
                && v.prop("phandle").and_then(|p| cell(p, 0).ok()) == Some(id)
                && v.prop("compatible")
                    .is_some_and(|p| p.starts_with(b"arm,pl061\0"))
            {
                let reg = v.reg(0)?;
                if reg.size >= 4096 && reg.base < 0x40000000 {
                    base = reg.base
                }
            }
            Ok(())
        })?;
        let s = Self {
            base,
            clk: pin("sck-gpios", 0)?,
            mosi: pin("mosi-gpios", 0)?,
            miso: pin("miso-gpios", 0)?,
            cs: pin("cs-gpios", cs * 12)?,
        };
        let mask = s.clk | s.mosi | s.cs;
        if base == 0 || (mask | s.miso).count_ones() != 4 {
            return Err("spi pins");
        }
        w8(base + 0x400, (r8(base + 0x400) | mask) & !s.miso);
        s.line(s.cs, true);
        s.line(s.clk, false);
        Ok(s)
    }
    fn line(&self, bit: u8, on: bool) {
        w8(self.base + 4 * bit as usize, if on { bit } else { 0 });
        sync()
    }
    fn byte(&self, b: u8) -> u8 {
        let mut v = 0;
        for i in (0..8).rev() {
            self.line(self.mosi, b & (1 << i) != 0);
            self.line(self.clk, true);
            v = (v << 1) | u8::from(r8(self.base + 4 * self.miso as usize) != 0);
            self.line(self.clk, false)
        }
        v
    }
}
impl Bus for Pins {
    fn xfer(&mut self, cmd: &[u8], tx: &[u8], rx: &mut [u8]) -> Res {
        self.line(self.cs, false);
        for b in cmd.iter().chain(tx) {
            self.byte(*b);
        }
        for b in rx {
            *b = self.byte(255)
        }
        self.line(self.cs, true);
        Ok(())
    }
}
