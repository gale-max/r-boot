//! Paired Linux slots. Only publish a candidate after both partitions verify.
//! The running root copies this boot's challenge into the acknowledgement sector.
use crate::{
    bsp,
    dm::Model,
    drivers::{block::Disk, virtio_blk as io},
    hw::*,
    image,
    memory::lmb,
    persist, say, Res,
};
use alloc::{format, string::String};
use sha2::{Digest, Sha256};
type Result<T> = core::result::Result<T, &'static str>;
pub const LIMIT: usize = 48 << 20;
const META: usize = 0x07f00000;
const ROOT: [u64; 3] = [0, 2048, 33 * 2048];
const FIT: [u64; 3] = [0, 65 * 2048, 113 * 2048];
fn label(n: usize) -> &'static str {
    ["-", "A", "B"][n]
}
fn disk(dm: &mut Model) -> Result<Disk> {
    let mut d = dm.block("vblk", 0)?;
    let mut m = [0; 512];
    io::read(&mut d, 0, &mut m)?;
    if d.blocks != Some(161 * 2048) || &m[..8] != b"RBSYS001" || m[510..] != [85, 170] {
        return Err("system disk layout");
    }
    for (i, start) in [1u32, 33, 65, 113].iter().enumerate() {
        let e = &m[446 + i * 16..];
        let len = if i < 2 { 32u32 } else { 48 };
        if e[4] != 0x83
            || e[8..12] != (start * 2048).to_le_bytes()
            || e[12..16] != (len * 2048).to_le_bytes()
        {
            return Err("system partition layout");
        }
    }
    Ok(d)
}
#[derive(Default)]
struct State {
    active: usize,
    pending: usize,
    trying: usize,
    once: bool,
    highest: u32,
    seq: u32,
    version: [u32; 3],
    size: [u32; 3],
    last: u8,
    failed: u32,
    digest: [[u8; 32]; 3],
}
impl State {
    fn load(dm: &mut Model) -> Self {
        let mut b = [0; 104];
        if !persist::exists(dm)
            || !persist::load(META, &mut b)
            || &b[0..4] != b"OS02"
            || b[4..7].iter().any(|&x| x > 2)
        {
            return Self::default();
        }
        let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        Self {
            active: b[4] as usize,
            pending: b[5] as usize,
            trying: b[6] as usize,
            once: b[7] != 0,
            highest: u(8),
            seq: u(12),
            version: [0, u(16), u(20)],
            size: [0, u(24), u(28)],
            last: b[32],
            failed: u(36),
            digest: [
                [0; 32],
                b[40..72].try_into().unwrap(),
                b[72..104].try_into().unwrap(),
            ],
        }
    }
    fn save(&self, dm: &mut Model) -> Res {
        if !persist::exists(dm) {
            return Err("missing state flash");
        }
        let mut b = [0; 104];
        b[..4].copy_from_slice(b"OS02");
        b[4..8].copy_from_slice(&[
            self.active as u8,
            self.pending as u8,
            self.trying as u8,
            self.once as u8,
        ]);
        for (i, x) in [
            self.highest,
            self.seq,
            self.version[1],
            self.version[2],
            self.size[1],
            self.size[2],
            self.last as u32,
            self.failed,
        ]
        .iter()
        .enumerate()
        {
            b[8 + i * 4..12 + i * 4].copy_from_slice(&x.to_le_bytes())
        }
        b[40..72].copy_from_slice(&self.digest[1]);
        b[72..104].copy_from_slice(&self.digest[2]);
        persist::save(dm, META, &b)
    }
    fn other(&self) -> usize {
        if self.active == 1 {
            2
        } else {
            1
        }
    }
    fn challenge(&self) -> [u8; 512] {
        let s = format!(
            "RBOOT {} {} {}\n",
            label(self.trying),
            self.version[self.trying],
            self.seq
        );
        let mut b = [0; 512];
        b[..s.len()].copy_from_slice(s.as_bytes());
        b
    }
    fn failed(&mut self, i: usize) {
        self.failed = self.version[i];
        self.version[i] = 0;
        self.size[i] = 0;
        self.last = 2;
        self.trying = 0;
        self.pending = 0;
        self.once = false;
        if self.active == i {
            self.active = if self.version[3 - i] > 0 { 3 - i } else { 0 }
        }
    }
    fn checked(&self, dm: &mut Model, i: usize) -> Result<(usize, usize)> {
        let n = self.size[i] as usize;
        if !(64..=LIMIT).contains(&n) {
            return Err("missing system image");
        }
        let p = lmb::find(n, 4096, bsp::LOAD, bsp::memory_end())?;
        let buf = unsafe { core::slice::from_raw_parts_mut(p as *mut u8, n) };
        let mut d = disk(dm)?;
        io::read(&mut d, FIT[i], buf)?;
        if Sha256::digest(&*buf)[..] != self.digest[i] {
            return Err("system FIT digest");
        }
        let (v, fs) = image::system(buf)?;
        if self.version[i] != v {
            return Err("slot version mismatch");
        }
        io::verify(&mut d, ROOT[i], fs)?;
        Ok((p, n))
    }
    fn attempt(&mut self, dm: &mut Model, i: usize) -> Res {
        let (p, n) = self.checked(dm, i)?;
        let (cfg, bar) = dm.watchdog()?;
        self.seq = self.seq.checked_add(1).ok_or("attempt counter")?;
        self.trying = i;
        self.once = false;
        let mut d = disk(dm)?;
        io::write(&mut d, 2, &[0; 512])?;
        io::write(&mut d, 1, &self.challenge())?;
        io::verify(&mut d, 1, &self.challenge())?;
        drop(d);
        self.save(dm)?;
        say!(
            "system boot {} version {} attempt {}",
            label(i),
            self.version[i],
            self.seq
        );
        // Arm the two-stage i6300ESB immediately before Linux image expansion.
        // 2 * 10000 ticks at 33 MHz / 32768 is about 20 seconds.
        w16(cfg + 0x60, 3);
        for off in [0, 4] {
            w8(bar + 12, 0x80);
            w8(bar + 12, 0x86);
            w(bar + off, 10000)
        }
        w8(cfg + 0x68, 2);
        if r8(cfg + 0x68) & 2 == 0 {
            return Err("watchdog arm");
        }
        crate::dtree::reset();
        let result = image::boot(dm, p, n);
        w8(cfg + 0x68, 0);
        result
    }
}
pub fn status(dm: &mut Model) -> String {
    let s = State::load(dm);
    let back = if s.pending == 0 && s.active != 0 {
        s.version[s.other()]
    } else {
        0
    };
    let available = disk(dm).is_ok();
    format!("os={} os_active={} os_pending={} os_A={} os_B={} os_highest={} os_rollback={} os_result={} os_failed={} os_attempt={}",available,label(s.active),label(s.pending),s.version[1],s.version[2],s.highest,back,match s.last{1=>"confirmed",2=>"failed",3=>"rollback",_=>"none"},s.failed,s.seq)
}
pub fn versions(dm: &mut Model, fw: &crate::update::State) -> String {
    use core::fmt::Write;
    let s = State::load(dm);
    let mut json = String::from("{");
    for pair in format!("{} {}", fw.status(), status(dm)).split_ascii_whitespace() {
        let (key, val) = pair.split_once('=').unwrap();
        write!(json, r#""{key}":"{val}","#).unwrap();
    }
    for i in 1..=2 {
        let mut digest = String::new();
        if s.version[i] != 0 {
            for v in s.digest[i] {
                write!(digest, "{v:02x}").unwrap()
            }
        }
        write!(json, r#""os_{}_sha256":"{}", "#, label(i), digest).unwrap();
    }
    write!(
        json,
        r#""os_A_bytes":{},"os_B_bytes":{}}}"#,
        s.size[1], s.size[2]
    )
    .unwrap();
    json
}
pub fn install(dm: &mut Model, blob: &[u8]) -> Res {
    let mut s = State::load(dm);
    if s.trying != 0 || s.pending != 0 {
        return Err("system trial pending");
    }
    if blob.len() > LIMIT {
        return Err("system size");
    }
    let (v, fs) = image::system(blob)?;
    if v <= s.highest {
        return Err("system version must increase");
    }
    let i = s.other();
    if !persist::exists(dm) {
        return Err("system state flash");
    }
    let mut d = disk(dm)?;
    // Invalidate an old backup before reusing its sectors.
    if s.version[i] != 0 {
        s.version[i] = 0;
        s.size[i] = 0;
        s.save(dm)?
    }
    say!("system writing {} version {}", label(i), v);
    io::write(&mut d, ROOT[i], fs)?;
    io::verify(&mut d, ROOT[i], fs)?;
    io::write(&mut d, FIT[i], blob)?;
    io::verify(&mut d, FIT[i], blob)?;
    drop(d);
    s.pending = i;
    s.version[i] = v;
    s.size[i] = blob.len() as u32;
    s.digest[i] = Sha256::digest(blob).into();
    s.highest = v;
    s.save(dm)
}
pub fn rollback(dm: &mut Model, v: u32) -> Res {
    let mut s = State::load(dm);
    if s.trying != 0 || s.active == 0 || s.pending != 0 || v == 0 || s.version[s.other()] != v {
        return Err("rollback version unavailable");
    }
    s.checked(dm, s.other())?;
    s.pending = s.other();
    s.last = 3;
    s.save(dm)
}
pub fn cancel(dm: &mut Model) -> Res {
    let mut s = State::load(dm);
    if s.pending == 0 || s.trying != 0 {
        return Err("no pending system");
    }
    if s.last != 3 {
        s.version[s.pending] = 0;
        s.size[s.pending] = 0
    }
    s.pending = 0;
    s.once = false;
    s.last = 0;
    s.save(dm)
}
pub fn schedule(dm: &mut Model) -> Res {
    let mut s = State::load(dm);
    if s.trying != 0 || s.active + s.pending == 0 {
        return Err("no system to boot");
    }
    dm.watchdog()?;
    s.once = true;
    s.save(dm)
}
pub fn startup(dm: &mut Model, normal: bool, forced: bool) -> Res {
    let mut s = State::load(dm);
    let mut boot = s.once || normal;
    if s.trying != 0 {
        let mut d = disk(dm)?;
        let mut ack = [0; 512];
        io::read(&mut d, 2, &mut ack)?;
        drop(d);
        if ack == s.challenge() {
            s.active = s.trying;
            s.pending = 0;
            s.trying = 0;
            s.last = 1;
            say!("linux confirmed {}", label(s.active));
        } else {
            say!("system unconfirmed {}, reverting", label(s.trying));
            s.failed(s.trying);
            boot = true;
        }
        s.save(dm)?;
    }
    if forced && s.once {
        s.once = false;
        s.save(dm)?;
    }
    if forced || !boot {
        return Ok(());
    }
    dm.watchdog()?;
    for _ in 0..2 {
        let i = if s.pending != 0 { s.pending } else { s.active };
        if i == 0 {
            break;
        }
        if let Err(e) = s.attempt(dm, i) {
            say!("system rejected {} {}", label(i), e);
            s.failed(i);
            s.save(dm)?
        }
    }
    Err("no healthy system")
}
pub fn command(dm: &mut Model, mut args: core::str::SplitAsciiWhitespace) -> Res {
    match args.next().unwrap_or("status") {
        "status" => say!("{}", status(dm)),
        "install" => {
            let p = crate::num(args.next().unwrap_or(""))?;
            let n = crate::num(args.next().unwrap_or(""))?;
            crate::range(p, n)?;
            install(dm, unsafe {
                core::slice::from_raw_parts(p as *const u8, n)
            })?
        }
        "boot" => {
            schedule(dm)?;
            bsp::reset()
        }
        "rollback" => rollback(
            dm,
            args.next().unwrap_or("").parse().map_err(|_| "version")?,
        )?,
        "cancel" => cancel(dm)?,
        _ => return Err("system status|install|boot|rollback|cancel"),
    }
    Ok(())
}

pub fn interrupt() -> bool {
    say!("press R for HTTP recovery");
    let end = ms() + 1000;
    while ms() < end {
        if rx_ready() && matches!(receive(), b'r' | b'R') {
            return true;
        }
    }
    false
}
