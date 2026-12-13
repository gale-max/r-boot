//! Runtime calls use only fixed storage in the resident firmware mapping.
//! One CPU, serialized EFI callers, no monitor allocator or DMA dependencies.
mod nv;
use super::{header, trust, unsupported};
use crate::bsp;
use core::{cell::UnsafeCell, ptr};
const ERROR: usize = 1 << 63;
const INVALID: usize = ERROR | 2;
const SMALL: usize = ERROR | 5;
const MISS: usize = ERROR | 14;
const CAP: usize = 4096;
const N: usize = 16;
const GLOBAL: [u64; 2] = [0x11d293ca8be4df61, 0x8c2b0398e0000daa];
#[derive(Clone, Copy)]
struct Var {
    id: [u64; 2],
    name: [u16; 64],
    attr: u32,
    len: usize,
    data: [u8; CAP],
    fixed: bool,
}
const EMPTY: Var = Var {
    id: [0; 2],
    name: [0; 64],
    attr: 0,
    len: 0,
    data: [0; CAP],
    fixed: false,
};
struct Data {
    rt: [usize; 17],
    st: usize,
    base: usize,
    virt: usize,
    epoch: u64,
    start: u64,
    vars: [Var; N],
    high: u32,
    flash: usize,
    next: usize,
    seq: u32,
    stamps: [u64; 4],
    scratch: nv::Scratch,
    exited: bool,
}
struct Shared(UnsafeCell<Data>);
unsafe impl Sync for Shared {}
static STORE: Shared = Shared(UnsafeCell::new(Data {
    rt: [0; 17],
    st: 0,
    base: bsp::TEXT,
    virt: 0,
    epoch: 0,
    start: 0,
    vars: [EMPTY; N],
    high: 0,
    flash: 0,
    next: 0,
    seq: 0,
    stamps: [0; 4],
    scratch: nv::Scratch::new(),
    exited: false,
}));
fn data() -> &'static mut Data {
    unsafe { &mut *STORE.0.get() }
}
fn seconds() -> u64 {
    let count: u64;
    let freq: u64;
    unsafe { core::arch::asm!("mrs {},cntpct_el0","mrs {},cntfrq_el0",out(reg)count,out(reg)freq) }
    count / freq
}
fn leap(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}
pub(super) fn days(year: u32, m: u32) -> u32 {
    match m {
        2 => 28 + u32::from(leap(year)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
#[repr(C)]
struct Time {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    min: u8,
    sec: u8,
    pad: u8,
    ns: u32,
    zone: i16,
    daylight: u8,
    reserved: u8,
}
extern "efiapi" fn get_time(t: *mut Time, caps: *mut u32) -> usize {
    if t.is_null() {
        return INVALID;
    }
    let s = data();
    let secs = s.epoch + seconds().saturating_sub(s.start);
    let mut d = (secs / 86400) as u32;
    let mut year = 1970;
    let mut month = 1;
    while d >= 365 + u32::from(leap(year)) {
        d -= 365 + u32::from(leap(year));
        year += 1
    }
    while d >= days(year, month) {
        d -= days(year, month);
        month += 1
    }
    unsafe {
        t.write(Time {
            year: year as u16,
            month: month as u8,
            day: d as u8 + 1,
            hour: (secs / 3600 % 24) as u8,
            min: (secs / 60 % 60) as u8,
            sec: (secs % 60) as u8,
            pad: 0,
            ns: 0,
            zone: 0,
            daylight: 0,
            reserved: 0,
        });
        if !caps.is_null() {
            caps.write(1);
            caps.add(1).write(0);
            caps.add(2).cast::<u8>().write(0)
        }
    }
    0
}
extern "efiapi" fn set_time(t: *const Time) -> usize {
    if t.is_null() {
        return INVALID;
    }
    let t = unsafe { &*t };
    let y = t.year as u32;
    let m = t.month as u32;
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || t.day == 0
        || t.day as u32 > days(y, m)
        || t.hour > 23
        || t.min > 59
        || t.sec > 59
        || t.ns >= 1000000000
    {
        return INVALID;
    }
    let mut d = t.day as u64 - 1;
    for i in 1970..y {
        d += 365 + u64::from(leap(i))
    }
    for i in 1..m {
        d += days(y, i) as u64
    }
    let s = data();
    s.epoch = d * 86400 + t.hour as u64 * 3600 + t.min as u64 * 60 + t.sec as u64;
    s.start = seconds();
    0
}
fn name(p: *const u16, n: usize) -> Option<[u16; 64]> {
    if p.is_null() {
        return None;
    }
    let mut out = [0; 64];
    for (i, v) in out.iter_mut().enumerate().take(n) {
        *v = unsafe { p.add(i).read_unaligned() };
        if *v == 0 {
            return Some(out);
        }
    }
    None
}
extern "efiapi" fn get(
    p: *const u16,
    g: *const [u64; 2],
    attr: *mut u32,
    n: *mut usize,
    b: *mut u8,
) -> usize {
    if g.is_null() || n.is_null() {
        return INVALID;
    }
    let Some(k) = name(p, 64) else { return INVALID };
    let id = unsafe { g.read_unaligned() };
    let Some(v) = data()
        .vars
        .iter()
        .find(|v| v.len != 0 && v.id == id && v.name == k)
    else {
        return MISS;
    };
    unsafe {
        let old = n.read();
        n.write(v.len);
        if !attr.is_null() {
            attr.write(v.attr)
        }
        if old < v.len {
            return SMALL;
        }
        if b.is_null() {
            return INVALID;
        }
        ptr::copy_nonoverlapping(v.data.as_ptr(), b, v.len)
    }
    0
}
extern "efiapi" fn next(n: *mut usize, p: *mut u16, g: *mut [u64; 2]) -> usize {
    if g.is_null() || n.is_null() {
        return INVALID;
    }
    let size = unsafe { n.read() };
    let Some(k) = name(p, size / 2) else {
        return INVALID;
    };
    let s = data();
    let mut after = k[0] == 0;
    for v in &s.vars {
        if v.len == 0 {
            continue;
        }
        if !after {
            after = v.name == k && v.id == unsafe { g.read_unaligned() };
            continue;
        }
        let len = v.name.iter().position(|x| *x == 0).unwrap_or(63) + 1;
        unsafe {
            n.write(len * 2);
            if size < len * 2 {
                return SMALL;
            }
            ptr::copy_nonoverlapping(v.name.as_ptr(), p, len);
            g.write_unaligned(v.id)
        }
        return 0;
    }
    MISS
}
extern "efiapi" fn set(
    p: *const u16,
    g: *const [u64; 2],
    attr: u32,
    n: usize,
    b: *const u8,
) -> usize {
    if g.is_null() || n > 16384 || (n != 0 && b.is_null()) {
        return INVALID;
    }
    let Some(k) = name(p, 64) else { return INVALID };
    if k[0] == 0 {
        return INVALID;
    }
    let id = unsafe { g.read_unaligned() };
    let input = if n == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(b, n) }
    };
    set_value(data(), id, k, attr, input)
}
fn set_value(s: &mut Data, id: [u64; 2], k: [u16; 64], attr: u32, input: &[u8]) -> usize {
    let old = s
        .vars
        .iter()
        .position(|v| v.len != 0 && v.id == id && v.name == k);
    if old.is_some_and(|i| s.vars[i].fixed) {
        return ERROR | 8;
    }
    let mut val = input;
    let mut stamps = s.stamps;
    let pos = if let Some(i) = trust::index(id, &k) {
        if s.exited || !(attr == 39 || (attr == 103 && i != 0)) {
            return ERROR | 26;
        }
        let Some((stamp, bytes)) = trust::update(i, attr, input, s.stamps[i], databases(s)) else {
            return ERROR | 26;
        };
        stamps[i] = stamp;
        val = bytes;
        Some(3 + i)
    } else {
        if !matches!(attr, 0 | 6 | 7 | 70 | 71) {
            return unsupported();
        }
        if let Some(i) = old {
            if attr != 0 && attr & !64 != s.vars[i].attr {
                return INVALID;
            }
        }
        old.or_else(|| (7..N).find(|&i| s.vars[i].len == 0))
    };
    let Some(i) = pos else { return ERROR | 9 };
    if val.is_empty() && attr & 64 != 0 {
        return 0;
    }
    if (attr == 0 || val.is_empty()) && old.is_none() {
        return MISS;
    }
    let v = &mut s.vars[i];
    let off = if attr & 64 == 0 { 0 } else { v.len };
    if val.len() + off > CAP {
        return ERROR | 9;
    }
    let backup = *v;
    let prior = s.stamps;
    s.stamps = stamps;
    v.len = if attr == 0 { 0 } else { off + val.len() };
    v.id = id;
    v.name = k;
    v.attr = attr & !64;
    v.data[off..off + val.len()].copy_from_slice(val);
    if (backup.attr | attr) & 1 != 0 && nv::commit(s).is_err() {
        s.vars[i] = backup;
        s.stamps = prior;
        return ERROR | 7;
    }
    status(s);
    0
}
fn databases(s: &Data) -> [&[u8]; 4] {
    core::array::from_fn(|i| {
        let v = &s.vars[i + 3];
        &v.data[..v.len]
    })
}
fn status(s: &mut Data) {
    let active = s.vars[3].len != 0;
    s.vars[0].data[0] = active as u8;
    s.vars[1].data[0] = (!active) as u8;
}
pub(crate) fn active() -> bool {
    data().vars[3].len != 0
}
pub(super) fn verify(src: &[u8]) -> super::Result<&[u8]> {
    if active() {
        let db = databases(data());
        trust::image(src, db[2], db[3])?;
        Ok(src)
    } else {
        crate::image::authenticate_pe(src)
    }
}
pub(super) fn flash() -> Option<usize> {
    (data().flash != 0).then_some(nv::BASE)
}
pub(super) fn exit() {
    data().exited = true
}
pub(crate) fn command(mut args: core::str::SplitAsciiWhitespace) -> crate::Res {
    use crate::say;
    let s = data();
    match args.next().unwrap_or("status") {
        "status" => {
            say!(
                "secure boot {} UEFI SecureBoot={} SetupMode={} generation={}",
                if cfg!(CONFIG_SECURE_BOOT) {
                    "enforced"
                } else {
                    "development"
                },
                s.vars[0].data[0],
                s.vars[1].data[0],
                s.seq
            );
            for (i, key) in trust::KEYS.iter().enumerate() {
                say!("{} {} bytes", key, s.vars[i + 3].len)
            }
            Ok(())
        }
        op @ ("update" | "append") => {
            let name = args.next().ok_or("key")?;
            let i = trust::KEYS.iter().position(|x| *x == name).ok_or("key")?;
            let p = crate::num(args.next().ok_or("address")?)?;
            let n = crate::num(args.next().ok_or("length")?)?;
            crate::range(p, n)?;
            if n > 16384 {
                return Err("authentication size");
            }
            let mut k = [0u16; 64];
            for (x, c) in k.iter_mut().zip(name.encode_utf16()) {
                *x = c
            }
            let result = set_value(
                s,
                trust::guid(i),
                k,
                if op == "append" { 103 } else { 39 },
                unsafe { core::slice::from_raw_parts(p as *const u8, n) },
            );
            match result {
                0 => {
                    say!("{} updated generation={}", name, s.seq);
                    Ok(())
                }
                x if x == ERROR | 7 => Err("EFI persistence failed"),
                _ => Err("EFI authentication rejected"),
            }
        }
        _ => Err("secureboot status|update|append"),
    }
}
extern "efiapi" fn query(attr: u32, cap: *mut u64, left: *mut u64, size: *mut u64) -> usize {
    if cap.is_null() || left.is_null() || size.is_null() {
        return INVALID;
    }
    if !matches!(attr, 6 | 7 | 39) || (attr != 6 && data().flash == 0) {
        return unsupported();
    }
    let v = &data().vars[if attr == 39 { 3..7 } else { 7..N }];
    unsafe {
        cap.write((v.iter().filter(|x| !x.fixed).count() * CAP) as u64);
        left.write((v.iter().filter(|x| x.len == 0).count() * CAP) as u64);
        size.write(CAP as u64)
    }
    0
}
extern "efiapi" fn high(out: *mut u32) -> usize {
    if out.is_null() {
        return INVALID;
    }
    let s = data();
    s.high = s.high.wrapping_add(1);
    unsafe { out.write(s.high) }
    0
}
extern "efiapi" fn reset(kind: u32, _status: usize, _size: usize, _data: usize) -> ! {
    if kind == 2 {
        bsp::poweroff()
    }
    bsp::reset()
}
extern "efiapi" fn convert(flags: usize, p: *mut usize) -> usize {
    if p.is_null() {
        return INVALID;
    }
    let addr = unsafe { p.read() };
    if addr == 0 && flags & 1 != 0 {
        return 0;
    }
    let s = data();
    if s.virt != 0 && s.flash != 0 && addr.wrapping_sub(nv::BASE) < 0x80000 {
        unsafe { p.write(s.flash + (addr - nv::BASE)) };
        return 0;
    }
    if s.virt == 0 || addr.wrapping_sub(s.base) >= 0x200000 {
        return MISS;
    }
    unsafe { p.write(s.virt + addr - s.base) }
    0
}
extern "efiapi" fn virtual_map(n: usize, stride: usize, ver: u32, map: *const u8) -> usize {
    if stride < 40 || !n.is_multiple_of(stride) || ver != 1 || map.is_null() {
        return INVALID;
    }
    let s = data();
    if s.virt != 0 {
        return unsupported();
    }
    let mut found = 0;
    if s.flash != 0 {
        for i in (0..n).step_by(stride) {
            let d = unsafe { map.add(i).cast::<usize>() };
            let f = |j| unsafe { d.add(j).read_unaligned() };
            if f(1) == nv::BASE && f(3) == 128 && f(4) >> 63 != 0 {
                found = f(2)
            }
        }
        if found == 0 || found & 4095 != 0 || found.checked_add(0x80000).is_none() {
            return INVALID;
        }
    }
    for i in (0..n).step_by(stride) {
        let d = unsafe { map.add(i).cast::<usize>() };
        let f = |j: usize| unsafe { d.add(j).read_unaligned() };
        if f(1) != s.base || f(3) != 512 || f(4) >> 63 == 0 {
            continue;
        }
        let v = f(2);
        if v == 0 || v & 4095 != 0 || v.checked_add(0x200000).is_none() {
            return INVALID;
        }
        if found != 0 {
            s.next = found + (s.next - s.flash);
            s.flash = found;
        }
        s.virt = v;
        for fnptr in &mut s.rt[3..] {
            *fnptr = v + (*fnptr - s.base)
        }
        super::header(&mut s.rt, b"RUNTSERV");
        let st = unsafe { core::slice::from_raw_parts_mut(s.st as *mut usize, 15) };
        st[11] = v + (st[11] - s.base);
        header(st, b"IBI SYST");
        return 0;
    }
    MISS
}
pub(super) fn init(st: usize) -> usize {
    let s = data();
    s.st = st;
    s.virt = 0;
    s.epoch = crate::hw::r(0x09010000) as u64;
    s.start = seconds();
    s.rt.fill(unsupported as *const () as usize);
    macro_rules! bind{($($i:literal=>$f:ident),*)=>{$(s.rt[$i]=$f as *const ()as usize;)*}}
    bind!(3=>get_time,4=>set_time,7=>virtual_map,8=>convert,9=>get,10=>next,11=>set,12=>high,13=>reset,16=>query);
    header(&mut s.rt, b"RUNTSERV");
    s.rt.as_ptr() as usize
}
pub(crate) fn start(dm: &mut crate::dm::Model) -> crate::Res {
    let s = data();
    for (i, (key, value)) in [
        ("SecureBoot", 0u8),
        ("SetupMode", 1),
        ("RBootEnforced", u8::from(cfg!(CONFIG_SECURE_BOOT))),
    ]
    .into_iter()
    .enumerate()
    {
        let var = &mut s.vars[i];
        var.id = GLOBAL;
        var.attr = 6;
        var.len = 1;
        var.fixed = true;
        var.data[0] = value;
        for (x, c) in var.name.iter_mut().zip(key.encode_utf16()) {
            *x = c
        }
    }
    if crate::persist::exists(dm) {
        nv::restore(s)?
    }
    status(s);
    Ok(())
}
