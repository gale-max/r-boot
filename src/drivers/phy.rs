//! IEEE 802.3 Clause 22 PHY identification and link state.
use super::mdio::Bus;
use crate::{say, Res};
pub struct Phy {
    bus: Bus,
    addr: usize,
    id: u32,
}
impl Phy {
    pub fn probe(bus: Bus, addr: usize) -> Result<Self, &'static str> {
        let id = (bus.read(addr, 2)? as u32) << 16 | bus.read(addr, 3)? as u32;
        if id == 0 || id == u32::MAX {
            return Err("PHY absent");
        }
        Ok(Self { bus, addr, id })
    }
    pub fn link(&self) -> Result<bool, &'static str> {
        // Read twice because BMSR link loss is latched low.
        self.bus.read(self.addr, 1)?;
        Ok(self.bus.read(self.addr, 1)? & 4 != 0)
    }
    pub fn info(&self) -> Res {
        say!(
            "PHY {:x} id={:08x} link={}",
            self.addr,
            self.id,
            if self.link()? { "up" } else { "down" }
        );
        Ok(())
    }
}
