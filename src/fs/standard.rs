//! Local standard boot. Keep descriptions, never open disks or DMA resources.
use super::*;
use crate::env::Env;
use alloc::{format, string::String, vec, vec::Vec};
const CONFIGS: [&str; 2] = ["/extlinux/extlinux.conf", "/boot/extlinux/extlinux.conf"];
#[cfg(CONFIG_BOOTMETH_EFILOADER)]
const EFI: &str = "/EFI/BOOT/BOOTAA64.EFI";
const MAX_FLOWS: usize = 64;

#[derive(Default)]
struct Entry {
    label: String,
    title: String,
    dtb: Option<String>,
    overlays: Vec<String>,
    kernel: String,
    initrd: String,
    append: String,
    default: bool,
}
struct Flow {
    dev: &'static str,
    unit: usize,
    part: usize,
    fs: &'static str,
    conf: &'static str,
    entry: Entry,
}
#[derive(Default)]
pub struct Flows {
    list: Vec<Flow>,
    selected: usize,
    pxe: Option<(String, Vec<Entry>)>,
}
fn split(line: &str) -> (&str, &str) {
    let line = line.trim();
    let i = line.find(char::is_whitespace).unwrap_or(line.len());
    (&line[..i], line[i..].trim())
}
fn path(conf: &str, value: &str) -> Result<String> {
    if value.is_empty() || value.len() > 512 || value.contains(',') {
        return Err("extlinux path");
    }
    let mut components = Vec::new();
    if !value.starts_with('/') {
        components.extend(
            conf.rsplit_once('/')
                .ok_or("config path")?
                .0
                .split('/')
                .filter(|x| !x.is_empty()),
        );
    }
    for x in value.split('/') {
        match x {
            "" | "." => {}
            ".." => {
                components.pop().ok_or("path above root")?;
            }
            _ => components.push(x),
        }
    }
    Ok(format!("/{}", components.join("/")))
}
fn parse(conf: &str, text: &str) -> Result<Vec<Entry>> {
    if text.contains('\0') {
        return Err("extlinux NUL");
    }
    let mut out: Vec<Entry> = Vec::new();
    let mut default = "";
    let mut global = "";
    for line in text.lines() {
        let (key, value) = split(line);
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        if line.len() > 2048 {
            return Err("extlinux line");
        }
        match key.to_ascii_lowercase().as_str() {
            "default" => default = value,
            "label" => {
                if out.len() >= 32
                    || value.is_empty()
                    || value.len() > 80
                    || value.contains(char::is_whitespace)
                    || out.iter().any(|e| e.label == value)
                {
                    return Err("extlinux label");
                }
                out.push(Entry {
                    label: value.into(),
                    ..Entry::default()
                });
            }
            "append" if out.is_empty() => global = value,
            "menu" if out.is_empty() => {}
            "timeout" | "prompt" | "say" => {}
            key => {
                let e = out.last_mut().ok_or("extlinux label required")?;
                match key {
                    "linux" | "kernel" => e.kernel = path(conf, value)?,
                    "initrd" => e.initrd = path(conf, value)?,
                    "append" => e.append = value.into(),
                    "menu" => {
                        let (sub, arg) = split(value);
                        if sub.eq_ignore_ascii_case("label") {
                            e.title = arg.into()
                        }
                        if sub.eq_ignore_ascii_case("default") {
                            e.default = true
                        }
                    }
                    "fdt" | "devicetree" => {
                        e.dtb = Some(if value == "-" {
                            String::new()
                        } else {
                            path(conf, value)?
                        })
                    }
                    "fdtoverlays" | "devicetree-overlay" => {
                        for item in value.split_ascii_whitespace() {
                            if e.overlays.len() >= 8 {
                                return Err("overlay limit");
                            }
                            e.overlays.push(path(conf, item)?)
                        }
                    }
                    _ => return Err("unsupported extlinux directive"),
                }
            }
        }
    }
    if out.is_empty() {
        return Err("no extlinux labels");
    }
    for e in &mut out {
        if e.kernel.is_empty() {
            return Err("missing kernel");
        }
        if e.append.is_empty() {
            e.append = global.into()
        }
    }
    let first = if default.is_empty() {
        out.iter().position(|e| e.default).unwrap_or(0)
    } else {
        out.iter()
            .position(|e| e.label == default)
            .ok_or("unknown default label")?
    };
    let entry = out.remove(first);
    out.insert(0, entry);
    Ok(out)
}
impl Flow {
    fn boot(&self, dm: &mut Model, env: &Env) -> Res {
        let e = &self.entry;
        let cmd = match e.append.as_str() {
            "-" => Some(String::new()),
            "" => env.bootargs().map(String::from),
            line => Some(env.expand(line)?),
        };
        let (_, mut fs) = mount(Volume::open(dm.block(self.dev, self.unit)?, self.part)?)?;
        #[cfg(CONFIG_BOOTMETH_EFILOADER)]
        if self.conf == EFI {
            let len = load(&mut *fs, EFI, bsp::LOAD)?;
            drop(fs);
            return crate::efi::run(
                dm,
                bsp::LOAD,
                len,
                env.bootargs().unwrap_or(""),
                None,
                Some((self.dev, self.unit)),
            );
        }
        if e.dtb.is_some() || !e.overlays.is_empty() {
            crate::dtree::files(
                e.dtb.as_deref().filter(|s| !s.is_empty()),
                &e.overlays,
                |path, buf| {
                    let n = fs.len(path)?;
                    fs.read(path, buf.get_mut(..n).ok_or("dtb size")?)?;
                    Ok(n)
                },
            )?;
        }
        say!(
            "trying {} {:x}:{:x} {}",
            self.dev,
            self.unit,
            self.part,
            e.label
        );
        let init = if e.initrd.is_empty() { "-" } else { &e.initrd };
        let result = boot_files(dm, fs, &e.kernel, Some(init), cmd.as_deref());
        if e.dtb.is_some() || !e.overlays.is_empty() {
            crate::dtree::reset()
        }
        result
    }
}
impl Flows {
    fn partition(
        &mut self,
        dm: &mut Model,
        dev: &'static str,
        unit: usize,
        record: &partition::Part,
        methods: &str,
    ) -> Res {
        let part = record.id;
        let (name, mut fs) = mount(Volume::from_part(dm.block(dev, unit)?, record)?)?;
        for method in methods.split_ascii_whitespace() {
            match method {
                "extlinux" => {
                    let result = (|| -> Res {
                        for conf in CONFIGS {
                            let Ok(len) = fs.len(conf) else { continue };
                            if len == 0 || len > 32768 {
                                return Err("extlinux size");
                            }
                            let mut data = vec![0; len];
                            fs.read(conf, &mut data)?;
                            let entries = parse(
                                conf,
                                core::str::from_utf8(&data).map_err(|_| "extlinux encoding")?,
                            )?;
                            for entry in entries {
                                if self.list.len() == MAX_FLOWS {
                                    return Err("bootflow limit");
                                }
                                self.list.push(Flow {
                                    dev,
                                    unit,
                                    part,
                                    fs: name,
                                    conf,
                                    entry,
                                });
                            }
                            break;
                        }
                        Ok(())
                    })();
                    if let Err(e) = result {
                        say!("skip extlinux {}{}:{:x} {}", dev, unit, part, e)
                    }
                }
                #[cfg(CONFIG_BOOTMETH_EFILOADER)]
                "efi" => {
                    if self.list.len() < MAX_FLOWS && fs.len(EFI).is_ok() {
                        self.list.push(Flow {
                            dev,
                            unit,
                            part,
                            fs: name,
                            conf: EFI,
                            entry: Entry {
                                label: "efi".into(),
                                title: "ARM64 EFI".into(),
                                kernel: EFI.into(),
                                ..Default::default()
                            },
                        });
                    }
                }
                _ => return Err("unknown boot method"),
            }
        }
        Ok(())
    }
    fn scan(&mut self, dm: &mut Model, env: &Env, target: Option<&str>) -> Res {
        self.list.clear();
        self.selected = 0;
        let methods = match env.get("bootmeths") {
            "" if cfg!(CONFIG_BOOTMETH_EFILOADER) => "extlinux efi",
            "" => "extlinux",
            v => v,
        };
        let mut seen = 0;
        for name in methods.split_ascii_whitespace() {
            let bit = match name {
                "extlinux" => 1,
                "efi" if cfg!(CONFIG_BOOTMETH_EFILOADER) => 2,
                _ => return Err("unknown boot method"),
            };
            if seen & bit != 0 {
                return Err("duplicate boot method");
            }
            seen |= bit;
        }
        let mut devices = Vec::new();
        let order = target.unwrap_or(env.get("boot_targets"));
        let available = dm.bootdevs();
        for token in order.split_ascii_whitespace() {
            for &pair in &available {
                if (token == pair.0 || token == format!("{}{}", pair.0, pair.1))
                    && !devices.contains(&pair)
                {
                    devices.push(pair)
                }
            }
        }
        if order.is_empty() {
            devices.extend(available)
        }
        for (dev, unit) in devices {
            let table = match dm
                .block(dev, unit)
                .and_then(|mut d| partition::scan(&mut d))
            {
                Ok(t) => t,
                Err(e) => {
                    say!("skip {}{} {}", dev, unit, e);
                    continue;
                }
            };
            for part in table.parts {
                if let Err(e) = self.partition(dm, dev, unit, &part, methods) {
                    say!("skip {}{}:{:x} {}", dev, unit, part.id, e)
                }
                if self.list.len() == MAX_FLOWS {
                    break;
                }
            }
        }
        say!("{} bootflows", self.list.len());
        if self.list.is_empty() {
            return Err("no bootflows");
        }
        Ok(())
    }
    fn list(&self) {
        for (i, f) in self.list.iter().enumerate() {
            say!(
                "{}{} {}{}:{:x} {} {} {}",
                if i == self.selected { "*" } else { " " },
                i,
                f.dev,
                f.unit,
                f.part,
                f.fs,
                f.entry.label,
                f.entry.title
            )
        }
    }
    fn current(&self) -> Result<&Flow> {
        self.list.get(self.selected).ok_or("scan first")
    }
    pub fn command(
        &mut self,
        dm: &mut Model,
        env: &Env,
        mut words: core::str::SplitAsciiWhitespace,
    ) -> Res {
        match words.next() {
            Some("scan") => {
                let mut boot = false;
                let mut list = false;
                let mut target = None;
                for arg in words {
                    if let Some(flags) = arg.strip_prefix('-') {
                        for c in flags.chars() {
                            match c {
                                'b' => boot = true,
                                'l' => list = true,
                                _ => return Err("scan [-lb] [device]"),
                            }
                        }
                    } else if target.replace(arg).is_some() {
                        return Err("one device");
                    }
                }
                self.scan(dm, env, target)?;
                if list {
                    self.list()
                }
                if boot {
                    for (i, f) in self.list.iter().enumerate() {
                        self.selected = i;
                        if let Err(e) = f.boot(dm, env) {
                            say!("boot failed {}", e)
                        } else {
                            return Ok(());
                        }
                    }
                    return Err("no bootable flow");
                }
            }
            Some("list") => self.list(),
            Some("select") => {
                let key = next(&mut words)?;
                let index = if let Ok(i) = key.parse::<usize>() {
                    i
                } else {
                    let mut ids = self
                        .list
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| f.entry.label == key);
                    let i = ids.next().ok_or("unknown label")?.0;
                    if ids.next().is_some() {
                        return Err("ambiguous label");
                    }
                    i
                };
                self.list.get(index).ok_or("bootflow index")?;
                self.selected = index;
            }
            Some("info") => {
                let f = self.current()?;
                say!(
                    "{}{}:{:x} {} {} {}",
                    f.dev,
                    f.unit,
                    f.part,
                    f.fs,
                    f.conf,
                    f.entry.label
                );
                say!(
                    "kernel {} initrd {} append {}",
                    f.entry.kernel,
                    f.entry.initrd,
                    f.entry.append
                )
            }
            Some("boot") => self.current()?.boot(dm, env)?,
            _ => return Err("bootflow scan [-lb] [device]|list|select index|info|boot"),
        }
        Ok(())
    }
}
impl Flows {
    pub fn menu(&mut self, dm: &mut Model, env: &Env, timeout: Option<&str>) -> Res {
        use crate::hw::*;
        if self.list.is_empty() {
            self.scan(dm, env, None)?
        }
        let delay = timeout
            .unwrap_or("5")
            .parse::<u16>()
            .map_err(|_| "menu timeout")?;
        let screen = crate::bsp::framebuffer().map(crate::display::Menu);
        let draw = |index: usize| {
            if let Some(m) = &screen {
                m.draw(index, self.list.len(), |i| {
                    let f = &self.list[i];
                    let e = &f.entry;
                    alloc::format!(
                        "{}    {}{}:{:x}  /  {}",
                        if e.title.is_empty() {
                            &e.label
                        } else {
                            &e.title
                        },
                        f.dev,
                        f.unit,
                        f.part,
                        f.fs
                    )
                });
            }
        };
        draw(self.selected);
        #[cfg(CONFIG_USB_STORAGE)]
        let mut keyboard = dm.keyboard();
        #[cfg(CONFIG_USB_STORAGE)]
        if keyboard.is_some() {
            say!("usb hid keyboard");
        }
        let mut deadline = ms() + delay as i64 * 1000;
        say!("boot menu: arrows, enter, q to cancel");
        self.list();
        loop {
            if deadline >= 0 && ms() >= deadline {
                break;
            }
            let key = (rx_ready()).then(receive);
            #[cfg(CONFIG_USB_STORAGE)]
            let key = key.or_else(|| keyboard.as_mut()?.poll());
            let Some(c) = key else { continue };
            deadline = -1;
            let n = self.list.len();
            match c {
                b'q' | 3 => return Ok(()),
                10 | 13 => break,
                b'A' | b'k' => self.selected = (self.selected + n - 1) % n,
                b'B' | b'j' => self.selected = (self.selected + 1) % n,
                b'0'..=b'9' if ((c - b'0') as usize) < n => self.selected = (c - b'0') as usize,
                _ => continue,
            }
            draw(self.selected);
            self.list()
        }
        #[cfg(CONFIG_USB_STORAGE)]
        drop(keyboard);
        self.current()?.boot(dm, env)
    }
    pub fn pxe(
        &mut self,
        dm: &mut Model,
        env: &mut Env,
        net: &mut crate::net::Network,
        mut args: core::str::SplitAsciiWhitespace,
    ) -> Res {
        let action = args.next().unwrap_or("boot");
        if action == "get" {
            self.pxe = None;
            let loc = args.next().unwrap_or("pxelinux.cfg/default");
            let server = env.get("serverip");
            let (server, path) = loc.split_once(':').unwrap_or((
                if server.is_empty() {
                    "10.0.2.2"
                } else {
                    server
                },
                loc,
            ));
            let p = bsp::LOAD;
            let n = net.get(dm.nic(0)?, "tftp", p, &format!("{server}:{path}"))?;
            if !(1..=32768).contains(&n) {
                return Err("pxe config size");
            }
            let bytes = unsafe { core::slice::from_raw_parts(p as *const u8, n) };
            // PXELINUX relative paths are rooted at the boot file directory.
            let file = path
                .strip_suffix("pxelinux.cfg/default")
                .map(|prefix| format!("/{prefix}default"))
                .unwrap_or_else(|| format!("/{path}"));
            let entries = parse(
                &file,
                core::str::from_utf8(bytes).map_err(|_| "pxe encoding")?,
            )?;
            self.pxe = Some((server.into(), entries));
        }
        let (server, entries) = self.pxe.as_ref().ok_or("pxe get first")?;
        if matches!(action, "get" | "list") {
            for e in entries {
                say!("pxe {} {}", e.label, e.kernel)
            }
            return Ok(());
        }
        if action != "boot" {
            return Err("pxe get|list|boot");
        }
        let e = match args.next() {
            None => &entries[0],
            Some(name) => entries
                .iter()
                .find(|e| e.label == name)
                .ok_or("pxe label")?,
        };
        let mut fetch = |path: &str, dst: usize| {
            net.get(
                dm.nic(0)?,
                "tftp",
                dst,
                &format!("{}:{}", server, path.trim_start_matches('/')),
            )
        };
        let p = bsp::LOAD;
        if e.dtb.is_some() || !e.overlays.is_empty() {
            crate::dtree::files(
                e.dtb.as_deref().filter(|v| !v.is_empty()),
                &e.overlays,
                |path, buf| {
                    let n = fetch(path, p)?;
                    let b = buf.get_mut(..n).ok_or("dtb size")?;
                    b.copy_from_slice(unsafe { core::slice::from_raw_parts(p as *const u8, n) });
                    Ok(n)
                },
            )?
        }
        let n = fetch(&e.kernel, p)?;
        if n < 64 {
            return Err("pxe image short");
        }
        let d = (p + n + 4095) & !4095;
        let rd = if e.initrd.is_empty() {
            None
        } else {
            let bytes = fetch(&e.initrd, d)?;
            let dst = lmb::find(bytes, 4096, p + n, bsp::memory_end())?;
            unsafe { core::ptr::copy(d as *const u8, dst as *mut u8, bytes) }
            Some((dst, bytes))
        };
        let line = env.expand(&e.append)?;
        let args = if line.is_empty() {
            env.bootargs()
        } else {
            Some(line.as_str())
        };
        if crate::hw::r(p + 56) == 0x644d5241 {
            if crate::hw::r64(p + 16) as usize > n {
                return Err("pxe image truncated");
            }
            crate::boot::launch(dm, p, rd, args)
        } else {
            crate::image::boot_with_initrd(dm, p, n, rd, args)
        }
    }
}
