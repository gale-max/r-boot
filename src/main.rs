#![no_std]
#![no_main]
extern crate alloc;
mod arch;
mod boot;
mod memory;
include!(concat!(env!("OUT_DIR"), "/board.rs"));
mod diagnostics;
mod display;
mod dm;
mod drivers;
mod dtree;
#[cfg(CONFIG_EFI_LOADER)]
mod efi;
mod env;
mod fdt;
mod fs;
#[cfg(imx8mp)]
#[path = "spl/handoff.rs"]
mod handoff;
mod hush;
mod hw;
mod image;
mod net;
mod persist;
mod recovery;
mod shell;
mod system;
mod update;
use bsp::LOAD;
use dm::Model;
use drivers::mtd;
use hw::*;
type Res = Result<(), &'static str>;
#[panic_handler]
fn panic(i: &core::panic::PanicInfo) -> ! {
    say!("{}", i);
    loop {
        core::hint::spin_loop()
    }
}
fn num(s: &str) -> Result<usize, &'static str> {
    usize::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|_| "hex")
}
fn range(p: usize, n: usize) -> Res {
    if p < LOAD || p > bsp::memory_end() || n > bsp::memory_end() - p {
        return Err("load range");
    }
    if memory::lmb::excluded(p, n) {
        return Err("reserved memory");
    }
    Ok(())
}
fn dump(dm: &mut Model, p: usize, n: usize) -> Res {
    if n > 4096
        || memory::lmb::nomap(p, n)
        || !((bsp::DT..=bsp::memory_end()).contains(&p) && n <= bsp::memory_end() - p
            || dm.readable_flash(p, n).is_ok())
    {
        return Err("md range");
    }
    for i in (0..n).step_by(16) {
        let mut line = [32u8; 16];
        use core::fmt::Write;
        let _ = write!(Console, "{:08x}: ", p + i);
        for (j, entry) in line.iter_mut().enumerate() {
            if i + j < n {
                let v = r8(p + i + j);
                let _ = write!(Console, "{:02x} ", v);
                *entry = if v.is_ascii_graphic() { v } else { 46 }
            } else {
                let _ = write!(Console, "   ");
            }
        }
        say!("{}", core::str::from_utf8(&line).unwrap())
    }
    Ok(())
}

