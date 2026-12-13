//! Single CPU boot-services lifetime, from image entry through ExitBootServices.
use super::*;
use alloc::{boxed::Box, vec, vec::Vec};
use core::sync::atomic::{AtomicPtr, Ordering};
const ERR: usize = 1 << 63;
const INVALID: usize = ERR | 2;
const SMALL: usize = ERR | 5;
const NOT_FOUND: usize = ERR | 14;
const OOM: usize = ERR | 9;
const FREE: u8 = 7;
const PAGE: usize = 4096;
type Guid = [u64; 2];
type Protocol = (usize, Guid, usize);
const LOADED: Guid = [0x11d295625b1b31a1, 0x3b7269c9a0003f8e];
const PATH: Guid = [0x11d26d3f09576e91, 0x3b7269c9a000398e];
const DT: Guid = [0x41a5f19cb1b621d5, 0xe0aa692c15d90b83];
const END_PATH: [u8; 4] = [127, 255, 4, 0];
#[derive(Default)]
struct Event {
    group: Option<Guid>,
    typ: u32,
    notify: usize,
    ctx: usize,
    deadline: i64,
    period: i64,
    ready: bool,
}
type Open = ((usize, Guid, usize, usize), usize, usize);
pub struct State {
    disk: Option<crate::drivers::block::Disk>,
    watchdog: Option<(usize, usize)>,
    controllers: Vec<(usize, usize, usize)>,
    open: Vec<Open>,
    notify: Vec<(Guid, usize, usize)>,
    counter: usize,
    frames: Vec<(usize, usize, usize, usize)>,
    rd: Option<(usize, usize)>,
    exec: Vec<usize>,
    pages: Vec<u8>,
    key: usize,
    exited: bool,
    st: usize,
    tpl: usize,
    protocols: Vec<Protocol>,
    events: Vec<Event>,
    tables: Vec<[usize; 3]>,
    pools: Vec<(usize, usize)>,
    images: Vec<Image>,
    next: usize,
}
struct Image {
    entry: usize,
    loaded: Box<[usize; 12]>,
    blocks: usize,
}
static CURRENT: AtomicPtr<State> = AtomicPtr::new(core::ptr::null_mut());
fn state() -> &'static mut State {
    unsafe { &mut *CURRENT.load(Ordering::Relaxed) }
}
fn get(p: usize) -> usize {
    unsafe { (p as *const usize).read_unaligned() }
}
fn set(p: usize, n: usize) {
    unsafe { (p as *mut usize).write_unaligned(n) }
}
fn guid(p: usize) -> Guid {
    unsafe { (p as *const Guid).read_unaligned() }
}
fn buffer<T: Copy>(src: &[T], size: usize, dst: usize) -> usize {
    if size == 0 {
        return INVALID;
    }
    let n = core::mem::size_of_val(src);
    let cap = get(size);
    set(size, n);
    if n > cap || dst == 0 {
        return SMALL;
    }
    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr().cast::<u8>(), dst as *mut u8, n) }
    0
}
impl State {
    fn allocate(
        &mut self,
        mode: usize,
        ty: usize,
        n: usize,
        addr: usize,
        align: usize,
    ) -> Option<usize> {
        if n == 0 || n > self.pages.len() || ty >= 15 || ty == 7 || mode > 2 {
            return None;
        }
        let max = if mode == 1 {
            addr.saturating_add(1).saturating_sub(bsp::DT) / PAGE
        } else {
            self.pages.len()
        };
        let mut end = max.min(self.pages.len());
        while end >= n {
            let i = if mode == 2 {
                if addr < bsp::LOAD || !addr.is_multiple_of(PAGE) {
                    return None;
                }
                (addr - bsp::DT) / PAGE
            } else {
                (end - n) & !(align - 1)
            };
            let slice = self.pages.get_mut(i..i + n)?;
            if let Some(k) = slice.iter().rposition(|x| *x != FREE) {
                if mode == 2 {
                    return None;
                }
                end = i + k;
                continue;
            }
            slice.fill(ty as u8);
            self.key += 1;
            return Some(bsp::DT + i * PAGE);
        }
        None
    }
    fn release(&mut self, p: usize, n: usize) -> usize {
        if p < bsp::LOAD || !p.is_multiple_of(PAGE) || n == 0 || n > self.pages.len() {
            return INVALID;
        }
        let i = (p - bsp::DT) / PAGE;
        let Some(v) = self.pages.get_mut(i..i + n) else {
            return INVALID;
        };
        if v.iter().any(|x| *x == FREE || *x == 0) {
            return NOT_FOUND;
        }
        v.fill(FREE);
        self.key += 1;
        0
    }
    fn image(&mut self, src: &[u8], parent: usize) -> Result<usize> {
        let src = super::runtime::verify(src)?;
        if !src.starts_with(b"MZ") {
            return Err("EFI DOS signature");
        }
        let pe = word(src, 60)?;
        let len = word(src, pe + 80)?;
        if !(1..=0x8000000).contains(&len) {
            return Err("EFI image size");
        }
        let blocks = len.div_ceil(0x200000);
        let base = self
            .allocate(0, 1, blocks * 512, 0, 512)
            .ok_or("EFI image memory")?;
        let dst = unsafe { core::slice::from_raw_parts_mut(base as *mut u8, len) };
        let entry = match map(src, dst, base) {
            Ok(p) => p,
            Err(e) => {
                self.release(base, blocks * 512);
                return Err(e);
            }
        };
        for j in 0..blocks {
            mmu::efi_execute(base + j * 0x200000, true)?
        }
        let mut loaded = Box::new([
            0x1000,
            parent,
            self.st,
            2,
            END_PATH.as_ptr() as usize,
            0,
            0,
            0,
            base,
            len,
            1 | (2 << 32),
            0,
        ]);
        let handle = loaded.as_mut_ptr() as usize;
        self.protocols.push((handle, LOADED, handle));
        self.images.push(Image {
            entry,
            loaded,
            blocks,
        });
        Ok(handle)
    }
    fn publish(&mut self) {
        let st = unsafe { core::slice::from_raw_parts_mut(self.st as *mut usize, 15) };
        st[13] = self.tables.len();
        st[14] = self.tables.as_ptr() as usize;
        header(st, b"IBI SYST")
    }
}
extern "efiapi" fn pages(mode: usize, ty: usize, n: usize, out: usize) -> usize {
    if out == 0 || state().exited {
        return INVALID;
    }
    match state().allocate(mode, ty, n, if mode == 0 { 0 } else { get(out) }, 1) {
        Some(p) => {
            if matches!(ty, 1..=3) {
                for b in (p & !0x1fffff..p + n * PAGE).step_by(0x200000) {
                    if !state().exec.contains(&b) && mmu::efi_execute(b, true).is_ok() {
                        state().exec.push(b)
                    }
                }
            }
            set(out, p);
            0
        }
        None => OOM,
    }
}
extern "efiapi" fn free(p: usize, n: usize) -> usize {
    state().release(p, n)
}
extern "efiapi" fn memory(size: usize, dst: usize, key: usize, stride: usize, ver: usize) -> usize {
    let s = state();
    let mut m = Vec::new();
    if let Some(base) = super::runtime::flash() {
        m.push([11usize, base, 0, 128, 1 | (1usize << 63), 0])
    }
    let mut i = 0;
    while i < s.pages.len() {
        let start = i;
        let ty = s.pages[i];
        while i < s.pages.len() && s.pages[i] == ty {
            i += 1
        }
        m.push([
            ty as usize,
            bsp::DT + start * PAGE,
            0,
            i - start,
            if ty == 5 { 8 | (1usize << 63) } else { 8 },
            0,
        ])
    }
    if stride != 0 {
        set(stride, 48)
    }
    if key != 0 {
        set(key, s.key)
    }
    if ver != 0 {
        w(ver, 1)
    }
    buffer(&m, size, dst)
}
extern "efiapi" fn pool(ty: usize, n: usize, out: usize) -> usize {
    if out == 0 {
        return INVALID;
    }
    let count = n.max(1).div_ceil(PAGE);
    let rc = pages(0, ty, count, out);
    if rc == 0 {
        state().pools.push((get(out), count))
    }
    rc
}
extern "efiapi" fn unpool(p: usize) -> usize {
    let s = state();
    let Some(i) = s.pools.iter().position(|v| v.0 == p) else {
        return INVALID;
    };
    let (_, n) = s.pools.swap_remove(i);
    s.release(p, n)
}
extern "efiapi" fn exit_boot(handle: usize, key: usize) -> usize {
    let s = state();
    if s.exited
        || key != s.key
        || !s
            .images
            .iter()
            .any(|m| m.loaded.as_ptr() as usize == handle)
    {
        return INVALID;
    }
    let signals: Vec<usize> = s
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.typ == 0x201 || e.group == Some([0x4c26b1b827abf055, 0xdfa2ba378f744880])
        })
        .map(|(i, _)| i + 1)
        .collect();
    for h in signals {
        notify_event(h);
    }
    if key != state().key {
        return INVALID;
    }
    watchdog(0, 0, 0, 0);
    drop(state().disk.take());
    super::runtime::exit();
    state().exited = true;
    say!("efi ExitBootServices key={}", key);
    0
}
extern "efiapi" fn config(id: usize, p: usize) -> usize {
    if id == 0 {
        return INVALID;
    }
    let s = state();
    let g = guid(id);
    let item = [g[0] as usize, g[1] as usize, p];
    if let Some(i) = s.tables.iter().position(|v| v[..2] == item[..2]) {
        if p == 0 {
            s.tables.remove(i);
        } else {
            s.tables[i] = item
        }
    } else if p != 0 {
        s.tables.push(item)
    } else {
        return NOT_FOUND;
    }
    s.publish();
    0
}
extern "efiapi" fn handle(h: usize, id: usize, out: usize) -> usize {
    if id == 0 || out == 0 {
        return INVALID;
    }
    if let Some(t) = state()
        .protocols
        .iter()
        .find(|t| t.0 == h && t.1 == guid(id))
    {
        set(out, t.2);
        0
    } else {
        unsupported()
    }
}
extern "efiapi" fn locate(id: usize, _reg: usize, out: usize) -> usize {
    if id == 0 || out == 0 {
        return INVALID;
    }
    if let Some(t) = state().protocols.iter().find(|t| t.1 == guid(id)) {
        set(out, t.2);
        0
    } else {
        NOT_FOUND
    }
}
extern "efiapi" fn install(out: usize, id: usize, ty: usize, p: usize) -> usize {
    if out == 0 || id == 0 || ty != 0 {
        return INVALID;
    }
    let s = state();
    if get(out) == 0 {
        s.next += 1;
        set(out, s.next)
    }
    if s.protocols
        .iter()
        .any(|v| v.0 == get(out) && v.1 == guid(id))
    {
        return INVALID;
    }
    s.protocols.push((get(out), guid(id), p));
    let events: Vec<_> = s
        .notify
        .iter()
        .filter(|v| v.0 == guid(id))
        .map(|v| v.1)
        .collect();
    for e in events {
        signal(e);
    }
    0
}
extern "efiapi" fn uninstall(h: usize, id: usize, p: usize) -> usize {
    if id == 0 {
        return INVALID;
    }
    let s = state();
    let Some(i) = s.protocols.iter().position(|v| *v == (h, guid(id), p)) else {
        return NOT_FOUND;
    };
    s.protocols.remove(i);
    0
}
extern "efiapi" fn reinstall(h: usize, id: usize, p: usize, new: usize) -> usize {
    if id == 0 {
        return INVALID;
    }
    if let Some(v) = state()
        .protocols
        .iter_mut()
        .find(|v| **v == (h, guid(id), p))
    {
        v.2 = new;
        0
    } else {
        NOT_FOUND
    }
}
fn matches(mode: usize, id: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for &(h, g, _) in &state().protocols {
        if (mode == 0 || mode == 2 && id != 0 && guid(id) == g) && !out.contains(&h) {
            out.push(h)
        }
    }
    out
}
extern "efiapi" fn handles(mode: usize, id: usize, _key: usize, size: usize, dst: usize) -> usize {
    let v = if mode == 1 {
        let s = state();
        let Some((g, _, idx)) = s.notify.get_mut(_key.wrapping_sub(1)) else {
            return INVALID;
        };
        let v = s
            .protocols
            .iter()
            .filter(|v| v.1 == *g)
            .nth(*idx)
            .map(|v| v.0);
        if v.is_some() && size != 0 && get(size) >= 8 && dst != 0 {
            *idx += 1
        }
        v.into_iter().collect()
    } else {
        matches(mode, id)
    };
    if v.is_empty() {
        return NOT_FOUND;
    }
    buffer(&v, size, dst)
}
extern "efiapi" fn handle_buf(
    mode: usize,
    id: usize,
    _key: usize,
    count: usize,
    out: usize,
) -> usize {
    if out == 0 || count == 0 {
        return INVALID;
    }
    let v = if mode == 1 {
        let s = state();
        let Some((g, _, idx)) = s.notify.get_mut(_key.wrapping_sub(1)) else {
            return INVALID;
        };
        let v = s
            .protocols
            .iter()
            .filter(|v| v.1 == *g)
            .nth(*idx)
            .map(|v| v.0);
        if v.is_some() {
            *idx += 1
        }
        v.into_iter().collect()
    } else {
        matches(mode, id)
    };
    if v.is_empty() {
        return NOT_FOUND;
    }
    let mut size = v.len() * 8;
    let rc = pool(4, size, out);
    if rc != 0 {
        return rc;
    }
    set(count, v.len());
    buffer(&v, &mut size as *mut _ as usize, get(out))
}
extern "efiapi" fn raise(n: usize) -> usize {
    core::mem::replace(&mut state().tpl, n)
}
extern "efiapi" fn restore(n: usize) {
    state().tpl = n
}
extern "efiapi" fn create(typ: u32, _tpl: usize, notify: usize, ctx: usize, out: usize) -> usize {
    if out == 0 {
        return INVALID;
    }
    let s = state();
    s.events.push(Event {
        typ,
        notify,
        ctx,
        ..Default::default()
    });
    set(out, s.events.len());
    0
}
extern "efiapi" fn create_ex(
    typ: u32,
    tpl: usize,
    notify: usize,
    ctx: usize,
    _group: usize,
    out: usize,
) -> usize {
    let rc = create(typ, tpl, notify, ctx, out);
    if rc == 0 && _group != 0 {
        event(get(out)).unwrap().group = Some(guid(_group))
    }
    rc
}
fn event(h: usize) -> Option<&'static mut Event> {
    state()
        .events
        .get_mut(h.checked_sub(1)?)
        .filter(|e| e.typ != u32::MAX)
}
extern "efiapi" fn timer(h: usize, mode: usize, t: u64) -> usize {
    let Some(e) = event(h) else { return INVALID };
    if mode > 2 || e.typ & 0x80000000 == 0 {
        return INVALID;
    }
    let n = t.div_ceil(10000) as i64;
    e.deadline = if mode == 0 { 0 } else { ms() + n };
    e.period = if mode == 1 { n.max(1) } else { 0 };
    e.ready = false;
    0
}
extern "efiapi" fn signal(h: usize) -> usize {
    let Some(e) = event(h) else { return INVALID };
    let Some(group) = e.group else {
        return notify_event(h);
    };
    let members: Vec<_> = state()
        .events
        .iter()
        .enumerate()
        .filter(|(_, v)| v.group == Some(group) && v.typ != u32::MAX)
        .map(|(i, _)| i + 1)
        .collect();
    for i in members {
        notify_event(i);
    }
    0
}
fn notify_event(h: usize) -> usize {
    let Some(e) = event(h) else { return INVALID };
    e.ready = true;
    if e.typ & 512 != 0 && e.notify != 0 {
        let cb: extern "efiapi" fn(usize, usize) = unsafe { core::mem::transmute(e.notify) };
        cb(h, e.ctx)
    }
    0
}
extern "efiapi" fn check(h: usize) -> usize {
    let Some(e) = event(h) else { return INVALID };
    if h == 1 && rx_ready() {
        return 0;
    }
    if e.typ & 256 != 0 && e.notify != 0 && !e.ready {
        let cb: extern "efiapi" fn(usize, usize) = unsafe { core::mem::transmute(e.notify) };
        cb(h, e.ctx)
    }
    let Some(e) = event(h) else { return INVALID };
    if e.deadline != 0 && ms() >= e.deadline {
        e.deadline = if e.period == 0 { 0 } else { ms() + e.period };
        signal(h);
    }
    if event(h).is_some_and(|e| core::mem::take(&mut e.ready)) {
        0
    } else {
        ERR | 6
    }
}
extern "efiapi" fn wait_events(n: usize, events: usize, index: usize) -> usize {
    if n == 0 || events == 0 || index == 0 {
        return INVALID;
    }
    loop {
        for i in 0..n {
            match check(get(events + i * 8)) {
                0 => {
                    set(index, i);
                    return 0;
                }
                INVALID => return INVALID,
                _ => {}
            }
        }
    }
}
extern "efiapi" fn close(h: usize) -> usize {
    if let Some(e) = event(h) {
        e.typ = u32::MAX;
        state().notify.retain(|v| v.1 != h);
        0
    } else {
        INVALID
    }
}
extern "efiapi" fn key(_: usize, p: usize) -> usize {
    if p == 0 {
        return INVALID;
    }
    if !rx_ready() {
        return ERR | 6;
    }
    w(p, (receive() as u32) << 16);
    0
}
extern "efiapi" fn success() -> usize {
    0
}
extern "efiapi" fn load(
    _: usize,
    parent: usize,
    _path: usize,
    src: usize,
    n: usize,
    out: usize,
) -> usize {
    if src == 0 || out == 0 || range(src, n).is_err() {
        return INVALID;
    }
    let data = unsafe { core::slice::from_raw_parts(src as *const u8, n) };
    match state().image(data, parent) {
        Ok(h) => {
            set(out, h);
            0
        }
        Err(_) if super::runtime::active() => ERR | 26,
        Err(_) => ERR | 1,
    }
}
extern "efiapi" fn start(h: usize, _n: usize, _s: usize) -> usize {
    let Some(m) = state()
        .images
        .iter()
        .find(|m| m.loaded.as_ptr() as usize == h)
    else {
        return INVALID;
    };
    let (entry, st) = (m.entry, m.loaded[2]);
    if state().frames.len() >= 8 || state().frames.iter().any(|f| f.0 == h) {
        return INVALID;
    }
    state().frames.push((h, 0, _n, _s));
    let ptr = &mut state().frames.last_mut().unwrap().1 as *mut usize;
    let status = unsafe { rboot_start_image(h, st, entry, ptr) };
    state().frames.pop();
    status
}
extern "efiapi" fn unload(h: usize) -> usize {
    let s = state();
    if s.frames.iter().any(|v| v.0 == h) {
        return ERR | 15;
    }
    let Some(i) = s
        .images
        .iter()
        .position(|m| m.loaded.as_ptr() as usize == h)
    else {
        return INVALID;
    };
    let m = s.images.remove(i);
    let p = m.loaded[8];
    for j in 0..m.blocks {
        if mmu::efi_execute(p + j * 0x200000, false).is_err() {
            return INVALID;
        }
    }
    s.protocols.retain(|v| v.0 != h);
    s.release(p, m.blocks * 512)
}
pub fn run(
    dm: &mut crate::dm::Model,
    addr: usize,
    len: usize,
    args: &str,
    rd: Option<(usize, usize)>,
    source: Option<(&str, usize)>,
) -> Res {
    range(addr, len)?;
    if let Some((p, n)) = rd {
        range(p, n)?
    }
    if (cfg!(CONFIG_SECURE_BOOT) || super::runtime::active())
        && (rd.is_some() || !args.is_empty() || crate::dtree::active() != bsp::DT)
    {
        return Err("secure boot external input");
    }
    let dt = crate::dtree::handoff(rd, Some(args))?;
    let stub = unsupported as *const () as usize;
    let mut con = [stub; 10];
    con[0] = success as *const () as usize;
    con[1] = output as *const () as usize;
    let mode = [1i32, 0, 7, 0, 0, 1];
    con[9] = mode.as_ptr() as usize;
    let input = [con[0], key as *const () as usize, 1];
    let mut bs = [stub; 47];
    macro_rules! bind{($($idx:literal=>$f:ident),*)=>{$(bs[3+$idx]=$f as *const ()as usize;)*}}
    bind!(0=>raise,1=>restore,2=>pages,3=>free,4=>memory,5=>pool,6=>unpool,7=>create,8=>timer,9=>wait_events,10=>signal,11=>close,12=>check,13=>install,14=>reinstall,15=>uninstall,16=>handle,18=>notify,19=>handles,20=>locate_path,21=>config,22=>load,23=>start,24=>exit_image,25=>unload,26=>exit_boot,27=>monotonic,28=>stall,29=>watchdog,30=>connect,31=>disconnect,32=>open_protocol,33=>close_protocol,34=>open_info,35=>protocols,36=>handle_buf,37=>locate,38=>rboot_multi_install,39=>rboot_multi_uninstall,40=>crc,41=>copy,42=>fill,43=>create_ex);
    bs[20] = 0;
    header(&mut bs, b"BOOTSERV");
    let vendor = [82u16, 66, 111, 111, 116, 0];
    let mut st = [0usize; 15];
    st[3] = vendor.as_ptr() as usize;
    st[4] = 1;
    st[5] = 3;
    st[6] = input.as_ptr() as usize;
    st[7] = 4;
    st[8] = con.as_ptr() as usize;
    st[9] = 4;
    st[10] = st[8];
    st[11] = super::runtime::init(st.as_mut_ptr() as usize);
    st[12] = bs.as_ptr() as usize;
    let mut s = Box::new(State {
        disk: source.map(|(dev, id)| dm.block(dev, id)).transpose()?,
        watchdog: dm.watchdog().ok(),
        controllers: Vec::new(),
        open: Vec::new(),
        notify: Vec::new(),
        counter: 0,
        frames: Vec::new(),
        rd,
        exec: Vec::new(),
        pages: vec![0; (bsp::memory_end() - bsp::DT) / PAGE],
        key: 1,
        exited: false,
        st: st.as_mut_ptr() as usize,
        tpl: 4,
        protocols: vec![(2, PATH, END_PATH.as_ptr() as usize)],
        events: vec![Event::default()],
        tables: vec![[DT[0] as usize, DT[1] as usize, dt]],
        pools: Vec::new(),
        images: Vec::new(),
        next: 32,
    });
    for (i, t) in s.pages.iter_mut().enumerate() {
        let p = bsp::DT + i * PAGE;
        if (bsp::TEXT..bsp::TEXT + 0x200000).contains(&p) {
            *t = 5;
        } else if p >= bsp::LOAD && !crate::memory::lmb::excluded(p, PAGE) {
            *t = if p < addr + len && addr < p + PAGE
                || rd.is_some_and(|(a, n)| p < a + n && a < p + PAGE)
            {
                2
            } else {
                FREE
            }
        }
    }
    let rt_props = [1u16, 8, 0x27f3, 0];
    s.tables.push([
        0x402a7eefeb66918a,
        0xe98ac3211d932e84,
        rt_props.as_ptr() as usize,
    ]);
    let loader = [load_initrd as *const () as usize];
    if rd.is_some() {
        s.protocols.push((5, LOAD_FILE2, loader.as_ptr() as usize));
        s.protocols.push((5, PATH, INIT_PATH.as_ptr() as usize))
    }
    // The application sees the whole boot disk. Partition parsing stays in GRUB.
    let mut media = [0u64; 6];
    let mut io = [
        0x10000usize,
        0,
        success as *const () as usize,
        read_blocks as *const () as usize,
        write_protected as *const () as usize,
        success as *const () as usize,
    ];
    if let Some(d) = &s.disk {
        media[0] = 1 | (1 << 40) | (1 << 56);
        media[1] = 512 << 32;
        media[3] = d
            .blocks
            .ok_or("EFI disk capacity")?
            .checked_sub(1)
            .ok_or("empty EFI disk")?;
        io[1] = media.as_ptr() as usize;
        s.protocols[0].2 = DISK_PATH.as_ptr() as usize;
        s.protocols.push((2, BLOCK_IO, io.as_ptr() as usize));
    }
    s.publish();
    let src = unsafe { core::slice::from_raw_parts(addr as *const u8, len) };
    let h = s.image(src, 0)?;
    let opts: Vec<u16> = args.encode_utf16().chain([0]).collect();
    s.images[0].loaded[6] = opts.len() * 2;
    s.images[0].loaded[7] = opts.as_ptr() as usize;
    CURRENT.store(&mut *s, Ordering::Relaxed);
    say!(
        "efi entry image={:x} size={:x}",
        s.images[0].loaded[8],
        s.images[0].loaded[9]
    );
    unsafe { core::arch::asm!("msr cpacr_el1, {}","isb",in(reg)0x300000usize) }
    let status = start(h, 0, 0);
    watchdog(0, 0, 0, 0);
    while let Some(m) = s.images.last() {
        if unload(m.loaded.as_ptr() as usize) != 0 {
            break;
        }
    }
    CURRENT.store(core::ptr::null_mut(), Ordering::Relaxed);
    for base in s.exec {
        mmu::efi_execute(base, false)?
    }
    say!("efi status {:#x}", status);
    if status & ERR != 0 {
        return Err("EFI application failed");
    }
    Ok(())
}

