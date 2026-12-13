//! Clause 22 bus API and the Intel MDIC transaction backend.
use crate::{hw::*, Res};
#[derive(Clone, Copy)]
pub struct Bus {
    base: usize,
    xfer: fn(usize, usize, usize, Option<u16>) -> Result<u16, &'static str>,
}
impl Bus {
    pub fn e1000(base: usize) -> Self {
        Self { base, xfer: mdic }
    }
    pub fn read(self, phy: usize, reg: usize) -> Result<u16, &'static str> {
        (self.xfer)(self.base, phy, reg, None)
    }
    pub fn write(self, phy: usize, reg: usize, value: usize) -> Res {
        (self.xfer)(
            self.base,
            phy,
            reg,
            Some(value.try_into().map_err(|_| "MDIO value")?),
        )?;
        Ok(())
    }
}
fn mdic(base: usize, phy: usize, reg: usize, value: Option<u16>) -> Result<u16, &'static str> {
    if phy > 31 || reg > 31 {
        return Err("MDIO range");
    }
    let data = match value {
        Some(v) => (1 << 26) | v as u32,
        None => 2 << 26,
    };
    let port = base + 32;
    w(port, data | ((phy as u32) << 21) | ((reg as u32) << 16));
    wait(|| r(port) & (1 << 28) != 0)?;
    let result = r(port);
    if result & (1 << 30) != 0 {
        return Err("MDIO");
    }
    Ok(result as u16)
}
