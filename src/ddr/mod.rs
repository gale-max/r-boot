//! Pre-DRAM bring-up. All arguments, code and stack must reside in ROM or SRAM.
#![no_std]
#[path = "../spl/mod.rs"]
pub mod boot;
#[path = "../early.rs"]
pub mod early;
#[path = "../fdt.rs"]
pub mod fdt;
#[path = "../handoff.rs"]
pub mod handoff;
pub mod phy;
pub mod platform;
pub mod resources;
pub mod sequence;
pub mod spl;
use core::task::Poll;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: u64,
    pub bytes: u64,
}
impl Region {
    fn end(self) -> Option<u64> {
        self.start
            .checked_add(self.bytes)
            .filter(|_| self.bytes != 0)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Training {
    OneD,
    TwoD,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub mts: u32,
    pub kind: Training,
}
pub struct Profile<'a> {
    pub id: u16,
    pub mts: u32,
    pub points: &'a [Point],
}
pub enum Source<'a> {
    Prepared,
    Cold(&'a [Profile<'a>]),
}
pub struct Plan<'a> {
    pub source: Source<'a>,
    pub bank: Region,
    pub scratch: Region,
    pub reserved: &'a [Region],
    pub timeout_us: u32,
    pub poll_limit: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Validate,
    Power,
    Reset,
    Clock,
    Controller,
    Phy,
    Train(Point),
    Calibrate,
    Dfi,
    Enable,
    Recover,
    Data,
    Address,
    Pattern,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Invalid,
    Timeout,
    Device(u32),
    Mismatch {
        address: u64,
        expected: u64,
        actual: u64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub profile: Option<u16>,
    pub step: Step,
    pub fault: Fault,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Ready {
    pub bank: Region,
    pub tested: Region,
    pub selected: Option<(u16, u32)>,
    pub attempts: usize,
    pub previous: Option<Error>,
}
pub trait Memory {
    fn store(&mut self, address: u64, value: u64);
    fn load(&mut self, address: u64) -> u64;
    fn barrier(&mut self);
}
// Each callback must return promptly. Poll is called only after start succeeds.
// Recover completes with PHY/controller idle and memory traffic blocked.
pub trait Controller {
    fn now_us(&mut self) -> u64;
    fn start(&mut self, profile: &Profile, step: Step) -> Result<(), u32>;
    fn poll(&mut self, profile: &Profile, step: Step) -> Poll<Result<(), u32>>;
    fn watchdog(&mut self);
}
fn valid(p: &Plan) -> bool {
    let s = p.scratch;
    let (Some(end), Some(limit)) = (s.end(), p.bank.end()) else {
        return false;
    };
    if s.start < p.bank.start
        || end > limit
        || !s.start.is_multiple_of(8)
        || s.bytes < 16
        || !s.bytes.is_power_of_two()
        || s.bytes > 1024 * 1024
        || p.reserved
            .iter()
            .any(|r| r.end().is_none_or(|e| s.start < e && r.start < end))
    {
        return false;
    }
    let Source::Cold(list) = p.source else {
        return true;
    };
    p.timeout_us > 0
        && p.poll_limit > 0
        && !list.is_empty()
        && list.iter().enumerate().all(|(i, f)| {
            f.mts > 0
                && !f.points.is_empty()
                && f.points.iter().all(|t| t.mts > 0 && t.mts <= f.mts)
                && f.points.last().unwrap().mts == f.mts
                && !list[..i]
                    .iter()
                    .any(|prev| prev.id == f.id || prev.mts <= f.mts)
        })
}
fn run(c: &mut impl Controller, p: &Plan, f: &Profile, step: Step) -> Result<(), Error> {
    let error = |fault| Error {
        profile: Some(f.id),
        step,
        fault,
    };
    let started = c.now_us();
    c.start(f, step).map_err(|v| error(Fault::Device(v)))?;
    for _ in 0..p.poll_limit {
        c.watchdog();
        if c.now_us().wrapping_sub(started) >= p.timeout_us as u64 {
            break;
        }
        let result = c.poll(f, step);
        if c.now_us().wrapping_sub(started) >= p.timeout_us as u64 {
            break;
        }
        if let Poll::Ready(r) = result {
            return r.map_err(|v| error(Fault::Device(v)));
        }
    }
    Err(error(Fault::Timeout))
}
fn train(c: &mut impl Controller, p: &Plan, f: &Profile) -> Result<(), Error> {
    for step in [
        Step::Power,
        Step::Reset,
        Step::Clock,
        Step::Controller,
        Step::Phy,
    ] {
        run(c, p, f, step)?;
    }
    for &pt in f.points {
        run(c, p, f, Step::Train(pt))?
    }
    for step in [Step::Calibrate, Step::Dfi, Step::Enable] {
        run(c, p, f, step)?
    }
    Ok(())
}
fn check(
    m: &mut impl Memory,
    address: u64,
    expected: u64,
    step: Step,
    profile: Option<u16>,
) -> Result<(), Error> {
    let actual = m.load(address);
    if expected != actual {
        return Err(Error {
            profile,
            step,
            fault: Fault::Mismatch {
                address,
                expected,
                actual,
            },
        });
    }
    Ok(())
}
fn probe(
    m: &mut impl Memory,
    s: Region,
    profile: Option<u16>,
    mut kick: impl FnMut(),
) -> Result<(), Error> {
    let base = s.start;
    for bit in 0..64 {
        for v in [1u64 << bit, !(1u64 << bit)] {
            m.store(base, v);
            m.barrier();
            check(m, base, v, Step::Data, profile)?;
        }
    }
    let offsets = || core::iter::once(0).chain((3..s.bytes.trailing_zeros()).map(|n| 1u64 << n));
    for off in offsets() {
        m.store(base + off, !off)
    }
    m.barrier();
    for off in offsets() {
        check(m, base + off, !off, Step::Address, profile)?
    }
    let words = s.bytes / 8;
    let pattern = |i: u64| 0xaaaa_5555_aaaa_5555 ^ i;
    for i in 0..words {
        if i % 512 == 0 {
            kick()
        }
        m.store(base + i * 8, pattern(i));
    }
    m.barrier();
    for i in 0..words {
        if i % 512 == 0 {
            kick()
        }
        check(m, base + i * 8, pattern(i), Step::Pattern, profile)?;
        m.store(base + i * 8, !pattern(i));
    }
    m.barrier();
    for i in (0..words).rev() {
        if i % 512 == 0 {
            kick()
        }
        check(m, base + i * 8, !pattern(i), Step::Pattern, profile)?;
        m.store(base + i * 8, 0);
    }
    m.barrier();
    Ok(())
}
fn validate(p: &Plan) -> Result<Ready, Error> {
    if !valid(p) {
        return Err(Error {
            profile: None,
            step: Step::Validate,
            fault: Fault::Invalid,
        });
    }
    Ok(Ready {
        bank: p.bank,
        tested: p.scratch,
        selected: None,
        attempts: 0,
        previous: None,
    })
}
/// Probe RAM already provided by a previous stage or emulator.
pub fn prepared(p: &Plan, m: &mut impl Memory, kick: impl FnMut()) -> Result<Ready, Error> {
    let ready = validate(p)?;
    if !matches!(p.source, Source::Prepared) {
        return Err(Error {
            profile: None,
            step: Step::Validate,
            fault: Fault::Invalid,
        });
    }
    probe(m, p.scratch, None, kick)?;
    Ok(ready)
}
/// Cold boot only. A failed attempt must quiesce before any lower profile.
pub fn cold(p: &Plan, c: &mut impl Controller, m: &mut impl Memory) -> Result<Ready, Error> {
    let mut ready = validate(p)?;
    let Source::Cold(list) = p.source else {
        return Err(Error {
            profile: None,
            step: Step::Validate,
            fault: Fault::Invalid,
        });
    };
    for f in list {
        ready.attempts += 1;
        match train(c, p, f).and_then(|_| probe(m, p.scratch, Some(f.id), || c.watchdog())) {
            Ok(()) => {
                ready.selected = Some((f.id, f.mts));
                return Ok(ready);
            }
            Err(e) => {
                run(c, p, f, Step::Recover)?;
                if !matches!(
                    e.step,
                    Step::Train(_)
                        | Step::Calibrate
                        | Step::Dfi
                        | Step::Data
                        | Step::Address
                        | Step::Pattern
                ) || ready.attempts == list.len()
                {
                    return Err(e);
                }
                ready.previous = Some(e);
            }
        }
    }
    unreachable!()
}
