//! Polling xHCI, root ports and one level of class-9 hubs.
//! Ring indices and DMA contexts belong to the block session.
use super::block::Disk;
use crate::{hw::*, say, Res};
const EVENT: usize = 0x1000;
const CMD: usize = 0x2000;
const CTRL: usize = 0x3000;
const RX: usize = 0x4000;
const TX: usize = 0x5000;
const INPUT: usize = 0x6000;
const OUTPUT: usize = 0x7000;
const DCBAA: usize = 0x8000;
const ERST: usize = 0x9000;
const DESC: usize = 0xa000;
const CBW: usize = 0xb000;
const CSW: usize = 0xb040;
fn stop(b: usize) -> Res {
    let op = b + r8(b) as usize;
    w(op, 0);
    wait(|| r(op + 4) & 1 != 0)
}
// A halted controller can still own an interrupt TD waiting for key release.
// Reset it before the block allocator lends the same pages to another driver.
fn stop_keyboard(b: usize) -> Res {
    stop(b)?;
    let op = b + r8(b) as usize;
    w(op, 2);
    wait(|| r(op) & 2 == 0 && r(op + 4) & 2048 == 0)
}
struct Host {
    p: usize,
    db: usize,
    ir: usize,
}
impl Host {
    fn new(d: &Disk) -> Self {
        let b = d.base;
        Self {
            p: d.workspace(),
            db: b + (r(b + 20) & !3) as usize,
            ir: b + (r(b + 24) & !31) as usize + 32,
        }
    }
    fn push(&self, ring: usize, ptr: u64, len: u32, flags: u32) {
        let base = self.p + ring;
        let counter = self.p + 512 + ring / 1024;
        let n = r(counter);
        let cycle = 1 ^ ((n / 255) & 1);
        let a = base + (n % 255) as usize * 16;
        if n % 255 == 254 {
            w64(a + 16, base as u64);
            w(a + 28, 6 << 10 | 2 | cycle);
        }
        w64(a, ptr);
        w(a + 8, len);
        sync();
        w(a + 12, flags | cycle);
        w(counter, n + 1)
    }
    fn kick(&self, slot: u32, ep: u32) -> Result<u32, &'static str> {
        sync();
        w(self.db + slot as usize * 4, ep);
        {
            let (f, code) = self.event(true)?.ok_or("usb timeout")?;
            let kind = (f >> 10) & 63;
            if kind != if slot == 0 { 33 } else { 32 } || code != 1 {
                say!("xhci event {} ep {} status {}", kind, ep, code);
                return Err("usb transfer");
            }
            Ok(f >> 24)
        }
    }
    fn event(&self, blocking: bool) -> Result<Option<(u32, u32)>, &'static str> {
        let c = self.p + 512;
        loop {
            let n = r(c);
            let a = self.p + EVENT + ((n & 255) * 16) as usize;
            let ready = || r(a + 12) & 1 == 1 ^ ((n >> 8) & 1);
            if blocking {
                wait(ready)?
            } else if !ready() {
                return Ok(None);
            }
            sync();
            let f = r(a + 12);
            let code = r(a + 8) >> 24;
            w(c, n + 1);
            w64(
                self.ir + 24,
                (self.p + EVENT + (((n + 1) & 255) * 16) as usize + 8) as u64,
            );
            if (f >> 10) & 63 != 34 {
                return Ok(Some((f, code)));
            }
        }
    }
    fn cmd(&self, kind: u32, slot: u32, ptr: usize) -> Result<u32, &'static str> {
        self.push(CMD, ptr as u64, 0, kind << 10 | slot << 24);
        self.kick(0, 0)
    }
    fn control(&self, slot: u32, setup: u32, len: u32) -> Res {
        self.request(slot, setup, 0, len)
    }
    fn request(&self, slot: u32, setup: u32, index: u32, len: u32) -> Res {
        let ring = if slot == 1 { CTRL } else { 0xc000 };
        let input = len != 0;
        self.push(
            ring,
            setup as u64 | ((index as u64) << 32) | ((len as u64) << 48),
            8,
            2 << 10 | 64 | if input { 3 << 16 } else { 0 },
        );
        if input {
            self.push(ring, (self.p + DESC) as u64, len, 3 << 10 | 1 << 16)
        }
        self.push(ring, 0, 0, 4 << 10 | 32 | if input { 0 } else { 1 << 16 });
        self.kick(slot, 1)?;
        Ok(())
    }
    fn bulk(&self, d: &Disk, input: bool, ptr: usize, n: u32) -> Res {
        let ep = if input {
            d.state & 255
        } else {
            (d.state >> 8) & 255
        };
        self.push(if input { RX } else { TX }, ptr as u64, n, 1 << 10 | 32);
        self.kick((d.state >> 16) as u32, ep as u32)?;
        Ok(())
    }
}
fn endpoint(a: usize, typ: u32, size: u32, ring: usize) {
    w(a + 4, size << 16 | typ << 3 | 6);
    w64(a + 8, ring as u64 | 1);
    w(a + 16, if typ == 4 { 8 } else { 512 })
}
#[derive(Clone, Copy)]
pub struct Target {
    pub base: usize,
    pub port: usize,
    pub child: u32,
}
pub fn scan(b: usize, result: &mut alloc::vec::Vec<Target>) {
    let op = b + r8(b) as usize;
    for port in 0..(r(b + 4) >> 24) as usize {
        if r(op + 1024 + port * 16) & 1 == 0 {
            continue;
        }
        let root = Target {
            base: b,
            port,
            child: 0,
        };
        let mut children = 0;
        match session(root, &mut children) {
            Ok(_) => result.push(root),
            Err("hub") => {
                say!("usb hub port {} attached={:x}", port + 1, children);
                for child in 1..=15 {
                    if children & (1 << child) != 0 {
                        let t = Target { child, ..root };
                        if session(t, &mut 0).is_ok() {
                            result.push(t)
                        }
                    }
                }
            }
            Err(e) => say!("usb port {} {}", port + 1, e),
        }
    }
}
pub fn open(b: usize) -> Result<Disk, &'static str> {
    let mut list = alloc::vec::Vec::new();
    scan(b, &mut list);
    open_target(*list.first().ok_or("no usb device")?)
}
pub fn open_target(t: Target) -> Result<Disk, &'static str> {
    session(t, &mut 0)
}
fn session(t: Target, children: &mut u32) -> Result<Disk, &'static str> {
    connect(t, children, false)
}
fn connect(t: Target, children: &mut u32, hid: bool) -> Result<Disk, &'static str> {
    let Target {
        base: b,
        port,
        child,
    } = t;
    let mut d = Disk::new(b, 0xe000, sector, if hid { stop_keyboard } else { stop })?;
    let h = Host::new(&d);
    let p = h.p;
    unsafe { core::ptr::write_bytes(p as *mut u8, 0, 0xe000) }
    let op = b + r8(b) as usize;
    stop(b)?;
    w(op, 2);
    wait(|| r(op) & 2 == 0 && r(op + 4) & 2048 == 0)?;
    if r(op + 1024 + port * 16) & 1 == 0 {
        return Err("usb detached");
    }
    let reg = op + 1024 + port * 16;
    w(reg, 0x210);
    wait(|| r(reg) & 18 == 2)?;
    let mut speed = (r(reg) >> 10) & 15;
    if !matches!(speed, 1 | 3 | 4) {
        return Err("usb speed");
    }
    w(op + 56, 2);
    w64(op + 48, (p + DCBAA) as u64);
    w64(op + 24, (p + CMD) as u64 | 1);
    w64(p + ERST, (p + EVENT) as u64);
    w(p + ERST + 8, 256);
    w(h.ir + 8, 1);
    w64(h.ir + 24, (p + EVENT) as u64);
    w64(h.ir + 16, (p + ERST) as u64);
    sync();
    w(op, 1);
    wait(|| r(op + 4) & 1 == 0)?;
    let stride = if r(b + 16) & 4 == 0 { 32 } else { 64 };
    let a = p + INPUT;
    let desc = p + DESC;
    let (slot, len, route) = loop {
        let slot = h.cmd(9, 0, 0)?;
        if !(1..=2).contains(&slot) {
            return Err("usb slot");
        }
        let route = if slot == 1 { 0 } else { child };
        w64(
            p + DCBAA + slot as usize * 8,
            (p + if slot == 1 { OUTPUT } else { 0xd000 }) as u64,
        );
        unsafe { core::ptr::write_bytes(a as *mut u8, 0, 4096) }
        w(a + 4, 3);
        w(a + stride, speed << 20 | 1 << 27 | route);
        w(a + stride + 4, ((port + 1) as u32) << 16);
        endpoint(
            a + 2 * stride,
            4,
            match speed {
                4 => 512,
                1 => 8,
                _ => 64,
            },
            p + if slot == 1 { CTRL } else { 0xc000 },
        );
        h.cmd(11, slot, a)?;
        h.control(slot, 0x02000680, 9)?;
        let len = r16(desc + 2) as usize;
        if !(9..=1024).contains(&len) {
            return Err("usb descriptors");
        }
        h.control(slot, 0x02000680, len as u32)?;
        if len < 18 || r8(desc + 14) != 9 {
            if slot == 1 && child != 0 {
                return Err("hub removed");
            }
            break (slot, len, route);
        }
        if slot != 1 {
            return Err("hub depth");
        }
        h.control(slot, 0x0900 | ((r8(desc + 5) as u32) << 16), 0)?;
        h.control(slot, 0x290006a0, 7)?;
        let ports = (r8(desc + 2) as u32).min(15);
        for i in 1..=ports {
            h.request(slot, 0x080323, i, 0)?
        }
        let until = ms() + 25;
        while ms() < until {}
        for i in 1..=ports {
            h.request(slot, 0xa3, i, 4)?;
            if r16(desc) & 1 != 0 {
                *children |= 1 << i
            }
        }
        if child == 0 {
            return Err("hub");
        }
        if *children & (1 << child) == 0 {
            return Err("usb detached");
        }
        h.request(slot, 0x040323, child, 0)?;
        let until = ms() + 500;
        loop {
            h.request(slot, 0xa3, child, 4)?;
            let status = r16(desc);
            if status & 18 == 2 {
                speed = if status & 1024 != 0 { 3 } else { 1 };
                break;
            }
            if ms() > until {
                return Err("hub reset");
            }
        }
    };
    let mut off = 0;
    let mut storage = false;
    let mut interface = 0;
    let mut mask = 1u32;
    while off < len {
        let ptr = desc + off;
        let n = r8(ptr) as usize;
        if n < 2 || off + n > len {
            return Err("usb descriptor");
        }
        match r8(ptr + 1) {
            4 if n >= 9 && hid => {
                storage = r8(ptr + 5) == 3 && r8(ptr + 6) == 1 && r8(ptr + 7) == 1 && mask == 1;
                if storage {
                    interface = r8(ptr + 2) as u32
                }
            }
            4 if n >= 9 => storage = r8(ptr + 5) == 8 && r8(ptr + 6) == 6 && r8(ptr + 7) == 80,
            5 if storage && n >= 7 && r8(ptr + 3) & 3 == 2 + u8::from(hid) => {
                let addr = r8(ptr + 2);
                let input = addr & 128 != 0;
                if hid && (!input || mask != 1) {
                    off += n;
                    continue;
                }
                let id = ((addr & 15) * 2 + u8::from(input)) as usize;
                if id < 2 {
                    return Err("usb endpoint");
                }
                mask |= 1 << id;
                d.state |= id << if input { 0 } else { 8 };
                endpoint(
                    a + (id + 1) * stride,
                    if hid {
                        7
                    } else if input {
                        6
                    } else {
                        2
                    },
                    r8(ptr + 4) as u32 | ((r8(ptr + 5) as u32) << 8),
                    p + if input { RX } else { TX },
                );
                if hid {
                    let ctx = a + (id + 1) * stride;
                    let interval = u32::from(r8(ptr + 6)).max(1);
                    let exp = if speed == 1 {
                        interval.ilog2() + 3
                    } else {
                        (interval - 1).min(15)
                    };
                    w(ctx, exp << 16);
                    w(ctx + 16, 8 | 8 << 16)
                }
            }
            _ => {}
        }
        off += n
    }
    if d.state & 255 == 0 || (!hid && (d.state >> 8 == 0 || mask.count_ones() != 3)) {
        return Err("usb mass storage required");
    }
    d.state |= (slot as usize) << 16;
    w(a + 4, mask);
    w(
        a + stride,
        route | speed << 20 | (31 - mask.leading_zeros()) << 27,
    );
    h.cmd(12, slot, a)?;
    h.control(slot, 0x0900 | ((r8(desc + 5) as u32) << 16), 0)?;
    if hid {
        h.request(slot, 0x0b21, interface, 0)?;
        return Ok(d);
    }
    // The first command after power-on can consume SCSI unit attention.
    match bot(&d, 0x25, 0, false, 8) {
        Err("usb scsi status") => {
            bot(&d, 0x25, 0, false, 8)?;
        }
        result => result?,
    }
    if r(p + 4).swap_bytes() != 512 {
        return Err("usb sector size");
    }
    d.blocks = Some(r(p).swap_bytes() as u64 + 1);
    Ok(d)
}
fn sector(d: &mut Disk, lba: u32, write: bool) -> Res {
    bot(d, if write { 0x2a } else { 0x28 }, lba, write, 512)
}
fn bot(d: &Disk, op: u8, lba: u32, write: bool, len: u32) -> Res {
    let h = Host::new(d);
    let a = h.p + CBW;
    let s = h.p + CSW;
    let tag = r(a + 4).wrapping_add(1);
    w(a, 0x43425355);
    w(a + 4, tag);
    w(a + 8, len);
    w8(a + 12, if write { 0 } else { 128 });
    w8(a + 14, 10);
    w8(a + 15, op);
    for (i, b) in lba.to_be_bytes().iter().enumerate() {
        w8(a + 17 + i, *b)
    }
    w8(a + 23, u8::from(op != 0x25));
    h.bulk(d, false, a, 31)?;
    h.bulk(d, !write, h.p, len)?;
    h.bulk(d, true, s, 13)?;
    if r(s) != 0x53425355 || r(s + 4) != tag || r(s + 8) != 0 || r8(s + 12) != 0 {
        return Err("usb scsi status");
    }
    Ok(())
}

