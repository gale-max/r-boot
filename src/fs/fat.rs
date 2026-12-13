//! Read-only FAT32, including fragmented chains and UTF-16 VFAT names.
use super::*;
use alloc::string::String;
struct Entry {
    name: String,
    alias: String,
    first: u32,
    size: usize,
    dir: bool,
}
pub struct Fat {
    volume: Volume,
    fat: u64,
    data: u64,
    root: u32,
    cluster: u64,
    count: u32,
}
impl Fat {
    pub fn mount(mut volume: Volume) -> Result<Self> {
        let mut b = [0; 512];
        volume.read_at(0, &mut b)?;
        let reserved = u16le(&b, 14) as u64;
        let copies = b[16] as u64;
        let fat = u32le(&b, 36) as u64;
        let total = u32le(&b, 32) as u64;
        let spc = b[13] as u64;
        let root = u32le(&b, 44);
        let data = reserved + copies * fat;
        let active = if b[40] & 128 != 0 {
            (b[40] & 15) as u64
        } else {
            0
        };
        if u16le(&b, 11) != 512
            || b[510..] != [85, 170]
            || u16le(&b, 17) != 0
            || u16le(&b, 22) != 0
            || reserved == 0
            || active >= copies
            || !spc.is_power_of_two()
            || total <= data
            || total * 512 > volume.bytes
        {
            return Err("FAT32 BPB");
        }
        let count = (total - data) / spc;
        if !(65525..0xffffff5).contains(&count)
            || fat * 128 < count + 2
            || root < 2
            || root as u64 >= count + 2
        {
            return Err("FAT32 geometry");
        }
        Ok(Self {
            volume,
            fat: (reserved + active * fat) * 512,
            data: data * 512,
            cluster: spc * 512,
            root,
            count: count as u32,
        })
    }
    fn addr(&self, c: u32) -> Result<u64> {
        if c < 2 || c >= self.count + 2 {
            return Err("FAT cluster");
        }
        Ok(self.data + (c - 2) as u64 * self.cluster)
    }
    fn next(&mut self, c: u32) -> Result<Option<u32>> {
        let mut v = [0; 4];
        self.volume.read_at(self.fat + c as u64 * 4, &mut v)?;
        let val = u32::from_le_bytes(v) & 0xfffffff;
        if val >= 0xffffff8 {
            return Ok(None);
        }
        self.addr(val)?;
        Ok(Some(val))
    }
    fn walk(&mut self, mut c: u32, mut visitor: impl FnMut(Entry) -> bool) -> Result<()> {
        let mut long = [0xffffu16; 260];
        let mut order = 0;
        let mut sum = 0;
        let mut valid = false;
        let mut sector = [0u8; 512];
        for _ in 0..self.count.min(65536) {
            let base = self.addr(c)?;
            for i in 0..self.cluster / 512 {
                self.volume.read_at(base + i * 512, &mut sector)?;
                for item in sector.chunks_exact(32) {
                    if item[0] == 0 {
                        return Ok(());
                    }
                    if item[0] == 0xe5 {
                        valid = false;
                        continue;
                    }
                    if item[11] == 15 {
                        let idx = item[0] & 63;
                        if item[0] & 64 != 0 {
                            long.fill(0xffff);
                            sum = item[13];
                            order = idx;
                            valid = true
                        }
                        if !valid || idx != order || idx == 0 || idx > 20 || sum != item[13] {
                            valid = false;
                            continue;
                        }
                        for (j, k) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
                            .iter()
                            .enumerate()
                        {
                            long[(idx as usize - 1) * 13 + j] = u16le(item, *k)
                        }
                        order -= 1;
                        continue;
                    }
                    let good = valid
                        && order == 0
                        && item[..11]
                            .iter()
                            .fold(0u8, |s, v| s.rotate_right(1).wrapping_add(*v))
                            == sum;
                    valid = false;
                    if item[11] & 8 != 0 {
                        continue;
                    }
                    let mut alias = String::from(String::from_utf8_lossy(&item[..8]).trim_end());
                    let ext = String::from_utf8_lossy(&item[8..11]);
                    if !ext.trim_end().is_empty() {
                        alias.push('.');
                        alias.push_str(ext.trim_end())
                    }
                    let name = if good {
                        let end = long
                            .iter()
                            .position(|v| *v == 0 || *v == 0xffff)
                            .unwrap_or(260);
                        String::from_utf16_lossy(&long[..end])
                    } else {
                        alias.clone()
                    };
                    let first = ((u16le(item, 20) as u32) << 16) | u16le(item, 26) as u32;
                    if visitor(Entry {
                        name,
                        alias,
                        first,
                        size: u32le(item, 28) as usize,
                        dir: item[11] & 16 != 0,
                    }) {
                        return Ok(());
                    }
                }
            }
            let Some(next) = self.next(c)? else {
                return Ok(());
            };
            c = next
        }
        Err("FAT directory chain")
    }
    fn lookup(&mut self, path: &str) -> Result<Entry> {
        let mut cur = Entry {
            name: String::new(),
            alias: String::new(),
            first: self.root,
            size: 0,
            dir: true,
        };
        for component in path.split('/').filter(|s| !s.is_empty() && *s != ".") {
            if component == ".." || !cur.dir {
                return Err("invalid path");
            }
            let mut found = None;
            self.walk(cur.first, |e| {
                if e.name.eq_ignore_ascii_case(component) || e.alias.eq_ignore_ascii_case(component)
                {
                    found = Some(e);
                    true
                } else {
                    false
                }
            })?;
            cur = found.ok_or("file missing")?;
        }
        Ok(cur)
    }
}
impl FileSystem for Fat {
    fn list(&mut self, path: &str) -> Result<()> {
        let d = self.lookup(path)?;
        if !d.dir {
            return Err("not a directory");
        }
        self.walk(d.first, |e| {
            say!("{} {:10} {}", if e.dir { "d" } else { "-" }, e.size, e.name);
            false
        })
    }
    fn len(&mut self, path: &str) -> Result<usize> {
        let f = self.lookup(path)?;
        if f.dir {
            return Err("directory");
        }
        Ok(f.size)
    }
    fn read(&mut self, path: &str, mut out: &mut [u8]) -> Result<()> {
        let f = self.lookup(path)?;
        if f.dir || f.size < out.len() {
            return Err("FAT size");
        }
        let whole = out.len() == f.size;
        let mut c = f.first;
        while !out.is_empty() {
            let n = out.len().min(self.cluster as usize);
            let addr = self.addr(c)?;
            self.volume.read_at(addr, &mut out[..n])?;
            out = &mut out[n..];
            let next = self.next(c)?;
            if out.is_empty() {
                if whole && next.is_some() {
                    return Err("FAT excess chain");
                }
                break;
            }
            c = next.ok_or("FAT short chain")?;
        }
        Ok(())
    }
}
