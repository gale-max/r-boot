//! Table-backed cold-start adapter. Board data resides in ROM/OCRAM.
use super::{
    phy::{Firmware, PhyBus, Trainer},
    sequence::{Bus, Op, Sequence},
    Controller, Point, Profile, Step,
};
use core::task::Poll;

pub const BAD_CONFIG: u32 = 0xd010;

pub struct Frequency<'a> {
    pub point: Point,
    pub clock: &'a [Op],
    pub firmware: &'a Firmware<'a>,
    pub parameters: &'a [Op],
    /// Capture training results and release the PHY mux before the next point.
    pub finish: &'a [Op],
}
pub struct Settings<'a> {
    pub id: u16,
    pub mts: u32,
    pub pinctrl: &'a [Op],
    pub pmic: &'a [Op],
    pub reset: &'a [Op],
    pub clock: &'a [Op],
    pub controller: &'a [Op],
    pub phy: &'a [Op],
    pub frequencies: &'a [Frequency<'a>],
    pub calibrate: &'a [Op],
    pub dfi: &'a [Op],
    pub enable: &'a [Op],
    pub recover: &'a [Op],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Pinctrl,
    Pmic,
    Reset,
    Clock,
    Controller,
    Phy,
}
pub trait Board: Bus + PhyBus {
    fn select(&mut self, target: Target) -> Result<(), u32>;
    fn now_us(&mut self) -> u64;
    fn watchdog(&mut self);
    /// Called with the PHY halted and host access enabled. Keep this bounded.
    fn capture(&mut self, point: Point) -> Result<(), u32>;
}
enum Work<'a> {
    Idle,
    Pins(Sequence<'a>, &'a [Op]),
    Script(Sequence<'a>),
    Switch(Sequence<'a>, &'a Frequency<'a>),
    Train(Trainer<'a>, &'a Frequency<'a>),
}
pub struct Platform<'a, B> {
    pub board: B,
    settings: &'a [Settings<'a>],
    work: Work<'a>,
}
impl<'a, B: Board> Platform<'a, B> {
    /// Validate every fallback before allowing any bus transactions.
    pub fn new(board: B, settings: &'a [Settings<'a>], profiles: &[Profile]) -> Result<Self, u32> {
        if profiles.is_empty() || profiles.len() != settings.len() {
            return Err(BAD_CONFIG);
        }
        for (i, (s, p)) in settings.iter().zip(profiles).enumerate() {
            if s.id != p.id
                || s.mts != p.mts
                || settings[..i].iter().any(|v| v.id == s.id)
                || [
                    s.pinctrl,
                    s.pmic,
                    s.reset,
                    s.clock,
                    s.controller,
                    s.phy,
                    s.calibrate,
                    s.dfi,
                    s.enable,
                    s.recover,
                ]
                .iter()
                .any(|t| t.is_empty())
                || p.points.is_empty()
                || s.frequencies.len() != p.points.len()
            {
                return Err(BAD_CONFIG);
            }
            for (j, (f, &pt)) in s.frequencies.iter().zip(p.points).enumerate() {
                if f.point != pt
                    || p.points[..j].contains(&pt)
                    || f.clock.is_empty()
                    || f.parameters.is_empty()
                    || f.finish.is_empty()
                    || !f.firmware.valid(pt.kind)
                {
                    return Err(BAD_CONFIG);
                }
            }
        }
        Ok(Self {
            board,
            settings,
            work: Work::Idle,
        })
    }
}
impl<B: Board> Controller for Platform<'_, B> {
    fn now_us(&mut self) -> u64 {
        self.board.now_us()
    }
    fn watchdog(&mut self) {
        self.board.watchdog()
    }
    fn start(&mut self, p: &Profile, step: Step) -> Result<(), u32> {
        self.work = Work::Idle;
        let s = self
            .settings
            .iter()
            .find(|s| s.id == p.id && s.mts == p.mts)
            .ok_or(BAD_CONFIG)?;
        if !s
            .frequencies
            .iter()
            .map(|f| f.point)
            .eq(p.points.iter().copied())
        {
            return Err(BAD_CONFIG);
        }
        let (target, ops) = match step {
            Step::Power => {
                self.board.select(Target::Pinctrl)?;
                self.work = Work::Pins(Sequence::new(s.pinctrl), s.pmic);
                return Ok(());
            }
            Step::Reset => (Target::Reset, s.reset),
            Step::Clock => (Target::Clock, s.clock),
            Step::Controller => (Target::Controller, s.controller),
            Step::Phy => (Target::Phy, s.phy),
            Step::Train(pt) => {
                let f = s
                    .frequencies
                    .iter()
                    .find(|f| f.point == pt)
                    .ok_or(BAD_CONFIG)?;
                self.board.select(Target::Clock)?;
                self.work = Work::Switch(Sequence::new(f.clock), f);
                return Ok(());
            }
            Step::Calibrate => (Target::Phy, s.calibrate),
            Step::Dfi => (Target::Controller, s.dfi),
            Step::Enable => (Target::Controller, s.enable),
            Step::Recover => (Target::Reset, s.recover),
            _ => return Err(BAD_CONFIG),
        };
        self.board.select(target)?;
        self.work = Work::Script(Sequence::new(ops));
        Ok(())
    }
    fn poll(&mut self, _: &Profile, _: Step) -> Poll<Result<(), u32>> {
        let now = self.board.now_us();
        let b = &mut self.board;
        self.work = match &mut self.work {
            Work::Idle => return Poll::Ready(Err(BAD_CONFIG)),
            Work::Script(seq) => return seq.poll(b, now),
            Work::Pins(seq, pmic) => {
                match seq.poll(b, now) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(r) => r?,
                }
                b.select(Target::Pmic)?;
                Work::Script(Sequence::new(pmic))
            }
            Work::Switch(seq, f) => {
                match seq.poll(b, now) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(r) => r?,
                }
                b.select(Target::Phy)?;
                Work::Train(Trainer::new(f.point.kind, f.firmware, f.parameters)?, f)
            }
            Work::Train(trainer, f) => {
                match trainer.poll(b, now) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(r) => r?,
                }
                b.capture(f.point)?;
                Work::Script(Sequence::new(f.finish))
            }
        };
        Poll::Pending
    }
}
