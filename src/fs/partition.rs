//! 512-byte logical sectors. GPT and DOS partition numbers are one-based.
use super::*;
use alloc::{string::String, vec::Vec};
#[derive(Clone)]
pub struct Part {
    pub id: usize,
    start: u64,
    count: u64,
    label: String,
    pub uuid: String,
}
pub struct Table {
    pub scheme: &'static str,
    pub parts: Vec<Part>,
}
fn sector(d: &mut Disk, lba: u64) -> Result<[u8; 512]> {
    let mut buf = [0; 512];
    d.read_sector(lba, &mut buf)?;
    Ok(buf)
}
fn crc32(buf: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in buf {
        c ^= *b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ ((c & 1).wrapping_neg() & 0xedb88320)
        }
    }
    !c
}
impl Table {
    fn push(&mut self, p: Part, limit: u64) -> Result<()> {
        if p.start == 0 || p.count == 0 || p.start >= limit || p.count > limit - p.start {
            return Err("partition bounds");
        }
        if self
            .parts
            .iter()
            .any(|q| q.start < p.start + p.count && p.start < q.start + q.count)
        {
            return Err("overlapping partitions");
        }
        self.parts.push(p);
        Ok(())
    }
    pub fn print(&self) {
        say!("{} partitions", self.scheme);
        for p in &self.parts {
            say!(
                "{:x} LBA {:x} sectors {:x} {}",
                p.id,
                p.start,
                p.count,
                p.label
            )
        }
    }
}
fn gpt(d: &mut Disk, total: u64, at: u64) -> Result<Table> {
    let mut h = sector(d, at)?;
    if &h[..8] != b"EFI PART" {
        return Err("GPT signature");
    }
    let size = u32le(&h, 12) as usize;
    let sum = u32le(&h, 16);
    h[16..20].fill(0);
    if !(92..=512).contains(&size) || crc32(&h[..size]) != sum {
        return Err("GPT header CRC");
    }
    let first = u64le(&h, 40);
    let last = u64le(&h, 48);
    if u64le(&h, 24) != at
        || u64le(&h, 32) != if at == 1 { total - 1 } else { 1 }
        || first < 2
        || last < first
        || last >= total - 1
    {
        return Err("GPT layout");
    }
    let table = u64le(&h, 72);
    let n = u32le(&h, 80) as usize;
    let stride = u32le(&h, 84) as usize;
    if !(1..=1024).contains(&n) || !(128..=512).contains(&stride) || !stride.is_power_of_two() {
        return Err("GPT entry layout");
    }
    let bytes = n * stride;
    let end = table
        .checked_add(bytes.div_ceil(512) as u64)
        .ok_or("GPT overflow")?;
    if (at == 1 && (table < 2 || end > first)) || (at != 1 && (table <= last || end > at)) {
        return Err("GPT array bounds");
    }
    let mut entries = alloc::vec![0;bytes];
    for (i, b) in entries.chunks_mut(512).enumerate() {
        b.copy_from_slice(&sector(d, table + i as u64)?[..b.len()])
    }
    if crc32(&entries) != u32le(&h, 88) {
        return Err("GPT entries CRC");
    }
    let mut out = Table {
        scheme: if at == 1 { "GPT" } else { "GPT backup" },
        parts: Vec::new(),
    };
    for (i, e) in entries.chunks_exact(stride).enumerate() {
        if e[..16] == [0; 16] {
            continue;
        }
        let start = u64le(e, 32);
        let end = u64le(e, 40);
        if start < first || end > last || start > end {
            return Err("GPT partition range");
        }
        let label = core::char::decode_utf16(
            (56..128)
                .step_by(2)
                .map(|i| u16le(e, i))
                .take_while(|v| *v != 0),
        )
        .map(|c| c.unwrap_or('?'))
        .collect();
        out.push(
            Part {
                id: i + 1,
                start,
                count: end - start + 1,
                uuid: alloc::format!(
                    "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:012x}",
                    u32le(e, 16),
                    u16le(e, 20),
                    u16le(e, 22),
                    e[24],
                    e[25],
                    u64::from_be_bytes(e[24..32].try_into().unwrap()) & 0xffffffffffff
                ),
                label,
            },
            total,
        )?;
    }
    Ok(out)
}
fn entry(buf: &[u8], i: usize) -> (u8, u64, u64) {
    let off = 446 + 16 * i;
    (
        buf[off + 4],
        u32le(buf, off + 8) as u64,
        u32le(buf, off + 12) as u64,
    )
}
fn extended(kind: u8) -> bool {
    matches!(kind, 5 | 15 | 0x85)
}
pub fn scan(d: &mut Disk) -> Result<Table> {
    let total = capacity(d)?;
    let m = sector(d, 0)?;
    if m[510..] != [85, 170] {
        return Err("MBR signature");
    }
    if (0..4).any(|i| entry(&m, i).0 == 0xee) {
        if total < 6 {
            return Err("short GPT");
        }
        return gpt(d, total, 1).or_else(|_| gpt(d, total, total - 1));
    }
    let mut out = Table {
        scheme: "MBR",
        parts: Vec::new(),
    };
    let mut chain = None;
    for i in 0..4 {
        let (kind, start, count) = entry(&m, i);
        if kind == 0 {
            continue;
        }
        if extended(kind) {
            if chain.is_some() || start == 0 || count == 0 || start + count > total {
                return Err("extended partition");
            }
            chain = Some((start, start + count));
            continue;
        }
        out.push(
            Part {
                id: i + 1,
                uuid: alloc::format!("{:08x}-{:02x}", u32le(&m, 440), i + 1),
                start,
                count,
                label: alloc::format!("type={kind:02x}"),
            },
            total,
        )?;
    }
    if let Some((base, end)) = chain {
        if out
            .parts
            .iter()
            .any(|p| p.start < end && base < p.start + p.count)
        {
            return Err("extended overlap");
        }
        let mut at = base;
        for id in 5..=132 {
            let e = sector(d, at)?;
            if e[510..] != [85, 170] {
                return Err("EBR signature");
            }
            let (kind, off, count) = entry(&e, 0);
            if off == 0 || kind == 0 || extended(kind) {
                return Err("logical partition");
            }
            out.push(
                Part {
                    id,
                    uuid: alloc::format!("{:08x}-{id:02x}", u32le(&m, 440)),
                    start: at + off,
                    count,
                    label: alloc::format!("type={kind:02x}"),
                },
                end,
            )?;
            let (next, off, _) = entry(&e, 1);
            if next == 0 {
                return Ok(out);
            }
            if !extended(next) || base + off >= end || base + off <= at {
                return Err("EBR chain");
            }
            at = base + off;
        }
        return Err("too many EBRs");
    }
    Ok(out)
}
fn capacity(d: &Disk) -> Result<u64> {
    d.blocks
        .filter(|n| *n > 0 && *n <= 1 << 32)
        .ok_or("unsupported disk capacity")
}
pub struct Volume {
    disk: Disk,
    start: u64,
    pub bytes: u64,
    cache: [u8; 512],
    cached: Option<u64>,
}
impl Volume {
    pub fn open(mut disk: Disk, id: usize) -> Result<Self> {
        let (start, count) = if id == 0 {
            (0, capacity(&disk)?)
        } else {
            let p = scan(&mut disk)?
                .parts
                .into_iter()
                .find(|p| p.id == id)
                .ok_or("partition missing")?;
            (p.start, p.count)
        };
        Self::bounded(disk, start, count)
    }
    pub(super) fn from_part(disk: Disk, p: &Part) -> Result<Self> {
        Self::bounded(disk, p.start, p.count)
    }
    fn bounded(disk: Disk, start: u64, count: u64) -> Result<Self> {
        if start.checked_add(count).ok_or("disk overflow")? > capacity(&disk)? {
            return Err("disk changed");
        }
        Ok(Self {
            disk,
            start,
            bytes: count * 512,
            cache: [0; 512],
            cached: None,
        })
    }
    pub fn write_sector(&mut self, off: u64, data: &[u8; 512]) -> Res {
        if !off.is_multiple_of(512) || off >= self.bytes {
            return Err("partition write bounds");
        }
        self.cached = None;
        self.disk.write_sector(self.start + off / 512, data)
    }
    pub fn read_at(&mut self, mut off: u64, mut buf: &mut [u8]) -> Result<()> {
        if off > self.bytes || buf.len() as u64 > self.bytes - off {
            return Err("partition read bounds");
        }
        while !buf.is_empty() {
            let lba = self.start + off / 512;
            let pos = (off % 512) as usize;
            let n = (512 - pos).min(buf.len());
            if n == 512 {
                self.disk
                    .read_sector(lba, (&mut buf[..512]).try_into().unwrap())?;
            } else {
                if self.cached != Some(lba) {
                    self.disk.read_sector(lba, &mut self.cache)?;
                    self.cached = Some(lba)
                }
                buf[..n].copy_from_slice(&self.cache[pos..pos + n]);
            }
            buf = &mut buf[n..];
            off += n as u64;
        }
        Ok(())
    }
}

pub fn query(
    dm: &mut Model,
    env: &mut crate::env::Env,
    mut args: core::str::SplitAsciiWhitespace,
) -> Res {
    let what = next(&mut args)?;
    let kind = next(&mut args)?;
    let spec = next(&mut args)?;
    let (unit, part) = spec.split_once(':').unwrap_or((spec, ""));
    let table = scan(&mut dm.block(kind, num(unit)?)?)?;
    if what == "list" {
        table.print();
        return Ok(());
    }
    let id = num(if part.is_empty() {
        next(&mut args)?
    } else {
        part
    })?;
    let p = table
        .parts
        .iter()
        .find(|p| p.id == id)
        .ok_or("partition missing")?;
    let value = match what {
        "uuid" => p.uuid.clone(),
        "start" => alloc::format!("{:x}", p.start),
        "size" => alloc::format!("{:x}", p.count),
        "name" => p.label.clone(),
        _ => return Err("part list|start|size|name|uuid"),
    };
    if let Some(key) = args.next() {
        env.set(key, &value)?
    } else {
        say!("{}", value)
    }
    Ok(())
}
