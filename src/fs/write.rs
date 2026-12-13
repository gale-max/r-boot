//! Stage filesystem changes at sector granularity. An unsuccessful filesystem
//! operation never reaches the medium. Media errors get best-effort undo.
use super::*;
use alloc::{collections::BTreeMap, rc::Rc};
use core::cell::RefCell;
use fatfs::{Read, Seek, SeekFrom, Write};
type Sector = [u8; 512];
const MAX_DIRTY: usize = 1536;
struct Transaction {
    volume: Volume,
    dirty: BTreeMap<u64, Box<(Sector, Sector)>>,
}
impl Transaction {
    fn bounds(&self, pos: u64, len: usize) -> Res {
        if pos
            .checked_add(len as u64)
            .is_none_or(|end| end > self.volume.bytes)
        {
            return Err("partition bounds");
        }
        Ok(())
    }
    fn read(&mut self, mut pos: u64, mut out: &mut [u8]) -> Res {
        self.bounds(pos, out.len())?;
        while !out.is_empty() {
            let i = (pos % 512) as usize;
            let n = out.len().min(512 - i);
            if let Some(pair) = self.dirty.get(&(pos - i as u64)) {
                out[..n].copy_from_slice(&pair.1[i..i + n]);
            } else {
                self.volume.read_at(pos, &mut out[..n])?
            }
            pos += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }
    fn stage(&mut self, mut pos: u64, mut src: &[u8]) -> Res {
        self.bounds(pos, src.len())?;
        while !src.is_empty() {
            let i = (pos % 512) as usize;
            let addr = pos - i as u64;
            let n = src.len().min(512 - i);
            let full = self.dirty.len() >= MAX_DIRTY;
            let pair = match self.dirty.entry(addr) {
                alloc::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                alloc::collections::btree_map::Entry::Vacant(e) => {
                    if full {
                        return Err("write staging full");
                    }
                    let mut b = [0; 512];
                    self.volume.read_at(addr, &mut b)?;
                    e.insert(Box::new((b, b)))
                }
            };
            pair.1[i..i + n].copy_from_slice(&src[..n]);
            pos += n as u64;
            src = &src[n..];
        }
        Ok(())
    }
    fn commit(&mut self) -> Res {
        for (&off, pair) in &self.dirty {
            if pair.0 == pair.1 {
                continue;
            }
            let mut check = [0; 512];
            if self
                .volume
                .write_sector(off, &pair.1)
                .and_then(|_| self.volume.read_at(off, &mut check))
                .is_err()
                || check != pair.1
            {
                let mut ok = true;
                for (&addr, old) in self.dirty.range(..=off).rev() {
                    ok &= self.volume.write_sector(addr, &old.0).is_ok();
                }
                return Err(if ok {
                    "write failed, undo issued"
                } else {
                    "write and undo failed"
                });
            }
        }
        Ok(())
    }
}
#[derive(Clone)]
struct Device(Rc<RefCell<Transaction>>, u64);
#[derive(Debug)]
struct Io;
impl core::fmt::Display for Io {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("disk I/O")
    }
}
impl core::error::Error for Io {}
impl fatfs::IoError for Io {
    fn is_interrupted(&self) -> bool {
        false
    }
    fn new_unexpected_eof_error() -> Self {
        Io
    }
    fn new_write_zero_error() -> Self {
        Io
    }
}
impl fatfs::IoBase for Device {
    type Error = Io;
}
impl Seek for Device {
    fn seek(&mut self, from: SeekFrom) -> core::result::Result<u64, Io> {
        let end = self.0.borrow().volume.bytes;
        let pos = match from {
            SeekFrom::Start(v) => Some(v),
            SeekFrom::End(n) => end.checked_add_signed(n),
            SeekFrom::Current(n) => self.1.checked_add_signed(n),
        }
        .filter(|&v| v <= end)
        .ok_or(Io)?;
        self.1 = pos;
        Ok(pos)
    }
}
impl Read for Device {
    fn read(&mut self, b: &mut [u8]) -> core::result::Result<usize, Io> {
        let n = b
            .len()
            .min((self.0.borrow().volume.bytes - self.1) as usize);
        self.0
            .borrow_mut()
            .read(self.1, &mut b[..n])
            .map_err(|_| Io)?;
        self.1 += n as u64;
        Ok(n)
    }
}
impl Write for Device {
    fn write(&mut self, b: &[u8]) -> core::result::Result<usize, Io> {
        self.0.borrow_mut().stage(self.1, b).map_err(|_| Io)?;
        self.1 += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> core::result::Result<(), Io> {
        Ok(())
    }
}
type IoResult = core::result::Result<(), Box<dyn core::error::Error + Send + Sync>>;
impl ext4plus::Ext4Read for Device {
    fn read(&self, p: u64, b: &mut [u8]) -> IoResult {
        self.0
            .borrow_mut()
            .read(p, b)
            .map_err(|_| Box::new(Io) as _)
    }
}
impl ext4plus::Ext4Write for Device {
    fn write(&self, p: u64, b: &[u8]) -> IoResult {
        self.0
            .borrow_mut()
            .stage(p, b)
            .map_err(|_| Box::new(Io) as _)
    }
}
fn ext(
    dev: Device,
    path: &str,
    data: &[u8],
) -> core::result::Result<(), ext4plus::error::Ext4Error> {
    use ext4plus::error::Ext4Error::MalformedPath;
    use ext4plus::{
        dir::Dir,
        file::File,
        inode::{InodeCreationOptions, InodeFlags, InodeMode},
        Ext4, FileType, FollowSymlinks,
    };
    let fs = Ext4::load_with_writer(Box::new(dev.clone()), Some(Box::new(dev)))?;
    let mut file = if fs.exists(path)? {
        let inode = fs.path_to_inode(
            path.try_into().map_err(|_| MalformedPath)?,
            FollowSymlinks::ExcludeFinalComponent,
        )?;
        if inode.file_type() != FileType::Regular || inode.flags().contains(InodeFlags::IMMUTABLE) {
            return Err(MalformedPath);
        }
        let mut f = File::open_inode(&fs, inode)?;
        f.truncate(0)?;
        f
    } else {
        let (parent, name) = path.rsplit_once('/').ok_or(MalformedPath)?;
        let parent = if parent.is_empty() { "/" } else { parent };
        let inode = fs.path_to_inode(
            parent.try_into().map_err(|_| MalformedPath)?,
            FollowSymlinks::All,
        )?;
        let mut dir = Dir::open_inode(&fs, inode)?;
        let mut inode = fs.create_inode(InodeCreationOptions {
            file_type: FileType::Regular,
            mode: InodeMode::from_bits_retain(0o100644),
            uid: 0,
            gid: 0,
            time: Default::default(),
            flags: InodeFlags::empty(),
        })?;
        dir.link(name.try_into().map_err(|_| MalformedPath)?, &mut inode)?;
        File::open_inode(&fs, inode)?
    };
    if file.write_bytes(data)? != data.len() {
        return Err(MalformedPath);
    }
    Ok(())
}
fn fat(dev: Device, path: &str, data: &[u8]) -> core::result::Result<(), fatfs::Error<Io>> {
    let fs = fatfs::FileSystem::<Device>::new(dev, fatfs::FsOptions::new())?;
    {
        let mut f = fs.root_dir().create_file(path.trim_start_matches('/'))?;
        f.truncate()?;
        f.write_all(data)?;
        f.flush()?;
    }
    fs.unmount()
}
pub fn command(dm: &mut Model, op: &str, mut a: core::str::SplitAsciiWhitespace) -> Res {
    let kind = next(&mut a)?;
    let spec = next(&mut a)?;
    let (id, part) = spec.split_once(':').unwrap_or((spec, "1"));
    let addr = num(next(&mut a)?)?;
    let mut fields = a.collect::<alloc::vec::Vec<_>>();
    let len = num(fields.pop().ok_or("missing length")?)?;
    let path = fields.join(" ");
    if !path.starts_with('/')
        || path[1..]
            .split('/')
            .any(|x| matches!(x, "" | "." | "..") || x.len() > 255)
        || path.contains('\0')
    {
        return Err("absolute file path required");
    }
    if len > 512 * 1024 {
        return Err("write limit 512 KiB");
    }
    range(addr, len)?;
    let data = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    let mut volume = Volume::open(dm.block(kind, num(id)?)?, num(part)?)?;
    let mut h = [0; 2048];
    volume.read_at(0, &mut h)?;
    let is_fat = h[510..512] == [85, 170] && u16le(&h, 11) == 512 && u16le(&h, 22) == 0;
    let is_ext = u16le(&h, 1080) == 0xef53;
    let dev = Device(
        Rc::new(RefCell::new(Transaction {
            volume,
            dirty: BTreeMap::new(),
        })),
        0,
    );
    if is_fat && !is_ext && op != "ext4write" {
        fat(dev.clone(), &path, data).map_err(|e| {
            say!("fat: {:?}", e);
            "fat write"
        })?;
    } else if is_ext && !is_fat && op != "fatwrite" {
        if u32le(&h, 1048) != 2 || u16le(&h, 1082) != 1 || u32le(&h, 1120) & 4 != 0 {
            return Err("need clean 4 KiB ext4");
        }
        ext(dev.clone(), &path, data).map_err(|e| {
            say!("ext4: {}", e);
            "ext4 write"
        })?;
    } else {
        return Err("filesystem mismatch");
    }
    dev.0.borrow_mut().commit()?;
    say!("{} bytes written to {}", len, path);
    Ok(())
}