struct Monitor {
    diagnostics: diagnostics::Boot,
    dm: Model,
    state: update::State,
    network: net::Network,
    env: env::Env,
    flows: fs::standard::Flows,
    history: shell::History,
    flash: drivers::spi::Flash,
}
impl Monitor {
    fn execute(&mut self, line: &str, depth: usize, budget: &mut usize) -> Res {
        if depth > 8 {
            return Err("script recursion limit");
        }
        if line.len() > 65536 || line.contains('\0') {
            return Err("script size or NUL");
        }
        if cfg!(CONFIG_HUSH_PARSER)
            && !(depth == 0 && line.trim_start().starts_with("setenv bootcmd "))
        {
            return self.hush(line, depth, budget);
        }
        for text in line.lines() {
            let text = text.trim();
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            // Preserve the established interactive setenv bootcmd ...;... syntax.
            let literal = depth == 0 && text.starts_with("setenv bootcmd ");
            let mut start = 0;
            let mut quote = None;
            for (i, c) in text.char_indices() {
                if matches!(c, '\'' | '"') {
                    if quote == Some(c) {
                        quote = None
                    } else if quote.is_none() {
                        quote = Some(c)
                    }
                } else if c == ';' && !literal && quote.is_none() {
                    self.run(text[start..i].trim(), depth, budget)?;
                    start = i + 1;
                }
            }
            if quote.is_some() {
                return Err("unclosed quote");
            }
            self.run(text[start..].trim(), depth, budget)?;
        }
        Ok(())
    }
    fn boot(&mut self, menu: bool, index: Option<&str>, depth: usize, budget: &mut usize) -> Res {
        let cmd = alloc::string::String::from(self.env.get("bootcmd"));
        if cmd.is_empty() {
            return Err("bootcmd is empty");
        }
        let idx = index
            .map(|v| v.parse::<usize>().map_err(|_| "menu index"))
            .transpose()?;
        for (i, line) in cmd.split(';').enumerate() {
            if menu && idx.is_none() {
                say!("{} {}", i + 1, line.trim());
                continue;
            }
            if idx.is_some_and(|v| v != i + 1) {
                continue;
            }
            if !matches!(
                line.split_ascii_whitespace().next(),
                Some("diskboot" | "bootflow" | "booti" | "bootm" | "bootefi" | "run")
            ) {
                return Err("invalid boot entry");
            }
            say!("trying {}", line.trim());
            if let Err(e) = self.execute(line, depth + 1, budget) {
                say!("boot failed {}", e)
            } else {
                return Ok(());
            }
        }
        if menu && idx.is_none() {
            Ok(())
        } else {
            Err("no bootable entry")
        }
    }
    fn run(&mut self, s: &str, depth: usize, budget: &mut usize) -> Res {
        use shell::Kind as K;
        if s.is_empty() {
            return Ok(());
        }
        if s.len() > 2047 {
            return Err("command too long");
        }
        *budget = budget.checked_sub(1).ok_or("script command limit")?;
        let Self {
            dm,
            state,
            network,
            env,
            flows,
            history,
            flash,
            diagnostics,
        } = self;
        let quoted = s
            .strip_prefix("setenv ")
            .and_then(|rest| rest.trim_start().split_once(' '))
            .filter(|(_, val)| val.trim().starts_with('\''));
        let expanded;
        let s = if quoted.is_none() && s.contains('$') {
            expanded = if cfg!(CONFIG_HUSH_PARSER) {
                hush::expand(env, s)?
            } else {
                env.expand(s)?
            };
            &expanded
        } else {
            s
        };
        let mut words = s.split_ascii_whitespace();
        let cmd = words.next().unwrap_or("");
        let (op, instance) = if let Some((key, id)) = cmd.split_once(':') {
            if !Model::is_block(key)
                && !matches!(
                    key,
                    "mdio" | "phy" | "mii" | "i2c" | "tftp" | "dhcp" | "http"
                )
            {
                return Err("instance selector");
            }
            (key, num(id)?)
        } else {
            (cmd, 0)
        };
        let mut a = || words.next().ok_or("missing argument");
        let mut arg = || num(a()?);
        match shell::kind(op)? {
            K::Bool => {
                if op == "false" {
                    return Err("false");
                }
            }
            K::Test => hush::test(op, words)?,
            K::Secure => {
                #[cfg(CONFIG_EFI_LOADER)]
                efi::runtime::command(words)?;
                #[cfg(not(CONFIG_EFI_LOADER))]
                say!(
                    "secure boot {}",
                    if cfg!(CONFIG_SECURE_BOOT) {
                        "enforced"
                    } else {
                        "development"
                    }
                );
            }
            K::History => history.show(words.next())?,
            K::Run => {
                if words.clone().next().is_none() {
                    return Err("run variable");
                }
                for key in words {
                    let script = alloc::string::String::from(self.env.get(key));
                    if script.is_empty() {
                        return Err("unknown script");
                    }
                    self.execute(&script, depth + 1, budget)?;
                }
            }
            K::Source => {
                let p = arg()?;
                let len = num(words.next().unwrap_or(env.get("filesize")))?;
                if !(1..=65536).contains(&len) {
                    return Err("script size");
                }
                range(p, len)?;
                // Copy before execution: a command may load over its own source.
                let script = alloc::string::String::from_utf8(
                    unsafe { core::slice::from_raw_parts(p as *const u8, len) }.to_vec(),
                )
                .map_err(|_| "script UTF8")?;
                self.execute(script.trim_end_matches('\0'), depth + 1, budget)?;
            }
            K::Efi => {
                #[cfg(CONFIG_EFI_LOADER)]
                {
                    let p = arg()?;
                    let len = num(words.next().unwrap_or(env.get("filesize")))?;
                    let rd = words
                        .next()
                        .map(|v| -> Result<_, &'static str> {
                            let (p, n) = v.split_once(':').ok_or("initrd addr:size")?;
                            Ok((num(p)?, num(n)?))
                        })
                        .transpose()?;
                    efi::run(dm, p, len, env.bootargs().unwrap_or(""), rd, None)?
                }
                #[cfg(not(CONFIG_EFI_LOADER))]
                return Err("efi disabled");
            }
            K::Bootflow => flows.command(dm, env, words)?,
            K::Bootdev => {
                if a()? != "list" {
                    return Err("expected list");
                }
                for (name, id) in dm.bootdevs() {
                    say!("{}{} block", name, id)
                }
            }
            K::Bootmeth => {
                if a()? != "list" {
                    return Err("expected list");
                }
                say!("extlinux /extlinux/extlinux.conf /boot/extlinux/extlinux.conf");
                if cfg!(CONFIG_BOOTMETH_EFILOADER) {
                    say!("efi /EFI/BOOT/BOOTAA64.EFI")
                }
            }
            K::Echo => say!("{}", words.collect::<alloc::vec::Vec<_>>().join(" ")),
            K::Setenv => {
                let name = a()?;
                let val = words.collect::<alloc::vec::Vec<_>>().join(" ");
                let value = if val.len() >= 2
                    && ((val.starts_with('\'') && val.ends_with('\''))
                        || (val.starts_with('"') && val.ends_with('"')))
                {
                    &val[1..val.len() - 1]
                } else {
                    &val
                };
                env.set(name, value)?
            }
            K::Saveenv => env.save(dm)?,
            K::Printenv => env.print(words.next()),
            K::Boot => {
                let index = words.next();
                if op == "bootmenu" && index == Some("show") {
                    flows.menu(dm, env, words.next())?
                } else {
                    self.boot(op == "bootmenu", index, depth, budget)?
                }
            }
            K::System => system::command(dm, words)?,
            K::Recovery => recovery::serve(dm, state, network)?,
            K::Ab => state.command(dm, words)?,
            K::Mmu => match words.next() {
                None => arch::mmu::info()?,
                Some("translate") => {
                    let va = num(words.next().unwrap_or(""))?;
                    let (pa, attr) = arch::mmu::translate(va)?;
                    say!("{:x} -> {:x} attr={:02x}", va, pa, attr)
                }
                _ => return Err("mmu [translate addr]"),
            },
            K::Cache => match words.next() {
                Some("flush") => arch::cache::clean_invalidate(
                    num(words.next().unwrap_or(""))?,
                    num(words.next().unwrap_or(""))?,
                )?,
                _ => arch::mmu::info()?,
            },
            K::Write => fs::write::command(dm, op, words)?,
            K::Fdt => dtree::command(env, words)?,
            K::Part => fs::partition::query(dm, env, words)?,
            K::Load => fs::command(dm, op, words, None, Some(env))?,
            K::File | K::Disk => fs::command(dm, op, words, env.bootargs(), None)?,
            K::Lmb => memory::lmb::command(words)?,
            K::Meminfo => memory::info(),
            K::Memtest => memory::test()?,
            K::Help => shell::help(words.next())?,
            K::Pci => {
                dm.pci();
            }
            K::Dm => {
                if matches!(words.clone().next(), Some("remove" | "rescan")) {
                    *flows = Default::default()
                }
                dm.command(words)?
            }
            K::Spi => flash.command(dm, op, words)?,
            K::Mtd => match a()? {
                "list" => {
                    mtd::info(dm)?;
                    flash.list()
                }
                mode @ ("part" | "pread" | "pwrite" | "pupdate" | "perase") => {
                    flash.partition(dm, env, mode, words)?
                }
                "erase" => mtd::erase(dm, num(a()?)?)?,
                mode @ ("read" | "write") => {
                    mtd::transfer(dm, num(a()?)?, num(a()?)?, num(a()?)?, mode == "write")?
                }
                _ => return Err("mtd list|read|write|erase"),
            },
            K::Flinfo => mtd::info(dm)?,
            K::Erase => mtd::erase(dm, arg()?)?,
            K::Crc => {
                let (p, n) = (arg()?, arg()?);
                range(p, n)?;
                let mut crc = !0u32;
                for i in 0..n {
                    crc ^= r8(p + i) as u32;
                    for _ in 0..8 {
                        crc = crc >> 1 ^ ((crc & 1).wrapping_neg() & 0xedb88320);
                    }
                }
                say!("CRC32 {:08x}", !crc)
            }
            K::Dump => dump(dm, arg()?, words.next().map(num).transpose()?.unwrap_or(64))?,
            K::Phy => dm.phy(instance)?.info()?,
            K::Mdio => {
                let action = a()?;
                let mut next = || num(a()?);
                let (phy, reg) = (next()?, next()?);
                let bus = dm.mdio(instance)?;
                match action {
                    "read" => say!("PHY {:x} reg {:x} = {:04x}", phy, reg, bus.read(phy, reg)?),
                    "write" => bus.write(phy, reg, next()?)?,
                    _ => return Err("mdio read|write"),
                }
            }
            K::Dhcp => {
                network.get(dm.nic(instance)?, op, LOAD, "")?;
            }
            K::Network => {
                let p = arg()?;
                let n = network.get(dm.nic(instance)?, op, p, a()?)?;
                env.loaded(p, n)?
            }
            K::Pxe => flows.pxe(dm, env, network, words)?,
            K::Bootm => {
                let (p, n) = (arg()?, arg()?);
                if let Some(f) = words.next() {
                    dtree::select(num(f)?, None)?
                }
                image::boot_with_initrd(dm, p, n, None, env.bootargs())?
            }
            K::Booti => {
                if let Some(f) = words.clone().nth(2) {
                    dtree::select(num(f)?, None)?
                }
                boot::linux(
                    dm,
                    words.next().map(num).transpose()?.unwrap_or(LOAD),
                    words.next(),
                    env.bootargs(),
                )?
            }
            K::Reset | K::Diagnostics | K::DiagnosticsResources | K::Trace => {
                diagnostics.command(dm, op, words)?
            }
            K::Usb | K::Io | K::I2c | K::Flash => {
                let action = a()?;
                #[cfg(CONFIG_USB_STORAGE)]
                if op == "usb"
                    && matches!(action, "start" | "tree" | "storage" | "reset" | "rescan")
                {
                    *flows = Default::default();
                    return dm.usb_list();
                }
                if action == "info" && Model::is_block(op) {
                    dm.block(op, instance)?.info();
                    return Ok(());
                }
                let write = action == "write";
                if action != "read" && !(write && (op == "flash" || Model::is_block(op))) {
                    return Err("expected read");
                }
                let mut next = || num(a()?);
                match op {
                    "i2c" => dm.i2c_read(instance, next()?, next()?, next()?, next()?)?,
                    "flash" => mtd::transfer(dm, next()?, next()?, next()?, write)?,
                    _ => {
                        let (dst, lba) = (next()?, next()?);
                        let n = words.next().map(num).transpose()?.unwrap_or(1);
                        if n == 0 || n > (bsp::memory_end() - LOAD) / 512 || lba > 0x100000000 - n {
                            return Err("block range");
                        }
                        range(dst, n * 512)?;
                        if words.next().is_some() {
                            return Err("extra arguments");
                        }
                        dm.block(op, instance)?
                            .transfer(lba as u32, dst, n, write)?;
                        say!("{}: {} blocks {}", op, n, action);
                    }
                }
            }
        }
        Ok(())
    }
}
#[no_mangle]
pub extern "C" fn main(cookie: usize, spl: usize) -> ! {
    let mut diagnostics = diagnostics::Boot::begin(spl);
    #[cfg(imx8mp)]
    bsp::serial_init();
    let network = net::Network::default();
    say!("RBoot {} DTB={:08x}", bsp::NAME, r(bsp::DT).swap_bytes());
    let mut dm = Model::discover().unwrap_or_else(|e| panic!("DM: {}", e));
    diagnostics.discovered(&dm);
    memory::lmb::init().expect("LMB");
    arch::mmu::enable().expect("MMU");
    #[cfg(CONFIG_EFI_LOADER)]
    efi::runtime::start(&mut dm).expect("EFI variable store");
    let mut state = update::State::load(&mut dm, cookie);
    let startup = state.startup(&mut dm);
    if let Err(e) = startup {
        say!("{}", e)
    }

    let env = env::Env::load(&mut dm);
    let mode = bsp::mode();
    let normal = mode == *b"sys";
    let forced = startup.is_err() || state.pending < 2 || (normal && system::interrupt());
    // Reconcile a completed Linux boot even when the operator requests recovery.
    let os = system::startup(&mut dm, normal, forced);
    if let Err(e) = os {
        say!("system recovery {}", e)
    }
    if mode == *b"web" || normal || os.is_err() {
        if let Err(e) = recovery::serve(&mut dm, &mut state, &network) {
            say!("error {}", e)
        }
    }
    diagnostics.finish();
    let mut monitor = Monitor {
        diagnostics,
        dm,
        state,
        network,
        env,
        flows: Default::default(),
        history: shell::History::new(),
        flash: Default::default(),
    };
    if mode != *b"web" && os.is_ok() && !normal && startup.is_ok() && monitor.env.autoboot() {
        if let Err(e) = monitor.execute("boot", 0, &mut 256) {
            say!("error {}", e)
        }
    }
    loop {
        let result = monitor
            .history
            .prompt()
            .and_then(|line| monitor.execute(line.text(), 0, &mut 256));
        if let Err(e) = result {
            say!("error {}", e)
        }
    }
}

fn enforce_boot() -> bool {
    #[cfg(CONFIG_EFI_LOADER)]
    if efi::runtime::active() {
        return true;
    }
    cfg!(CONFIG_SECURE_BOOT)
}
