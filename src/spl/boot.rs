//! Shared pre-DRAM boot flow. Only a checked RAM stage can relocate an image.
use crate::{
    early, fdt,
    handoff::Report,
    spl::{self, LoadError},
    Ready, Region,
};
pub struct Discovered(Region);
pub struct Tested(Ready);
pub struct Boot<S> {
    state: S,
    report: Report,
}
pub struct Payload<'a> {
    pub source: Region,
    pub destination: Region,
    pub protected: &'a [Region],
    pub crc: u32,
}
impl Boot<Discovered> {
    pub fn discover<'a>(
        blob: &'a [u8],
        hz: u64,
        ticks: impl Fn() -> u64,
        visit: impl FnMut(early::Kind, fdt::Node<'a>) -> Result<(), &'static str>,
    ) -> Result<Self, &'static str> {
        let mut report = Report {
            hz,
            ..Report::default()
        };
        report.ticks[0] = ticks();
        let tree = fdt::Tree::parse(blob)?;
        let graph = early::Model::scan(&tree)?;
        let ram = graph.ram()?;
        report.devices = graph.ordered(visit)? as u64;
        report.ticks[1] = ticks();
        Ok(Self {
            state: Discovered(Region {
                start: ram.base as u64,
                bytes: ram.size as u64,
            }),
            report,
        })
    }
    pub fn bank(&self) -> Region {
        self.state.0
    }
    /// Accept the result of either the cold or prepared memory path.
    pub fn tested(self, ready: Ready, now: u64) -> Result<Boot<Tested>, LoadError> {
        if ready.bank != self.bank() {
            return Err(LoadError::Layout);
        }
        let mut report = self.report;
        report.ticks[2] = now;
        report.base = ready.bank.start;
        report.size = ready.bank.bytes;
        report.tested = ready.tested.bytes;
        report.scratch = ready.tested.start;
        report.attempts = ready.attempts as u64;
        report.mts = ready.selected.map_or(0, |v| v.1 as u64);
        Ok(Boot {
            state: Tested(ready),
            report,
        })
    }
}
impl Boot<Tested> {
    /// # Safety
    /// BSP must own the mapped physical bank with caches off. Source must be
    /// initialized. Protected regions must cover dtb and all other live objects.
    pub unsafe fn relocate(
        mut self,
        dtb: &[u8],
        p: Payload,
        ticks: impl Fn() -> u64,
        watchdog: impl FnMut(),
    ) -> Result<Report, LoadError> {
        let ready = &self.state.0;
        spl::layout(ready, p.source, p.destination, p.protected)?;
        spl::check_dtb(dtb, dtb.len())?;
        let ram = fdt::Tree::parse(dtb)
            .and_then(|t| early::Model::scan(&t))
            .and_then(|m| m.ram())
            .map_err(|_| LoadError::Dtb)?;
        if ram.base as u64 != ready.bank.start || ram.size as u64 != ready.bank.bytes {
            return Err(LoadError::Layout);
        }
        self.report.ticks[3] = ticks();
        if p.source.bytes > isize::MAX as u64 || p.source.start == 0 || p.destination.start == 0 {
            return Err(LoadError::Layout);
        }
        let size = p.source.bytes as usize;
        let src = core::slice::from_raw_parts(p.source.start as *const u8, size);
        let dst = core::slice::from_raw_parts_mut(p.destination.start as *mut u8, size);
        spl::load(src, dst, p.crc, watchdog)?;
        self.report.crc = p.crc as u64;
        self.report.ticks[4] = ticks();
        Ok(self.report)
    }
}