const LOAD_FILE2: Guid = [0x403efcb34006c0c1, 0x6de024876c4a6d99];
const INIT_PATH: [u8; 24] = [
    4, 3, 20, 0, 0x27, 0xe4, 0x68, 0x55, 0xfc, 0x68, 0x3d, 0x4f, 0xac, 0x74, 0xca, 0x55, 0x52,
    0x31, 0xcc, 0x68, 127, 255, 4, 0,
];
extern "efiapi" fn load_initrd(
    _: usize,
    _path: usize,
    policy: usize,
    size: usize,
    dst: usize,
) -> usize {
    if policy != 0 {
        return unsupported();
    }
    if let Some((p, n)) = state().rd {
        buffer(
            unsafe { core::slice::from_raw_parts(p as *const u8, n) },
            size,
            dst,
        )
    } else {
        NOT_FOUND
    }
}
extern "efiapi" fn locate_path(id: usize, path: usize, out: usize) -> usize {
    if id == 0 || path == 0 || out == 0 || get(path) == 0 {
        return INVALID;
    }
    let p = get(path);
    let protocols = &state().protocols;
    for &(h, g, a) in protocols {
        if g == PATH
            && a != 0
            && r8(a) != 127
            && protocols.iter().any(|v| v.0 == h && v.1 == guid(id))
        {
            let n = r8(a + 2) as usize;
            if n >= 4
                && r8(p + 2) as usize == n
                && unsafe {
                    core::slice::from_raw_parts(p as *const u8, n)
                        == core::slice::from_raw_parts(a as *const u8, n)
                }
            {
                set(path, p + n);
                set(out, h);
                return 0;
            }
        }
    }
    NOT_FOUND
}

