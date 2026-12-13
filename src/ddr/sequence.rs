//! Cooperative register sequences for Controller::start and Controller::poll.
//! Only use board-owned tables in ROM/SRAM. The bus owns MMIO ordering and access width.
use core::task::Poll;

#[derive(Clone, Copy)]
pub enum Op {
    Write(u64, u32),
    Modify { addr: u64, mask: u32, value: u32 },
    Wait { addr: u64, mask: u32, value: u32 },
    DelayUs(u32),
}

pub trait Bus {
    fn read(&mut self, addr: u64) -> Result<u32, u32>;
    fn write(&mut self, addr: u64, value: u32) -> Result<(), u32>;
}

pub struct Sequence<'a> {
    ops: &'a [Op],
    index: usize,
    since: Option<u64>,
    last: Option<u32>,
}
impl<'a> Sequence<'a> {
    pub fn new(ops: &'a [Op]) -> Self {
        Self {
            ops,
            index: 0,
            since: None,
            last: None,
        }
    }
    /// Return the pending index and most recently sampled register for diagnostics.
    pub fn status(&self) -> (usize, Option<u32>) {
        (self.index, self.last)
    }
    /// One operation per call. The outer controller supplies the timeout and watchdog.
    pub fn poll(&mut self, bus: &mut impl Bus, now_us: u64) -> Poll<Result<(), u32>> {
        let Some(&op) = self.ops.get(self.index) else {
            return Poll::Ready(Ok(()));
        };
        match op {
            Op::Write(addr, value) => bus.write(addr, value)?,
            Op::Modify { addr, mask, value } => {
                let old = bus.read(addr)?;
                self.last = Some(old);
                bus.write(addr, (old & !mask) | (value & mask))?;
            }
            Op::Wait { addr, mask, value } => {
                let actual = bus.read(addr)?;
                self.last = Some(actual);
                if actual & mask != value & mask {
                    return Poll::Pending;
                }
            }
            Op::DelayUs(delay) => {
                let start = *self.since.get_or_insert(now_us);
                if now_us.wrapping_sub(start) < delay as u64 {
                    return Poll::Pending;
                }
            }
        }
        self.since = None;
        self.index += 1;
        if self.index == self.ops.len() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }
}
