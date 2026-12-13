//! Fixed-capacity driver model. Each binding has exactly one parent, driver
//! and uclass sequence. Only bus probes enumerate children at boot.
pub mod early;
mod ram;
use crate::drivers::{self, block, mdio, mtd, pci, phy};
use crate::{
    bsp,
    drivers::{block::Disk, eth::Nic, DRIVERS},
    fdt::{self, Node, Region},
    hw::*,
    say, Res,
};
const MAX: usize = 128;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Bus,
    Ram,
    Serial,
    Pci,
    Transport,
    Block,
    Ethernet,
    Mdio,
    Phy,
    I2c,
    Mtd,
    Watchdog,
    Other,
}
#[derive(Clone, Copy, Debug)]
pub enum Match {
    Of(&'static str),
    PciId(u32),
    PciClass(u32, u32),
    VirtioId(u32),
    Child,
    None,
}
#[derive(Clone, Copy)]
pub enum Ops {
    Bus,
    Ram,
    Serial,
    Ecam,
    Virtio,
    Mtd(&'static mtd::Ops),
    Ethernet {
        open: fn(usize) -> Result<Nic, &'static str>,
    },
    Mdio(fn(usize) -> mdio::Bus),
    Phy,
    I2c {
        bar: usize,
        read: fn(usize, usize, usize, usize, usize) -> Res,
    },
    Watchdog,
    Unknown,
    Block(block::Open),
}
pub struct Driver {
    pub name: &'static str,
    pub class: Class,
    pub id: Match,
    pub ops: Ops,
}
static ROOT: Driver = Driver {
    name: "root",
    class: Class::Bus,
    id: Match::None,
    ops: Ops::Bus,
};
static UNKNOWN: Driver = Driver {
    name: "unclaimed",
    class: Class::Other,
    id: Match::None,
    ops: Ops::Unknown,
};
#[derive(Clone, Copy)]
enum Source {
    Root,
    Fdt(&'static str),
    Pci(pci::Function),
    Virtio(u32),
    Child(usize),
}
#[derive(Clone, Copy)]
struct Device {
    parent: usize,
    driver: &'static Driver,
    seq: usize,
    instance: usize,
    reg: Region,
    source: Source,
    active: bool,
}
const ROOT_DEVICE: Device = Device {
    parent: 0,
    driver: &ROOT,
    seq: 0,
    instance: 0,
    reg: Region { base: 0, size: 0 },
    source: Source::Root,
    active: true,
};
pub struct Model {
    #[cfg(CONFIG_USB_STORAGE)]
    usb: alloc::vec::Vec<drivers::usb::Target>,
    devices: [Device; MAX],
    len: usize,
}
fn match_node(n: Node) -> Option<&'static Driver> {
    for id in n.prop("compatible")?.split(|c| *c == 0) {
        if let Some(d) = DRIVERS
            .iter()
            .find(|d| matches!(d.id,Match::Of(v) if v.as_bytes()==id))
        {
            return Some(d);
        }
    }
    None
}
impl Model {
    fn bind(
        &mut self,
        parent: usize,
        driver: &'static Driver,
        reg: Region,
        source: Source,
    ) -> Result<usize, &'static str> {
        if self.len == MAX {
            return Err("DM capacity");
        }
        let mut seq = 0;
        let mut instance = 0;
        for d in &self.devices[..self.len] {
            if d.driver.class == driver.class {
                seq += 1
            }
            if d.driver.name == driver.name {
                instance += 1
            }
        }
        let i = self.len;
        self.devices[i] = Device {
            parent,
            driver,
            seq,
            instance,
            reg,
            source,
            active: false,
        };
        self.len += 1;
        Ok(i)
    }
    pub fn discover() -> Result<Self, &'static str> {
        let mut dm = Self {
            #[cfg(CONFIG_USB_STORAGE)]
            usb: alloc::vec::Vec::new(),
            devices: [ROOT_DEVICE; MAX],
            len: 1,
        };
        let mut parents = [None; fdt::DEPTH + 1];
        parents[1] = Some(0);
        let mut memory = None;
        let mut stdout = None;
        bsp::fdt()?.walk(|n| {
            if n.depth == 0 {
                return Ok(());
            }
            parents[n.depth + 1] = None;
            let Some(parent) = parents[n.depth] else {
                return Ok(());
            };
            if !n.enabled {
                return Ok(());
            }
            if n.depth == 1 && n.name == "chosen" {
                stdout = n.text("stdout-path");
            }
            if n.depth == 1 && ram::matches(n) {
                let ram = ram::root_bank(n)?;
                if ram.base == bsp::DT {
                    let id = dm.bind(parent, &drivers::RAM, ram, Source::Fdt(n.name))?;
                    dm.probe(id)?;
                    memory = Some(ram)
                }
            }
            let Some(driver) = match_node(n) else {
                return Ok(());
            };
            let src = Source::Fdt(n.name);
            if matches!(driver.ops, Ops::Bus) {
                let id = dm.bind(parent, driver, Region::default(), src)?;
                // Only descend through identity-mapped simple buses.
                if n.prop("ranges") == Some(&[]) {
                    parents[n.depth + 1] = Some(id)
                }
                return Ok(());
            }
            let reg = n.reg(0)?;
            let index = dm.bind(parent, driver, reg, src)?;
            match driver.ops {
                Ops::Ecam => {
                    dm.probe(index)?;
                    pci::scan(n, |window, mut f| {
                        let drv = DRIVERS
                            .iter()
                            .find(|d| match d.id {
                                Match::PciId(v) => v == f.id,
                                Match::PciClass(c, m) => f.class & m == c,
                                _ => false,
                            })
                            .unwrap_or(&UNKNOWN);
                        let reg = match drv.ops {
                            Ops::Unknown => Region::default(),
                            Ops::I2c { bar, .. } => window.allocate(&mut f, bar)?,
                            _ => window.allocate(&mut f, 0)?,
                        };
                        let device = dm.bind(index, drv, reg, Source::Pci(f))?;
                        if drv.class == Class::Ethernet {
                            let bus = dm.bind(device, &drivers::MDIO, reg, Source::Child(0))?;
                            dm.bind(bus, &drivers::PHY, reg, Source::Child(1))?;
                        }
                        Ok(())
                    })?
                }
                Ops::Virtio => {
                    dm.probe(index)?;
                    let id = r(reg.base + 8);
                    if id != 0 {
                        let d = DRIVERS
                            .iter()
                            .find(|d| matches!(d.id,Match::VirtioId(v) if v==id))
                            .unwrap_or(&UNKNOWN);
                        dm.bind(index, d, reg, Source::Virtio(id))?;
                    }
                }
                Ops::Mtd(_) => {
                    if n.width("bank-width", 0)? != 4 {
                        return Err("CFI bank width");
                    }
                    let bytes = n.prop("reg").ok_or("CFI reg")?.len();
                    let stride = (n.ac + n.sc) * 4;
                    if !bytes.is_multiple_of(stride) {
                        return Err("CFI extent");
                    }
                    let count = bytes / stride;
                    for i in 1..count {
                        dm.bind(parent, driver, n.reg(i)?, src)?;
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
        let ram = memory.ok_or("no boot RAM")?;
        let preferred = stdout
            .and_then(|s| s.split(':').next())
            .and_then(|s| s.strip_prefix('/'));
        let console = dm.devices[..dm.len]
            .iter()
            .position(|d| {
                d.driver.class == Class::Serial
                    && matches!(d.source,Source::Fdt(name) if preferred==Some(name))
            })
            .or_else(|| dm.index(Class::Serial, 0))
            .ok_or("no console")?;
        dm.probe(console)?;
        bsp::set_ram(ram.base, ram.base + ram.size)?;
        set_uart(dm.devices[console].reg.base);
        Ok(dm)
    }
    pub fn ram(&self) -> Result<Region, &'static str> {
        Ok(self.devices[self.index(Class::Ram, 0).ok_or("ram missing")?].reg)
    }
    fn index(&self, class: Class, seq: usize) -> Option<usize> {
        self.devices[..self.len]
            .iter()
            .position(|d| d.driver.class == class && d.seq == seq)
    }
    fn probe(&mut self, i: usize) -> Res {
        let dev = *self
            .devices
            .get(i)
            .filter(|_| i < self.len)
            .ok_or("device index")?;
        if dev.active {
            return Ok(());
        }
        self.probe(dev.parent)?;
        if dev.reg.base & 3 != 0 {
            return Err("unaligned reg");
        }
        match dev.driver.ops {
            Ops::Unknown => return Err("no driver"),
            Ops::Ethernet { .. } if dev.reg.size < 0x5408 => return Err("ethernet extent"),
            Ops::I2c { .. } if dev.reg.size < 0x68 => return Err("DDC extent"),
            Ops::Virtio if dev.reg.size < 0x100 || r(dev.reg.base) != 0x74726976 => {
                return Err("VirtIO signature")
            }
            Ops::Serial if dev.reg.size < 0x1c => return Err("UART extent"),
            Ops::Mtd(_) if dev.reg.size < 0x158 => return Err("CFI extent"),
            _ => {}
        }
        if let Source::Pci(f) = dev.source {
            f.enable()?
        }
        self.devices[i].active = true;
        Ok(())
    }
    pub fn remove(&mut self, i: usize) -> Res {
        if i == 0
            || i >= self.len
            || matches!(self.devices[i].driver.class, Class::Serial | Class::Ram)
        {
            return Err("protected or missing device");
        }
        for j in i + 1..self.len {
            if self.devices[j].parent == i {
                self.remove(j)?
            }
        }
        let d = &mut self.devices[i];
        if d.active {
            if let Source::Pci(f) = d.source {
                f.disable()
            }
            d.active = false
        }
        Ok(())
    }
    pub fn quiesce(&mut self) -> Res {
        if !crate::memory::dma::idle() {
            return Err("DMA busy");
        }
        for d in self.devices[..self.len].iter().rev() {
            if let Source::Pci(f) = d.source {
                f.disable()
            }
        }
        sync();
        Ok(())
    }
    pub fn rescan(&mut self) -> Res {
        let fresh = Self::discover()?;
        for d in self.devices[..self.len].iter().rev() {
            if d.active {
                if let Source::Pci(f) = d.source {
                    f.disable()
                }
            }
        }
        *self = fresh;
        Ok(())
    }
    fn by_class(&mut self, class: Class, seq: usize) -> Result<Device, &'static str> {
        let i = self.index(class, seq).ok_or("device missing")?;
        self.probe(i)?;
        Ok(self.devices[i])
    }
    fn mtd_device(&mut self, index: usize) -> Result<mtd::Device, &'static str> {
        self.probe(index)?;
        let d = self.devices[index];
        let Ops::Mtd(ops) = d.driver.ops else {
            return Err("MTD ops");
        };
        Ok(mtd::Device { reg: d.reg, ops })
    }
    pub fn mtd_index(&mut self, seq: usize) -> Result<Option<mtd::Device>, &'static str> {
        self.index(Class::Mtd, seq)
            .map(|i| self.mtd_device(i))
            .transpose()
    }
    pub fn nic(&mut self, seq: usize) -> Result<Nic, &'static str> {
        if !self.phy(seq)?.link()? {
            return Err("link down");
        }
        let d = self.by_class(Class::Ethernet, seq)?;
        let Ops::Ethernet { open, .. } = d.driver.ops else {
            return Err("ethernet ops");
        };
        open(d.reg.base)
    }
    pub fn mdio(&mut self, seq: usize) -> Result<mdio::Bus, &'static str> {
        let d = self.by_class(Class::Mdio, seq)?;
        let Ops::Mdio(open) = d.driver.ops else {
            return Err("MDIO ops");
        };
        Ok(open(d.reg.base))
    }
    pub fn phy(&mut self, seq: usize) -> Result<phy::Phy, &'static str> {
        let d = self.by_class(Class::Phy, seq)?;
        let Source::Child(addr) = d.source else {
            return Err("PHY address");
        };
        phy::Phy::probe(self.mdio(self.devices[d.parent].seq)?, addr)
    }
    pub fn i2c_read(&mut self, seq: usize, addr: usize, off: usize, len: usize, dst: usize) -> Res {
        let d = self.by_class(Class::I2c, seq)?;
        let Ops::I2c { read, .. } = d.driver.ops else {
            return Err("I2C ops");
        };
        read(d.reg.base, addr, off, len, dst)
    }
    // A read may cross adjacent CFI banks. Programming stays within one bank.
    pub fn readable_flash(&mut self, mut p: usize, mut n: usize) -> Res {
        loop {
            let bank = self.mtd(p, 1)?.reg;
            let remaining = bank.size - (p - bank.base);
            if n <= remaining {
                return Ok(());
            }
            n -= remaining;
            p += remaining;
        }
    }
    pub fn mtd(&mut self, p: usize, n: usize) -> Result<mtd::Device, &'static str> {
        let i = self.devices[..self.len]
            .iter()
            .position(|d| d.driver.class == Class::Mtd && d.reg.contains(p, n))
            .ok_or("flash range")?;
        self.mtd_device(i)
    }
    #[cfg(CONFIG_USB_STORAGE)]
    pub fn keyboard(&mut self) -> Option<drivers::usb::Keyboard> {
        for i in 0..self.len {
            if self.devices[i].driver.name == "usb" && self.probe(i).is_ok() {
                if let Some(k) = drivers::usb::Keyboard::open(self.devices[i].reg.base) {
                    return Some(k);
                }
            }
        }
        None
    }
    #[cfg(CONFIG_USB_STORAGE)]
    pub fn scan_usb(&mut self) {
        self.usb.clear();
        for i in 0..self.len {
            if self.devices[i].driver.name == "usb" && self.probe(i).is_ok() {
                drivers::usb::scan(self.devices[i].reg.base, &mut self.usb)
            }
        }
    }
    #[cfg(CONFIG_USB_STORAGE)]
    pub fn usb_list(&mut self) -> Res {
        self.scan_usb();
        if self.usb.is_empty() {
            return Err("no usb device");
        }
        for (i, t) in self.usb.iter().enumerate() {
            say!(
                "usb{} xhci {:x} port {}.{} usb mass storage BOT",
                i,
                t.base,
                t.port + 1,
                t.child
            );
            drivers::usb::open_target(*t)?.info()
        }
        Ok(())
    }
    pub fn bootdevs(&mut self) -> alloc::vec::Vec<(&'static str, usize)> {
        #[cfg(CONFIG_USB_STORAGE)]
        self.scan_usb();
        let mut out = alloc::vec::Vec::new();
        for d in &self.devices[..self.len] {
            if d.driver.class != Class::Block {
                continue;
            }
            if d.driver.name == "usb" {
                #[cfg(CONFIG_USB_STORAGE)]
                if d.instance == 0 {
                    for i in 0..self.usb.len() {
                        out.push(("usb", i))
                    }
                }
            } else {
                out.push((d.driver.name, d.instance))
            }
        }
        out
    }
    pub fn is_block(name: &str) -> bool {
        name == "blk"
            || DRIVERS
                .iter()
                .any(|d| d.class == Class::Block && d.name == name)
    }
    pub fn block(&mut self, name: &str, instance: usize) -> Result<Disk, &'static str> {
        #[cfg(CONFIG_USB_STORAGE)]
        if name == "usb" {
            if self.usb.is_empty() {
                self.scan_usb()
            }
            return drivers::usb::open_target(*self.usb.get(instance).ok_or("no usb device")?);
        }
        let i = self.devices[..self.len]
            .iter()
            .position(|d| {
                d.driver.class == Class::Block
                    && if name == "blk" {
                        d.seq == instance
                    } else {
                        d.driver.name == name && d.instance == instance
                    }
            })
            .ok_or("block device missing")?;
        self.probe(i)?;
        let d = self.devices[i];
        if let Ops::Block(open) = d.driver.ops {
            open(d.reg.base)
        } else {
            Err("block ops")
        }
    }
    pub fn watchdog(&mut self) -> Result<(usize, usize), &'static str> {
        let d = self.by_class(Class::Watchdog, 0)?;
        let Source::Pci(f) = d.source else {
            return Err("watchdog pci");
        };
        if d.reg.size < 16 || f.bdf != 0x28 {
            return Err("watchdog expected at 00:05.0");
        }
        Ok((f.cfg, d.reg.base))
    }
    pub fn pci(&self) {
        for d in &self.devices[..self.len] {
            if let Source::Pci(f) = d.source {
                f.show()
            }
        }
    }
    pub fn command(&mut self, mut args: core::str::SplitAsciiWhitespace) -> Res {
        match args.next().unwrap_or("tree") {
            "tree" => self.tree(0, 0),
            "drivers" => {
                for d in DRIVERS.iter().chain([&drivers::MDIO, &drivers::PHY]) {
                    say!("{} {:?} {:?}", d.name, d.class, d.id)
                }
            }
            "uclass" => {
                for (i, d) in self.devices[..self.len].iter().enumerate() {
                    say!(
                        "{:?}.{:x} {:02x} {}:{:x}",
                        d.driver.class,
                        d.seq,
                        i,
                        d.driver.name,
                        d.instance
                    )
                }
            }
            "probe" => self.probe(crate::num(args.next().unwrap_or(""))?)?,
            "remove" => self.remove(crate::num(args.next().unwrap_or(""))?)?,
            "rescan" => {
                self.rescan()?;
                say!("{} devices", self.len)
            }
            _ => return Err("dm tree|uclass|drivers|probe ID|remove ID|rescan"),
        }
        Ok(())
    }
    fn tree(&self, i: usize, depth: usize) {
        use core::fmt::Write;
        let d = self.devices[i];
        let _ = write!(
            Console,
            "{:02x} [{}] {:width$}{}:{:x} @{:#x} ",
            i,
            if d.active { "+" } else { " " },
            "",
            d.driver.name,
            d.instance,
            d.reg.base,
            width = depth * 2
        );
        match d.source {
            Source::Fdt(name) => say!("{}", name),
            Source::Root => say!("{} RAM end {:#x}", bsp::NAME, bsp::memory_end()),
            Source::Pci(f) => f.show(),
            Source::Child(addr) => say!("address={}", addr),
            Source::Virtio(id) => say!("virtio id={}", id),
        }
        for j in i + 1..self.len {
            if self.devices[j].parent == i {
                self.tree(j, depth + 1)
            }
        }
    }
}