// AAPCS64 nonvolatile registers are restored whether an application returns
// normally or terminates through EFI_BOOT_SERVICES.Exit.
core::arch::global_asm!(
    r#"
.text
.arch_extension fp
.global rboot_start_image
rboot_start_image:
 stp x29,x30,[sp,#-176]!
 stp x19,x20,[sp,#16]
 stp x21,x22,[sp,#32]
 stp x23,x24,[sp,#48]
 stp x25,x26,[sp,#64]
 stp x27,x28,[sp,#80]
 stp d8,d9,[sp,#96]
 stp d10,d11,[sp,#112]
 stp d12,d13,[sp,#128]
 stp d14,d15,[sp,#144]
 str x18,[sp,#160]
 mov x4,sp
 str x4,[x3]
 blr x2
 b 1f
.global rboot_exit_image
rboot_exit_image:
 mov sp,x1
1:
 ldr x18,[sp,#160]
 ldp d14,d15,[sp,#144]
 ldp d12,d13,[sp,#128]
 ldp d10,d11,[sp,#112]
 ldp d8,d9,[sp,#96]
 ldp x27,x28,[sp,#80]
 ldp x25,x26,[sp,#64]
 ldp x23,x24,[sp,#48]
 ldp x21,x22,[sp,#32]
 ldp x19,x20,[sp,#16]
 ldp x29,x30,[sp],#176
 ret
.global rboot_multi_install
rboot_multi_install:
 mov x8,#0
 b 2f
.global rboot_multi_uninstall
rboot_multi_uninstall:
 mov x8,#1
2:
 sub sp,sp,#80
 stp x1,x2,[sp,#24]
 stp x3,x4,[sp,#40]
 stp x5,x6,[sp,#56]
 str x7,[sp,#72]
 str x30,[sp]
 add x1,sp,#24
 mov x2,x8
 bl rboot_multiple
 ldr x30,[sp]
 add sp,sp,#80
 ret
"#
);
unsafe extern "C" {
    fn rboot_start_image(h: usize, st: usize, entry: usize, frame: *mut usize) -> usize;
    fn rboot_exit_image(status: usize, frame: usize) -> !;
    fn rboot_multi_install();
    fn rboot_multi_uninstall();
}
extern "efiapi" fn exit_image(h: usize, status: usize, n: usize, p: usize) -> usize {
    let Some(&(id, frame, size, out)) = state().frames.last() else {
        return INVALID;
    };
    if h != id || frame == 0 {
        return INVALID;
    }
    if size != 0 && out != 0 {
        set(size, n);
        set(out, p)
    }
    unsafe { rboot_exit_image(status, frame) }
}
#[no_mangle]
extern "C" fn rboot_multiple(h: usize, mut args: usize, remove: usize) -> usize {
    if h == 0 {
        return INVALID;
    }
    let remove = remove != 0;
    let old = state().protocols.clone();
    let orig = if remove { 0 } else { get(h) };
    for _ in 0..64 {
        let k = get(args);
        if k == 0 {
            return 0;
        }
        let p = get(args + 8);
        args += 16;
        let rc = if remove {
            uninstall(h, k, p)
        } else {
            install(h, k, 0, p)
        };
        if rc != 0 {
            state().protocols = old;
            if !remove {
                set(h, orig)
            }
            return rc;
        }
    }
    state().protocols = old;
    if !remove {
        set(h, orig)
    }
    INVALID
}
extern "efiapi" fn monotonic(out: usize) -> usize {
    if out == 0 {
        return INVALID;
    }
    let s = state();
    s.counter += 1;
    set(out, s.counter);
    0
}
extern "efiapi" fn notify(id: usize, h: usize, key: usize) -> usize {
    if id == 0 || key == 0 || event(h).is_none() {
        return INVALID;
    }
    let s = state();
    s.notify.push((guid(id), h, 0));
    set(key, s.notify.len());
    0
}
extern "efiapi" fn open_protocol(
    h: usize,
    id: usize,
    out: usize,
    agent: usize,
    controller: usize,
    attr: usize,
) -> usize {
    if attr == 4 {
        let mut tmp = 0usize;
        return handle(h, id, &mut tmp as *mut _ as usize);
    }
    if !matches!(attr, 1 | 2 | 8 | 16 | 32 | 48) {
        return INVALID;
    }
    let rc = handle(h, id, out);
    if rc != 0 {
        return rc;
    }
    let s = state();
    let key = (h, guid(id), agent, controller);
    if s.open
        .iter()
        .any(|v| v.0 .0 == h && v.0 .1 == key.1 && v.0 .2 != agent && (v.1 | attr) & 32 != 0)
    {
        return ERR | 15;
    }
    if let Some(v) = s.open.iter_mut().find(|v| v.0 == key && v.1 == attr) {
        if attr & 16 != 0 {
            return ERR | 20;
        }
        v.2 += 1
    } else {
        s.open.push((key, attr, 1))
    }
    0
}
extern "efiapi" fn close_protocol(h: usize, id: usize, agent: usize, controller: usize) -> usize {
    if id == 0 {
        return INVALID;
    }
    let s = state();
    let key = (h, guid(id), agent, controller);
    let Some(i) = s.open.iter().position(|v| v.0 == key) else {
        return NOT_FOUND;
    };
    s.open[i].2 -= 1;
    if s.open[i].2 == 0 {
        s.open.swap_remove(i);
    }
    0
}
extern "efiapi" fn open_info(h: usize, id: usize, out: usize, count: usize) -> usize {
    if id == 0 || out == 0 || count == 0 {
        return INVALID;
    }
    let list: Vec<_> = state()
        .open
        .iter()
        .filter(|v| v.0 .0 == h && v.0 .1 == guid(id))
        .map(|v| [v.0 .2, v.0 .3, v.1 | (v.2 << 32)])
        .collect();
    set(count, list.len());
    if list.is_empty() {
        set(out, 0);
        return 0;
    }
    let mut size = list.len() * 24;
    let rc = pool(4, size, out);
    if rc != 0 {
        return rc;
    }
    buffer(&list, &mut size as *mut _ as usize, get(out))
}
extern "efiapi" fn protocols(h: usize, out: usize, count: usize) -> usize {
    if out == 0 || count == 0 {
        return INVALID;
    }
    let list: Vec<_> = state()
        .protocols
        .iter()
        .filter(|v| v.0 == h)
        .map(|v| v.1)
        .collect();
    if list.is_empty() {
        return NOT_FOUND;
    }
    let rc = pool(4, list.len() * 24, out);
    if rc != 0 {
        return rc;
    }
    let p = get(out);
    set(count, list.len());
    for (i, g) in list.iter().enumerate() {
        let a = p + 8 * list.len() + i * 16;
        set(p + 8 * i, a);
        set(a, g[0] as usize);
        set(a + 8, g[1] as usize)
    }
    0
}
extern "efiapi" fn watchdog(seconds: usize, _code: usize, len: usize, data: usize) -> usize {
    if len > 0 && data == 0 {
        return INVALID;
    }
    let Some((cfg, bar)) = state().watchdog else {
        return if seconds == 0 { 0 } else { unsupported() };
    };
    if seconds > 2000 {
        return INVALID;
    }
    w8(cfg + 0x68, 0);
    if seconds == 0 {
        return 0;
    }
    w16(cfg + 0x60, 3);
    for off in [0, 4] {
        w8(bar + 12, 0x80);
        w8(bar + 12, 0x86);
        w(bar + off, seconds as u32 * 504)
    }
    w8(cfg + 0x68, 2);
    if r8(cfg + 0x68) & 2 == 0 {
        ERR | 7
    } else {
        0
    }
}
const DRIVER: Guid = [0x4d1ab44318a031ab, 0x719f1e26090cc0a5];
extern "efiapi" fn connect(h: usize, list: usize, path: usize, _recursive: usize) -> usize {
    if !state().protocols.iter().any(|p| p.0 == h) {
        return INVALID;
    }
    let drivers = state().protocols.clone();
    let mut result = NOT_FOUND;
    for (id, g, binding) in drivers {
        if g != DRIVER || binding == 0 {
            continue;
        }
        if list != 0 && get(list) != 0 && get(list) != get(binding + 32) {
            continue;
        }
        if state().controllers.iter().any(|v| v.0 == h && v.1 == id) {
            continue;
        }
        let supported: extern "efiapi" fn(usize, usize, usize) -> usize =
            unsafe { core::mem::transmute(get(binding)) };
        let start: extern "efiapi" fn(usize, usize, usize) -> usize =
            unsafe { core::mem::transmute(get(binding + 8)) };
        if supported(binding, h, path) == 0 && start(binding, h, path) == 0 {
            state().controllers.push((h, id, binding));
            result = 0
        }
    }
    result
}
extern "efiapi" fn disconnect(h: usize, driver: usize, child: usize) -> usize {
    if !state().protocols.iter().any(|p| p.0 == h) {
        return INVALID;
    }
    let mut result = NOT_FOUND;
    for item @ (ctrl, id, binding) in state().controllers.clone() {
        if ctrl != h || driver != 0 && driver != id && driver != get(binding + 32) {
            continue;
        }
        let stop: extern "efiapi" fn(usize, usize, usize, usize) -> usize =
            unsafe { core::mem::transmute(get(binding + 16)) };
        if stop(
            binding,
            h,
            usize::from(child != 0),
            if child == 0 {
                0
            } else {
                &child as *const _ as usize
            },
        ) == 0
        {
            if child == 0 {
                state().controllers.retain(|v| *v != item)
            }
            result = 0
        }
    }
    result
}

const BLOCK_IO: Guid = [0x11d26459964e5b21, 0x3b7269c9a000398e];
const DISK_PATH: [u8; 24] = [
    1, 4, 20, 0, 0x52, 0x42, 0x4f, 0x4f, 0x54, 0x01, 0x4e, 0x49, 0x9b, 0x35, 0x4d, 0x38, 0x22,
    0x47, 0x21, 0x10, 127, 255, 4, 0,
];
extern "efiapi" fn write_protected() -> usize {
    ERR | 8
}
extern "efiapi" fn read_blocks(_: usize, media: u32, lba: u64, n: usize, dst: usize) -> usize {
    if media != 1 {
        return ERR | 13;
    }
    if !n.is_multiple_of(512) {
        return ERR | 4;
    }
    if n == 0 {
        return 0;
    }
    if dst == 0 || dst.checked_add(n).is_none() {
        return INVALID;
    }
    let Some(d) = state().disk.as_mut() else {
        return ERR | 12;
    };
    if lba
        .checked_add((n / 512) as u64)
        .is_none_or(|x| x > d.blocks.unwrap_or(0))
    {
        return INVALID;
    }
    for i in 0..n / 512 {
        let sector = unsafe { &mut *((dst + i * 512) as *mut [u8; 512]) };
        if d.read_sector(lba + i as u64, sector).is_err() {
            return ERR | 7;
        }
    }
    0
}
