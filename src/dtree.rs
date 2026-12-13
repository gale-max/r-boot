//! Linux FDT working copy. DM and LMB continue to use the original, immutable BSP tree.
//! The single monitor is the only writer. Every edit is validated before publishing.
use crate::{bsp, hw::r, range, say, Res};
use alloc::{ffi::CString, format, string::String, vec::Vec};
use core::{
    ffi::{c_char, CStr},
    sync::atomic::{AtomicUsize, Ordering},
};
type Result<T> = core::result::Result<T, &'static str>;
const CAP: usize = 0x200000;
const WORK: usize = bsp::COPY + CAP;
const TEMP: usize = WORK + CAP;
const INPUT: usize = TEMP + CAP;
const _: () = assert!(INPUT + CAP <= bsp::LOAD);
static ACTIVE: AtomicUsize = AtomicUsize::new(bsp::DT);
type Ptr = *mut u8;
type Str = *const c_char;
unsafe extern "C" {
    fn fdt_check_full(blob: Ptr, len: usize) -> i32;
    fn fdt_open_into(src: Ptr, dst: Ptr, n: i32) -> i32;
    fn fdt_pack(p: Ptr) -> i32;
    fn fdt_path_offset(p: Ptr, path: Str) -> i32;
    fn fdt_add_subnode(p: Ptr, parent: i32, name: Str) -> i32;
    fn fdt_del_node(p: Ptr, node: i32) -> i32;
    fn fdt_delprop(p: Ptr, node: i32, name: Str) -> i32;
    fn fdt_setprop(p: Ptr, node: i32, name: Str, data: *const u8, n: i32) -> i32;
    fn fdt_overlay_apply(p: Ptr, overlay: Ptr) -> i32;
    fn fdt_strerror(code: i32) -> Str;
    fn fdt_first_subnode(p: Ptr, node: i32) -> i32;
    fn fdt_next_subnode(p: Ptr, node: i32) -> i32;
    fn fdt_get_name(p: Ptr, node: i32, len: *mut i32) -> Str;
    fn fdt_first_property_offset(p: Ptr, node: i32) -> i32;
    fn fdt_next_property_offset(p: Ptr, prop: i32) -> i32;
    fn fdt_getprop_by_offset(p: Ptr, prop: i32, name: *mut Str, len: *mut i32) -> *const u8;
}
fn check(code: i32) -> Result<i32> {
    if code < 0 {
        say!(
            "libfdt {}",
            unsafe { CStr::from_ptr(fdt_strerror(code)) }.to_string_lossy()
        );
        Err("fdt operation")
    } else {
        Ok(code)
    }
}
fn string(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| "fdt string")
}
pub(crate) fn active() -> usize {
    ACTIVE.load(Ordering::Relaxed)
}
pub fn reset() {
    ACTIVE.store(bsp::DT, Ordering::Relaxed)
}
fn validate(p: usize, len: usize) -> Res {
    if !p.is_multiple_of(8) || !(40..=CAP).contains(&len) {
        return Err("fdt alignment/size");
    }
    let data = unsafe { core::slice::from_raw_parts(p as *const u8, len) };
    crate::fdt::Tree::parse(data)?.walk(|node| {
        if node.insert.is_multiple_of(4) {
            Ok(())
        } else {
            Err("misaligned node")
        }
    })?;
    check(unsafe { fdt_check_full(p as Ptr, len) })?;
    Ok(())
}
fn size(p: usize) -> usize {
    r(p + 4).swap_bytes() as usize
}
fn external(p: usize, limit: Option<usize>) -> Result<usize> {
    range(p, 40)?;
    if !p.is_multiple_of(8) {
        return Err("fdt alignment");
    }
    let n = size(p);
    if limit.is_some_and(|v| v < n) {
        return Err("fdt truncated");
    }
    range(p, n)?;
    validate(p, n)?;
    Ok(n)
}
fn open(src: usize, dst: usize) -> Res {
    validate(src, CAP)?;
    check(unsafe { fdt_open_into(src as Ptr, dst as Ptr, CAP as i32) })?;
    Ok(())
}
fn publish() -> Res {
    check(unsafe { fdt_pack(TEMP as Ptr) })?;
    validate(TEMP, CAP)?;
    unsafe { core::ptr::copy_nonoverlapping(TEMP as *const u8, WORK as Ptr, size(TEMP)) }
    ACTIVE.store(WORK, Ordering::Relaxed);
    Ok(())
}
pub fn select(p: usize, limit: Option<usize>) -> Res {
    if p == bsp::DT {
        reset();
        return Ok(());
    }
    if p == WORK && active() == WORK {
        return Ok(());
    }
    external(p, limit)?;
    check(unsafe { fdt_open_into(p as Ptr, TEMP as Ptr, CAP as i32) })?;
    publish()
}
fn node(p: usize, path: &str) -> Result<i32> {
    check(unsafe { fdt_path_offset(p as Ptr, string(path)?.as_ptr()) })
}
fn set(p: usize, id: i32, key: &str, b: &[u8]) -> Res {
    check(unsafe {
        fdt_setprop(
            p as Ptr,
            id,
            string(key)?.as_ptr(),
            b.as_ptr(),
            b.len() as i32,
        )
    })?;
    Ok(())
}
pub fn handoff(rd: Option<(usize, usize)>, args: Option<&str>) -> Result<usize> {
    let src = active();
    if rd.is_none() && args.is_none() && src == bsp::DT {
        return Ok(src);
    }
    let p = bsp::COPY;
    open(src, p)?;
    let mut id = unsafe { fdt_path_offset(p as Ptr, c"/chosen".as_ptr()) };
    if id == -1 {
        id = unsafe { fdt_add_subnode(p as Ptr, 0, c"chosen".as_ptr()) }
    }
    check(id)?;
    if let Some((addr, n)) = rd {
        set(p, id, "linux,initrd-start", &addr.to_be_bytes())?;
        set(p, id, "linux,initrd-end", &(addr + n).to_be_bytes())?;
    } else {
        for key in [c"linux,initrd-start", c"linux,initrd-end"] {
            let rc = unsafe { fdt_delprop(p as Ptr, id, key.as_ptr()) };
            if rc != -1 {
                check(rc)?;
            }
        }
    }
    if let Some(args) = args {
        if args.len() > 2047 {
            return Err("bootargs length");
        }
        set(p, id, "bootargs", string(args)?.as_bytes_with_nul())?;
    }
    check(unsafe { fdt_pack(p as Ptr) })?;
    validate(p, CAP)?;
    Ok(p)
}
fn overlay() -> Res {
    check(unsafe { fdt_overlay_apply(TEMP as Ptr, INPUT as Ptr) })?;
    validate(TEMP, CAP)
}
pub fn files(
    base: Option<&str>,
    overlays: &[String],
    mut read: impl FnMut(&str, &mut [u8]) -> Result<usize>,
) -> Res {
    let mut load = |path: &str| {
        let len = read(path, unsafe {
            core::slice::from_raw_parts_mut(INPUT as Ptr, CAP)
        })?;
        validate(INPUT, len)
    };
    if let Some(path) = base {
        load(path)?;
        open(INPUT, TEMP)?
    } else {
        open(bsp::DT, TEMP)?
    }
    for path in overlays {
        load(path)?;
        overlay()?
    }
    publish()
}
fn value(s: &str) -> Result<Vec<u8>> {
    if let Some(s) = s.strip_prefix('<') {
        let mut out = Vec::new();
        for x in s
            .strip_suffix('>')
            .ok_or("expected >")?
            .split_ascii_whitespace()
        {
            let v = if let Some(hex) = x.strip_prefix("0x") {
                u32::from_str_radix(hex, 16)
            } else {
                x.parse()
            };
            out.extend_from_slice(&v.map_err(|_| "fdt cell")?.to_be_bytes())
        }
        Ok(out)
    } else if let Some(s) = s.strip_prefix('[') {
        s.strip_suffix(']')
            .ok_or("expected ]")?
            .split_ascii_whitespace()
            .map(|x| u8::from_str_radix(x, 16).map_err(|_| "fdt byte"))
            .collect()
    } else if s.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(string(s.trim_matches('"'))?.into_bytes_with_nul())
    }
}
fn display(bytes: &[u8]) -> String {
    if let Some(s) = bytes.strip_suffix(&[0]) {
        if !s.is_empty()
            && s.iter()
                .all(|b| b.is_ascii_graphic() || *b == 32 || *b == 0)
        {
            return String::from_utf8_lossy(s).replace('\0', " ");
        }
    }
    let mut text = String::new();
    if bytes.len().is_multiple_of(4) {
        for cell in bytes.chunks_exact(4) {
            text.push_str(&format!(
                "0x{:x} ",
                u32::from_be_bytes(cell.try_into().unwrap())
            ))
        }
    } else {
        for v in bytes {
            text.push_str(&format!("{v:02x} "))
        }
    }
    text.pop();
    text
}
fn show(id: i32, filter: Option<&str>, depth: usize, max: usize) -> Result<Option<String>> {
    let p = active() as Ptr;
    let pad = "  ".repeat(depth);
    let name = unsafe { fdt_get_name(p, id, core::ptr::null_mut()) };
    if name.is_null() {
        return Err("fdt node");
    }
    if filter.is_none() {
        say!(
            "{}{} {{",
            pad,
            unsafe { CStr::from_ptr(name) }.to_string_lossy()
        )
    }
    let mut prop = unsafe { fdt_first_property_offset(p, id) };
    while prop >= 0 {
        let mut key = core::ptr::null();
        let mut n = 0;
        let data = unsafe { fdt_getprop_by_offset(p, prop, &mut key, &mut n) };
        if data.is_null() || key.is_null() || n < 0 {
            return Err("fdt property");
        }
        let key = unsafe { CStr::from_ptr(key) }.to_string_lossy();
        if filter.is_none_or(|f| key == f) {
            if n > 4096 {
                if filter.is_some() {
                    return Err("property too large");
                }
                say!("{}  {} [{} bytes]", pad, key, n)
            } else {
                let text = display(unsafe { core::slice::from_raw_parts(data, n as usize) });
                if filter.is_some() {
                    return Ok(Some(text));
                }
                say!("{}  {} = {}", pad, key, text)
            }
        }
        prop = unsafe { fdt_next_property_offset(p, prop) };
    }
    if filter.is_some() {
        return Err("property missing");
    }
    if depth < max {
        let mut sub = unsafe { fdt_first_subnode(p, id) };
        while sub >= 0 {
            show(sub, None, depth + 1, max)?;
            sub = unsafe { fdt_next_subnode(p, sub) }
        }
    }
    say!("{}}}", pad);
    Ok(None)
}
pub fn command(env: &mut crate::env::Env, mut a: core::str::SplitAsciiWhitespace) -> Res {
    let mut next = || a.next().ok_or("fdt argument");
    let op = next()?;
    match op {
        "addr" => {
            if let Some(p) = a.next() {
                select(crate::num(p)?, a.next().map(crate::num).transpose()?)?
            }
            say!("working fdt {:x}", active())
        }
        "reset" => reset(),
        "header" => {
            validate(active(), CAP)?;
            say!(
                "fdt {:x} size {:x} version {}",
                active(),
                size(active()),
                r(active() + 20).swap_bytes()
            )
        }
        "print" | "list" | "get" => {
            let var = if op == "get" {
                if next()? != "value" {
                    return Err("fdt get value var path key");
                }
                Some(next()?)
            } else {
                None
            };
            let path = a.next().unwrap_or("/");
            let key = a.next();
            if var.is_some() && key.is_none() {
                return Err("property required");
            }
            if let Some(v) = show(
                node(active(), path)?,
                key,
                0,
                if op == "list" { 1 } else { crate::fdt::DEPTH },
            )? {
                if let Some(k) = var {
                    env.set(k, &v)?
                } else {
                    say!("{}", v)
                }
            }
        }
        "export" => {
            let dst = crate::num(next()?)?;
            open(active(), TEMP)?;
            check(unsafe { fdt_pack(TEMP as Ptr) })?;
            let n = size(TEMP);
            range(dst, n)?;
            unsafe { core::ptr::copy_nonoverlapping(TEMP as *const u8, dst as Ptr, n) }
            env.loaded(dst, n)?;
            say!("fdt {} bytes at {:x}", n, dst)
        }
        "apply" => {
            let p = crate::num(next()?)?;
            let n = external(p, a.next().map(crate::num).transpose()?)?;
            open(active(), TEMP)?;
            unsafe { core::ptr::copy_nonoverlapping(p as *const u8, INPUT as Ptr, n) }
            overlay()?;
            publish()?
        }
        "set" | "rm" | "mknode" => {
            open(active(), TEMP)?;
            let id = node(TEMP, next()?)?;
            match op {
                "set" => {
                    let key = next()?;
                    set(TEMP, id, key, &value(&a.collect::<Vec<_>>().join(" "))?)?
                }
                "mknode" => {
                    check(unsafe { fdt_add_subnode(TEMP as Ptr, id, string(next()?)?.as_ptr()) })?;
                }
                _ => {
                    if let Some(key) = a.next() {
                        check(unsafe { fdt_delprop(TEMP as Ptr, id, string(key)?.as_ptr()) })?;
                    } else {
                        if id == 0 {
                            return Err("root node");
                        }
                        check(unsafe { fdt_del_node(TEMP as Ptr, id) })?;
                    }
                }
            }
            publish()?
        }
        _ => return Err("fdt addr|reset|header|print|list|get|mknode|set|rm|apply|export"),
    }
    Ok(())
}
