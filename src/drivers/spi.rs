//! SPI mode 0. Both the sandbox and the PL061 adapter consume chip commands.
use crate::{bsp, dm::Model, env::Env, fdt::cell, hw::*, num, range, say, Res};
use alloc::{boxed::Box, collections::BTreeMap, vec::Vec};
use core::str::SplitAsciiWhitespace as Args;
type Result<T> = core::result::Result<T, &'static str>;
fn next<'a>(a: &mut Args<'a>) -> Result<&'a str> {
    a.next().ok_or("missing argument")
}
fn arg(a: &mut Args) -> Result<usize> {
    num(next(a)?)
}
const PAGE: usize = 2048;
const BLOCK: usize = 128 * 1024;
const NOR: usize = 8 << 20;
const NAND: usize = 128 << 20;
type Page = [u8; PAGE + 64];
trait Bus {
    fn xfer(&mut self, cmd: &[u8], tx: &[u8], rx: &mut [u8]) -> Res;
}
struct Pins {
    base: usize,
    clk: u8,
    mosi: u8,
    miso: u8,
    cs: u8,
}
impl Pins {
    fn open(cs: usize) -> Result<Self> {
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
use super::{block::Disk, virtio_blk as io};
fn check_disk(d: &mut Disk, nand: bool) -> Res {
    let mut head = [0; 512];
    d.read_sector(0, &mut head)?;
    let pages = if nand { NAND / PAGE } else { NOR / PAGE };
    if &head[..8] != b"RBSPI001" || head[8] != nand as u8 || d.blocks != Some(1 + pages as u64 * 5)
    {
        return Err("dedicated SPI disk required");
    }
    Ok(())
}
struct Sim {
    disk: Option<usize>,
    nand: bool,
    pages: BTreeMap<usize, Box<Page>>,
    cache: Box<Page>,
    wel: bool,
}
impl Sim {
    fn backing(&self) -> Result<Option<Disk>> {
        let Some(base) = self.disk else {
            return Ok(None);
        };
        let mut d = io::open(base)?;
        check_disk(&mut d, self.nand)?;
        Ok(Some(d))
    }
    fn page(&mut self, i: usize) -> Res {
        self.cache.fill(255);
        if let Some(mut d) = self.backing()? {
            io::read(&mut d, 1 + 5 * i as u64, &mut self.cache[..])?;
            for x in self.cache.iter_mut() {
                *x = !*x
            }
        } else if let Some(p) = self.pages.get(&i) {
            self.cache.copy_from_slice(&**p)
        }
        Ok(())
    }
    fn persist(&mut self, i: usize, col: usize, src: &[u8]) -> Res {
        if let Some(mut d) = self.backing()? {
            let mut bytes = [0u8; 2560];
            let lba = 1 + i as u64 * 5;
            io::read(&mut d, lba, &mut bytes)?;
            for (x, y) in bytes[col..].iter_mut().zip(src) {
                *x |= !*y
            }
            io::write(&mut d, lba, &bytes)?;
            io::verify(&mut d, lba, &bytes)
        } else {
            if self.pages.len() >= 256 && !self.pages.contains_key(&i) {
                return Err("sandbox page limit");
            }
            let p = self
                .pages
                .entry(i)
                .or_insert_with(|| Box::new([255; PAGE + 64]));
            for (x, y) in p[col..].iter_mut().zip(src) {
                *x &= *y
            }
            Ok(())
        }
    }
}
impl Bus for Sim {
    fn xfer(&mut self, c: &[u8], tx: &[u8], rx: &mut [u8]) -> Res {
        let a = c[1..].iter().fold(0usize, |x, b| (x << 8) | *b as usize);
        match c[0] {
            0x9f => rx.copy_from_slice(if self.nand {
                &[0xef, 0xaa, 0x21]
            } else {
                &[0xef, 0x40, 0x17]
            }),
            6 => self.wel = true,
            5 | 15 => rx[0] = if self.wel { 2 } else { 0 },
            0x13 if self.nand => self.page(a)?,
            3 if self.nand => rx.copy_from_slice(&self.cache[a >> 8..(a >> 8) + rx.len()]),
            3 => {
                self.page(a / PAGE)?;
                rx.copy_from_slice(&self.cache[a % PAGE..a % PAGE + rx.len()])
            }
            2 if self.nand && self.wel => {
                self.cache.fill(255);
                self.cache[a..a + tx.len()].copy_from_slice(tx)
            }
            2 | 16 if self.wel => {
                if self.nand {
                    let data = *self.cache;
                    self.persist(a, 0, &data)?
                } else {
                    self.persist(a / PAGE, a % PAGE, tx)?
                }
                self.wel = false
            }
            0x20 | 0xd8 if self.wel => {
                let (first, n) = if self.nand { (a, 64) } else { (a / PAGE, 2) };
                if let Some(mut d) = self.backing()? {
                    let empty = [0; 2560];
                    for i in first..first + n {
                        io::write(&mut d, 1 + i as u64 * 5, &empty)?
                    }
                }
                self.pages.retain(|i, _| !(*i >= first && *i < first + n));
                self.wel = false
            }
            _ => return Err("spi transaction"),
        }
        Ok(())
    }
}
struct Chip {
    bus: Box<dyn Bus>,
    nand: bool,
}
fn cmd(op: u8, a: usize) -> [u8; 4] {
    [op, (a >> 16) as u8, (a >> 8) as u8, a as u8]
}
impl Chip {
    fn probe(&mut self) -> Res {
        let mut id = [0; 3];
        let c: &[u8] = if self.nand { &[0x9f, 0] } else { &[0x9f] };
        self.bus.xfer(c, &[], &mut id)?;
        if id
            != if self.nand {
                [0xef, 0xaa, 0x21]
            } else {
                [0xef, 0x40, 0x17]
            }
        {
            return Err("spi jedec id");
        }
        say!(
            "{} jedec {:02x}{:02x}{:02x}",
            if self.nand { "spi-nand" } else { "spi-nor" },
            id[0],
            id[1],
            id[2]
        );
        Ok(())
    }
    fn ready(&mut self, mask: u8) -> Res {
        let until = ms() + 3000;
        let mut s = [0];
        loop {
            self.bus
                .xfer(if self.nand { &[15, 0xc0] } else { &[5] }, &[], &mut s)?;
            if s[0] & 1 == 0 {
                return if s[0] & mask == 0 {
                    Ok(())
                } else {
                    Err("flash status or ECC")
                };
            }
            if ms() > until {
                return Err("spi timeout");
            }
        }
    }
    fn read(&mut self, row: usize, col: usize, b: &mut [u8]) -> Res {
        if self.nand {
            self.bus.xfer(&cmd(0x13, row), &[], &mut [])?;
            self.ready(0x20)?;
            self.bus.xfer(&[3, (col >> 8) as u8, col as u8, 0], &[], b)
        } else {
            self.bus.xfer(&cmd(3, row * PAGE + col), &[], b)
        }
    }
    fn bad(&mut self, a: usize) -> Result<bool> {
        let mut x = [255];
        self.read(a / BLOCK * 64, PAGE, &mut x)?;
        Ok(x[0] != 255)
    }
    fn program(&mut self, row: usize, col: usize, b: &[u8]) -> Res {
        self.bus.xfer(&[6], &[], &mut [])?;
        if self.nand {
            self.bus
                .xfer(&[2, (col >> 8) as u8, col as u8], b, &mut [])?;
            self.bus.xfer(&cmd(16, row), &[], &mut [])?;
        } else {
            self.bus.xfer(&cmd(2, row * PAGE + col), b, &mut [])?
        }
        self.ready(if self.nand { 8 } else { 0 })
    }
    // Preserve both edges of an unaligned update. Verify the entire sector,
    // including untouched bytes, before starting the next erase.
    fn update(&mut self, a: usize, data: &[u8]) -> Res {
        const SECTOR: usize = 4096;
        let mut image = Box::new([0u8; SECTOR]);
        let mut check = [0; 256];
        let (mut erased, mut skipped, mut pages) = (0, 0, 0);
        let end = a + data.len();
        for base in (a / SECTOR * SECTOR..end).step_by(SECTOR) {
            for (i, dst) in image.chunks_mut(PAGE).enumerate() {
                self.read(base / PAGE + i, 0, dst)?;
            }
            let start = a.max(base);
            let stop = end.min(base + SECTOR);
            let old = &mut image[start - base..stop - base];
            let new = &data[start - a..stop - a];
            if old == new {
                skipped += 1;
                continue;
            }
            let erase = old.iter().zip(new).any(|(x, y)| x & y != *y);
            old.copy_from_slice(new);
            if erase {
                self.bus.xfer(&[6], &[], &mut [])?;
                self.bus.xfer(&cmd(0x20, base), &[], &mut [])?;
                self.ready(0)?;
                erased += 1;
            }
            for (i, page) in image.chunks_exact(256).enumerate() {
                let x = base + i * 256;
                self.read(x / PAGE, x % PAGE, &mut check)?;
                if check != page {
                    if check.iter().zip(page).any(|(x, y)| x & y != *y) {
                        return Err("flash erase verify");
                    }
                    self.program(x / PAGE, x % PAGE, page)?;
                    pages += 1;
                }
            }
            for (i, page) in image.chunks_exact(256).enumerate() {
                let x = base + i * 256;
                self.read(x / PAGE, x % PAGE, &mut check)?;
                if check != page {
                    return Err("flash verify");
                }
            }
        }
        say!(
            "update {} bytes erased={} pages={} skipped={}",
            data.len(),
            erased,
            pages,
            skipped
        );
        Ok(())
    }
    fn io(&mut self, op: &str, mem: usize, a: usize, n: usize) -> Res {
        let erase = if self.nand { BLOCK } else { 4096 };
        let cap = if self.nand { NAND } else { NOR };
        if n == 0 || a > cap || n > cap - a {
            return Err("flash bounds");
        }
        if op == "erase" {
            if !(a | n).is_multiple_of(erase) {
                return Err("erase alignment");
            }
        } else {
            range(mem, n)?
        }
        if op == "update" {
            if self.nand {
                return Err("update requires nor");
            }
            return self.update(a, unsafe {
                core::slice::from_raw_parts(mem as *const u8, n)
            });
        }
        if self.nand {
            for b in (a / BLOCK)..=((a + n - 1) / BLOCK) {
                if self.bad(b * BLOCK)? {
                    return Err("nand bad block");
                }
            }
        }
        if op == "erase" {
            for x in (a..a + n).step_by(erase) {
                self.bus.xfer(&[6], &[], &mut [])?;
                self.bus.xfer(
                    &if self.nand {
                        cmd(0xd8, x / PAGE)
                    } else {
                        cmd(0x20, x)
                    },
                    &[],
                    &mut [],
                )?;
                self.ready(if self.nand { 4 } else { 0 })?
            }
        } else {
            let buf = unsafe { core::slice::from_raw_parts_mut(mem as *mut u8, n) };
            let step = if self.nand { PAGE } else { 256 };
            if self.nand && op == "write" && !(a | n).is_multiple_of(PAGE) {
                return Err("nand page alignment");
            }
            for pass in 0..if op == "write" { 2 } else { 1 } {
                let mut i = 0;
                let mut temp = [0u8; PAGE];
                while i < n {
                    let x = a + i;
                    let size = (n - i).min(step - x % step);
                    let data = &mut buf[i..i + size];
                    let t = &mut temp[..size];
                    if op == "read" {
                        self.read(x / PAGE, x % PAGE, data)?
                    } else if pass == 0 {
                        self.read(x / PAGE, x % PAGE, t)?;
                        if t.iter()
                            .zip(data.iter())
                            .any(|(v, w)| v & w != *w || self.nand && *v != 255)
                        {
                            return Err("erase first");
                        }
                    } else {
                        self.program(x / PAGE, x % PAGE, data)?;
                        self.read(x / PAGE, x % PAGE, t)?;
                        if t != data {
                            return Err("flash verify");
                        }
                    }
                    i += size
                }
            }
        }
        say!("{} {} bytes", op, n);
        Ok(())
    }
}
#[derive(Default)]
pub struct Flash {
    chips: [Option<Chip>; 2],
}
impl Flash {
    pub fn list(&self) {
        for (i, c) in self.chips.iter().enumerate() {
            if c.is_some() {
                say!(
                    "{}",
                    if i == 0 {
                        "nor0 8 MiB erase=1000"
                    } else {
                        "nand0 128 MiB erase=20000"
                    }
                )
            }
        }
    }
    pub fn command(&mut self, dm: &mut Model, name: &str, mut a: Args) -> Res {
        let nand = name == "nand";
        let slot = &mut self.chips[nand as usize];
        let op = next(&mut a)?;
        if op == "detach" {
            *slot = None;
            return Ok(());
        }
        if matches!(op, "sandbox" | "probe" | "attach") {
            let bus: Box<dyn Bus> = if op != "probe" {
                let disk = if op == "attach" {
                    let mut d = dm.block("vblk", arg(&mut a)?)?;
                    check_disk(&mut d, nand)?;
                    Some(d.base)
                } else {
                    None
                };
                Box::new(Sim {
                    disk,
                    nand,
                    pages: BTreeMap::new(),
                    cache: Box::new([255; PAGE + 64]),
                    wel: false,
                })
            } else {
                Box::new(Pins::open(nand as usize)?)
            };
            let mut c = Chip { bus, nand };
            c.probe()?;
            *slot = Some(c);
            return Ok(());
        }
        let c = slot.as_mut().ok_or("probe flash first")?;
        match op {
            "info" => c.probe(),
            "bad" | "markbad" if nand => {
                let p = arg(&mut a)?;
                if p >= NAND || !p.is_multiple_of(BLOCK) {
                    return Err("nand block");
                }
                if op == "markbad" {
                    c.program(p / PAGE, PAGE, &[0])?
                }
                say!("nand block {:x} bad={}", p, c.bad(p)?);
                Ok(())
            }
            "read" | "write" | "erase" | "update" => {
                let mem = if op == "erase" { 0 } else { arg(&mut a)? };
                c.io(op, mem, arg(&mut a)?, arg(&mut a)?)
            }
            _ => Err("flash command"),
        }
    }
    pub fn partition(&mut self, dm: &mut Model, env: &mut Env, op: &str, mut a: Args) -> Res {
        let spec = if op == "part" { a.next() } else { None };
        if spec == Some("clear") {
            return env.set("mtdparts", "");
        }
        let list = spec.unwrap_or_else(|| env.get("mtdparts"));
        if list.is_empty() {
            return Err("no mtdparts");
        }
        let parts = parse(list)?;
        if op == "part" {
            for p in parts {
                say!(
                    "{} {} {:x} {:x} {}",
                    p.dev,
                    p.name,
                    p.start,
                    p.len,
                    if p.ro { "ro" } else { "rw" }
                )
            }
            if let Some(v) = spec {
                env.set("mtdparts", v)?
            }
            return Ok(());
        }
        let name = next(&mut a)?;
        let part = parts
            .iter()
            .find(|v| v.name == name)
            .ok_or("mtd partition")?;
        if op != "pread" && part.ro {
            return Err("partition read only");
        }
        let mem = if op == "perase" { 0 } else { arg(&mut a)? };
        let offset = arg(&mut a)?;
        let len = arg(&mut a)?;
        if len == 0 || offset > part.len || len > part.len - offset {
            return Err("partition bounds");
        }
        if op == "pupdate" && (part.dev != "nor0" || !(part.start | part.len).is_multiple_of(4096))
        {
            return Err("update requires aligned nor partition");
        }
        let at = part.start + offset;
        if part.dev == "cfi1" {
            let p = 0x4000000 + at;
            if op == "perase" {
                if !(at | len).is_multiple_of(crate::persist::ERASE) {
                    return Err("erase alignment");
                }
                for x in (p..p + len).step_by(crate::persist::ERASE) {
                    super::mtd::erase(dm, x)?
                }
                return Ok(());
            }
            return super::mtd::transfer(dm, mem, p, len, op == "pwrite");
        }
        self.chips[usize::from(part.dev == "nand0")]
            .as_mut()
            .ok_or("probe flash first")?
            .io(&op[1..], mem, at, len)
    }
}
struct Part<'a> {
    name: &'a str,
    dev: &'a str,
    start: usize,
    len: usize,
    ro: bool,
}
fn amount(s: &str) -> Result<usize> {
    let (v, k) = if let Some(x) = s.strip_suffix('K') {
        (x, 1024)
    } else if let Some(x) = s.strip_suffix('M') {
        (x, 1 << 20)
    } else {
        (s, 1)
    };
    let n = if v.starts_with("0x") {
        num(v)?
    } else {
        v.parse::<usize>().map_err(|_| "partition size")?
    };
    n.checked_mul(k).ok_or("partition overflow")
}
fn parse(list: &str) -> Result<Vec<Part<'_>>> {
    let mut parts: Vec<Part> = Vec::new();
    for group in list.split(';') {
        let (dev, spec) = group.split_once(':').ok_or("mtdparts device")?;
        let (limit, unit) = match dev {
            "nor0" => (NOR, 4096),
            "nand0" => (NAND, BLOCK),
            "cfi1" => (crate::persist::START - 0x4000000, crate::persist::ERASE),
            _ => return Err("mtd device"),
        };
        let mut pos = 0;
        for field in spec.split(',') {
            let (size, label) = field.split_once('(').ok_or("partition label")?;
            let (name, flags) = label.split_once(')').ok_or("partition flags")?;
            if name.is_empty() || !matches!(flags, "" | "ro") {
                return Err("partition syntax");
            }
            let size = if let Some((v, at)) = size.split_once('@') {
                pos = amount(at)?;
                v
            } else {
                size
            };
            let len = if size == "-" {
                limit.checked_sub(pos).ok_or("partition offset")?
            } else {
                amount(size)?
            };
            if pos > limit || len == 0 || len > limit - pos || !(pos | len).is_multiple_of(unit) {
                return Err("partition geometry");
            }
            if parts.iter().any(|p| {
                p.name == name || p.dev == dev && p.start < pos + len && pos < p.start + p.len
            }) {
                return Err("partition conflict");
            }
            parts.push(Part {
                name,
                dev,
                start: pos,
                len,
                ro: flags == "ro",
            });
            pos += len
        }
    }
    Ok(parts)
}
