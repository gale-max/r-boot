//! SPI mode 0. Both the sandbox and the PL061 adapter consume chip commands.
mod chip;
mod gpio;
mod sandbox;
use crate::{dm::Model, env::Env, num, say, Res};
use alloc::{boxed::Box, vec::Vec};
use chip::Chip;
use core::str::SplitAsciiWhitespace as Args;
use gpio::Pins;
use sandbox::{check_disk, Sim};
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
trait Bus {
    fn xfer(&mut self, cmd: &[u8], tx: &[u8], rx: &mut [u8]) -> Res;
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
                Box::new(Sim::new(disk, nand))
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