/// An active keyboard owns its controller until menu exit.
pub struct Keyboard {
    device: Disk,
    previous: [u8; 6],
}
impl Keyboard {
    pub fn open(b: usize) -> Option<Self> {
        let op = b + r8(b) as usize;
        for port in 0..(r(b + 4) >> 24) as usize {
            if r(op + 1024 + port * 16) & 1 == 0 {
                continue;
            }
            let mut children = 0;
            for child in 0..=15 {
                if child != 0 && children & (1 << child) == 0 {
                    continue;
                }
                let mut mask = 0;
                let result = connect(
                    Target {
                        base: b,
                        port,
                        child,
                    },
                    &mut mask,
                    true,
                );
                if child == 0 {
                    children = mask
                }
                if let Ok(device) = result {
                    let k = Self {
                        device,
                        previous: [0; 6],
                    };
                    k.submit();
                    return Some(k);
                }
            }
        }
        None
    }
    fn submit(&self) {
        let h = Host::new(&self.device);
        h.push(RX, h.p as u64, 8, 1 << 10 | 32 | 4);
        sync();
        w(
            h.db + (self.device.state >> 16) * 4,
            (self.device.state & 255) as u32,
        )
    }
    pub fn poll(&mut self) -> Option<u8> {
        let h = Host::new(&self.device);
        let (f, status) = h.event(false).ok()??;
        if (f >> 10) & 63 != 32 || status != 1 {
            return None;
        }
        let keys = core::array::from_fn(|i| r8(h.p + 2 + i));
        let key = keys
            .iter()
            .copied()
            .find(|k| *k > 3 && !self.previous.contains(k));
        self.previous = keys;
        if !matches!(key, Some(0x28 | 0x58 | 0x29 | 0x14)) {
            self.submit();
        }
        Some(match key? {
            0x51 => b'B',
            0x52 => b'A',
            0x28 | 0x58 => 13,
            0x29 | 0x14 => b'q',
            k @ 0x1e..=0x26 => b'1' + k - 0x1e,
            0x27 => b'0',
            _ => return None,
        })
    }
}
