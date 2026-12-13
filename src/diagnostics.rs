use crate::{
    bsp, dm,
    dm::early::{self, Kind},
    say, Res,
};
use core::arch::asm;
fn ticks() -> u64 {
    let t;
    unsafe { asm!("isb","mrs {},cntpct_el0",out(reg)t,options(nostack)) }
    t
}
fn elapsed(name: &str, from: u64, to: u64, hz: u64) {
    if let Some(us) = to
        .wrapping_sub(from)
        .saturating_mul(1_000_000)
        .checked_div(hz)
    {
        say!("{} {} us", name, us);
    }
}
pub struct Boot {
    start: u64,
    dm: u64,
    ready: u64,
    #[cfg(imx8mp)]
    report: Option<crate::handoff::Report>,
}
impl Boot {
    pub fn begin(_spl: usize) -> Self {
        let start = ticks();
        #[cfg(imx8mp)]
        let report = if _spl == crate::handoff::ADDRESS {
            // Only this fixed OCRAM window is read, before the MMU is enabled.
            let words =
                unsafe { core::ptr::read_volatile(_spl as *const [u64; crate::handoff::WORDS]) };
            crate::handoff::Report::decode(words)
        } else {
            None
        };
        Self {
            start,
            dm: 0,
            ready: 0,
            #[cfg(imx8mp)]
            report,
        }
    }
    pub fn discovered(&mut self, _dm: &dm::Model) {
        self.dm = ticks();
        #[cfg(imx8mp)]
        if let Some(r) = self.report {
            if !_dm
                .ram()
                .is_ok_and(|m| m.base as u64 == r.base && m.size as u64 == r.size)
            {
                self.report = None;
                say!("spl ram mismatch");
            }
        }
    }
    pub fn finish(&mut self) {
        self.ready = ticks()
    }
    fn trace(&self) {
        #[cfg(imx8mp)]
        if let Some(r) = self.report {
            say!("spl devices={} image crc={:08x}", r.devices, r.crc);
            for (i, s) in ["early dm", "ram probe", "layout", "image copy"]
                .iter()
                .enumerate()
            {
                if i == 2 && r.slot != 0 {
                    let name = ["sd", "emmc-boot0", "emmc-boot1", "spi-nor"][r.medium as usize];
                    say!(
                        "source={} slot={} version={}",
                        name,
                        if r.slot == 1 { "a" } else { "b" },
                        r.version
                    );
                    if r.via_atf {
                        say!("handoff=tf-a bl31 to bl33")
                    }
                    elapsed(
                        match r.medium {
                            0 => "sd load and verify",
                            3 => "spi load and verify",
                            _ => "emmc load and verify",
                        },
                        r.ticks[i],
                        r.media_done,
                        r.hz,
                    );
                    elapsed(s, r.media_done, r.ticks[i + 1], r.hz)
                } else {
                    elapsed(s, r.ticks[i], r.ticks[i + 1], r.hz)
                }
            }
        }
        let hz: u64;
        unsafe { asm!("mrs {},cntfrq_el0",out(reg)hz,options(nostack)) }
        elapsed("main dm", self.start, self.dm, hz);
        elapsed("main init", self.dm, self.ready, hz);
    }
    pub fn command(
        &self,
        dm: &dm::Model,
        op: &str,
        mut args: core::str::SplitAsciiWhitespace,
    ) -> Res {
        let arg = args.next();
        if args.next().is_some() {
            return Err("extra argument");
        }
        match (op, arg) {
            ("reset", None) => bsp::reset(),
            ("boottrace", Some("show") | None) => self.trace(),
            ("ddr", Some("training" | "info") | None) => {
                let ram = dm.ram()?;
                say!("ram base={:#x} bytes={:#x}", ram.base, ram.size);
                #[cfg(imx8mp)]
                if let Some(r) = self.report {
                    say!(
                        "spl tested={:#x}+{:#x} attempts={}",
                        r.scratch,
                        r.tested,
                        r.attempts
                    );
                    if r.mts == 0 {
                        say!("prepared ram, no phy training")
                    } else {
                        say!("ddr {} MT/s", r.mts)
                    }
                    return Ok(());
                }
                say!("no spl report");
            }
            (_, Some("list")) => {
                let kind = match op {
                    "clk" => Kind::Clock,
                    "reset" => Kind::Reset,
                    "gpio" => Kind::Gpio,
                    "regulator" => Kind::Regulator,
                    "pinctrl" => Kind::Pinctrl,
                    "power" => Kind::Power,
                    "syscon" => Kind::Syscon,
                    _ => return Err("resource"),
                };
                let tree = bsp::fdt()?;
                let mut count = 0;
                tree.walk(|n| {
                    if n.enabled && early::classify(n) == kind {
                        count += 1;
                        say!("{} {} phandle={}", op, n.name, n.width("phandle", 0)?);
                        if kind == Kind::Clock && n.prop("clock-frequency").is_some() {
                            say!("{} Hz", n.width("clock-frequency", 0)?)
                        }
                    }
                    Ok(())
                })?;
                say!("{} providers={}", op, count);
            }
            ("boottrace", Some("early")) => {
                let model = early::Model::scan(&bsp::fdt()?)?;
                model.ordered(|k, n| {
                    say!("{:?} {}", k, n.name);
                    Ok(())
                })?;
                if let Ok(r) = model.ram() {
                    say!("early ram bytes={:#x}", r.size)
                }
            }
            _ => return Err("diagnostic argument"),
        }
        Ok(())
    }
}
