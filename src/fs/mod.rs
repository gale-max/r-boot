//! FAT32 and ext4 commands over the block uclass. No persistent disk handles.
mod ext;
mod fat;
pub mod partition;
pub mod standard;
pub mod write;
use crate::{bsp, dm::Model, drivers::block::Disk, memory::lmb, num, range, say, Res};
use alloc::boxed::Box;
use partition::Volume;
type Result<T> = core::result::Result<T, &'static str>;
fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
trait FileSystem {
    fn list(&mut self, path: &str) -> Res;
    fn len(&mut self, path: &str) -> Result<usize>;
    fn read(&mut self, path: &str, out: &mut [u8]) -> Res;
}
fn mount(mut v: Volume) -> Result<(&'static str, Box<dyn FileSystem>)> {
    let mut head = [0; 512];
    v.read_at(0, &mut head)?;
    if head[510..] == [85, 170] && u16le(&head, 11) == 512 && u16le(&head, 22) == 0 {
        return Ok(("fat32", Box::new(fat::Fat::mount(v)?)));
    }
    let mut sig = [0; 2];
    v.read_at(1024 + 56, &mut sig)?;
    if sig == [0x53, 0xef] {
        return Ok(("ext4", Box::new(ext::mount(v)?)));
    }
    Err("unknown filesystem")
}
fn load(fs: &mut dyn FileSystem, path: &str, addr: usize) -> Result<usize> {
    let len = fs.len(path)?;
    range(addr, len)?;
    // The monitor is single-threaded. The checked range excludes all live
    // firmware, allocator and DMA pages. Stream directly into destination RAM.
    let out = unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len) };
    fs.read(path, out)?;
    say!("{} {} bytes at {:x}", path, len, addr);
    Ok(len)
}
fn next<'a>(args: &mut core::str::SplitAsciiWhitespace<'a>) -> Result<&'a str> {
    args.next().ok_or("missing argument")
}
pub fn command(
    dm: &mut Model,
    op: &str,
    mut args: core::str::SplitAsciiWhitespace,
    cmdline: Option<&str>,
    output: Option<&mut crate::env::Env>,
) -> Res {
    let kind = next(&mut args)?;
    let spec = next(&mut args)?;
    let (unit, part) = spec.split_once(':').unwrap_or((spec, "1"));
    let d = dm.block(kind, num(unit)?)?;
    let (name, mut fs) = mount(Volume::open(d, num(part)?)?)?;
    let op = match op {
        "fatls" | "fatload" if name != "fat32" => return Err("expected FAT32"),
        "ext4ls" | "ext4load" if name != "ext4" => return Err("expected ext4"),
        "fatls" | "ext4ls" => "ls",
        "fatload" | "ext4load" => "load",
        other => other,
    };
    match op {
        "fstype" => say!("{}", name),
        "ls" => {
            let path = args.collect::<alloc::vec::Vec<_>>().join(" ");
            fs.list(if path.is_empty() { "/" } else { &path })?
        }
        "size" => {
            let path = args.collect::<alloc::vec::Vec<_>>().join(" ");
            say!("size {:x}", fs.len(&path)?)
        }
        "load" => {
            let addr = num(next(&mut args)?)?;
            let path = args.collect::<alloc::vec::Vec<_>>().join(" ");
            if path.is_empty() {
                return Err("missing path");
            }
            let len = load(&mut *fs, &path, addr)?;
            if let Some(env) = output {
                env.loaded(addr, len)?
            }
        }
        "diskboot" => {
            let path = args.next().unwrap_or("/boot/Image");
            let explicit = args.next();
            if args.next().is_some() {
                return Err("diskboot arguments");
            }
            say!("diskboot {} {}:{} {}", kind, unit, part, name);
            return boot_files(dm, fs, path, explicit, cmdline);
        }
        _ => return Err("filesystem command"),
    }
    Ok(())
}

fn boot_files(
    dm: &mut Model,
    mut fs: Box<dyn FileSystem>,
    path: &str,
    explicit: Option<&str>,
    cmdline: Option<&str>,
) -> Res {
    let init = explicit.unwrap_or("/boot/initrd");
    let n = fs.len(path)?;
    if n < 64 {
        return Err("short Image");
    }
    let mut header = [0; 64];
    fs.read(path, &mut header)?;
    if header.starts_with(&[31, 139]) || header.starts_with(&[0xd0, 0x0d, 0xfe, 0xed]) {
        let mut end = bsp::memory_end();
        let rd = if header[0] == 31 && init != "-" {
            let len = fs.len(init)?;
            end = lmb::find(len, 4096, bsp::LOAD, end)?;
            load(&mut *fs, init, end)?;
            Some((end, len))
        } else {
            if header[0] != 31 && explicit.is_some() && init != "-" {
                return Err("FIT selects its own ramdisk");
            }
            None
        };
        let addr = lmb::find(n, 4096, bsp::LOAD, end)?;
        load(&mut *fs, path, addr)?;
        drop(fs);
        return crate::image::boot_with_initrd(dm, addr, n, rd, cmdline);
    }
    if &header[56..60] != b"ARMd" {
        return Err("Image magic");
    }
    let offset = u64le(&header, 8) as usize;
    let size = u64le(&header, 16) as usize;
    if size < 64 || offset >= 0x200000 || offset & 7 != 0 {
        return Err("Image layout");
    }
    let span = size.max(n);
    let base = lmb::first_fit(span.checked_add(offset).ok_or("Image overflow")?, 0x200000)?;
    let addr = base + offset;
    let ramdisk = if init == "-" {
        None
    } else {
        let len = fs.len(init)?;
        let p = lmb::find(len, 4096, addr + span, bsp::memory_end())
            .or_else(|_| lmb::find(len, 4096, bsp::LOAD, base))?;
        Some((p, len))
    };

    load(&mut *fs, path, addr)?;
    if let Some((p, _)) = ramdisk {
        load(&mut *fs, init, p)?;
    }
    // Close queues and return all DMA pages before transferring control.
    drop(fs);
    crate::boot::launch(dm, addr, ramdisk, cmdline)
}
