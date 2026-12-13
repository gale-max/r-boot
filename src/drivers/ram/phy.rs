//! i.MX8M DDR PHY PMU protocol. Addresses here are PHY word indices.
//! See U-Boot v2025.10 drivers/ddr/imx/phy/{helper,ddrphy_train,ddrphy_utils}.c.
use super::{
    sequence::{Bus, Op, Sequence},
    Training,
};
use core::task::Poll;

pub const BAD_IMAGE: u32 = 0xd001;
pub const VERIFY: u32 = 0xd002;
pub const TRAIN_FAILED: u32 = 0xd003;
pub const STREAM_LIMIT: u32 = 0xd004;
const MUX: u32 = 0xd0000;
const RUN: u32 = 0xd0099;
const STATUS: u32 = 0xd0004;
const ACK: u32 = 0xd0031;
const LOW: u32 = 0xd0032;
const HIGH: u32 = 0xd0034;
const IMEM: usize = 32768;
const DMEM: usize = 16384;

pub trait PhyBus {
    fn phy_read(&mut self, index: u32) -> Result<u32, u32>;
    fn phy_write(&mut self, index: u32, value: u32) -> Result<(), u32>;
    fn read_half(&mut self, index: u32) -> Result<u16, u32>;
    fn write_half(&mut self, index: u32, value: u16) -> Result<(), u32>;
}
pub struct Firmware<'a> {
    pub kind: Training,
    pub imem: &'a [u8],
    pub dmem: &'a [u8],
}
impl Firmware<'_> {
    pub fn valid(&self, kind: Training) -> bool {
        self.kind == kind && self.imem.len() == IMEM && self.dmem.len() == DMEM
    }
}
#[derive(Clone, Copy)]
enum Phase {
    Select,
    Transfer(usize, bool),
    Parameters,
    Launch,
    Receive,
    Acknowledge(u16),
    Done,
}
#[derive(Clone, Copy)]
enum Message {
    Major,
    Header,
    Args(u16),
}
pub struct Trainer<'a> {
    image: &'a Firmware<'a>,
    parameters: Sequence<'a>,
    phase: Phase,
    message: Message,
}
impl<'a> Trainer<'a> {
    pub fn new(kind: Training, image: &'a Firmware<'a>, params: &'a [Op]) -> Result<Self, u32> {
        if !image.valid(kind) || params.is_empty() {
            return Err(BAD_IMAGE);
        }
        Ok(Self {
            image,
            parameters: Sequence::new(params),
            phase: Phase::Select,
            message: Message::Major,
        })
    }
    /// Transfer at most 32 halfwords or make one handshake transition per poll.
    pub fn poll(&mut self, b: &mut (impl Bus + PhyBus), now: u64) -> Poll<Result<(), u32>> {
        use Phase::*;
        self.phase = match self.phase {
            Select => {
                b.phy_write(MUX, 0)?;
                Transfer(0, false)
            }
            Transfer(offset, verify) => {
                let end = offset + 64;
                for pos in (offset..end).step_by(2) {
                    let (index, data, i) = if pos < IMEM {
                        (0x50000 + pos / 2, self.image.imem, pos)
                    } else {
                        (0x54000 + (pos - IMEM) / 2, self.image.dmem, pos - IMEM)
                    };
                    let value = u16::from_le_bytes([data[i], data[i + 1]]);
                    if verify {
                        if b.read_half(index as u32)? != value {
                            return Poll::Ready(Err(VERIFY));
                        }
                    } else {
                        b.write_half(index as u32, value)?
                    }
                }
                if end < IMEM + DMEM {
                    Transfer(end, verify)
                } else if verify {
                    Parameters
                } else {
                    Transfer(0, true)
                }
            }
            Parameters => match self.parameters.poll(b, now) {
                Poll::Pending => Parameters,
                Poll::Ready(r) => {
                    r?;
                    Launch
                }
            },
            Launch => {
                b.phy_write(MUX, 1)?;
                for v in [9, 1, 0] {
                    b.phy_write(RUN, v)?
                }
                Receive
            }
            Receive => {
                if b.phy_read(STATUS)? & 1 != 0 {
                    return Poll::Pending;
                }
                let value = b.phy_read(LOW)? as u16;
                if !matches!(self.message, Message::Major) {
                    b.phy_read(HIGH)?;
                }
                b.phy_write(ACK, 0)?;
                Acknowledge(value)
            }
            Acknowledge(value) => {
                if b.phy_read(STATUS)? & 1 == 0 {
                    return Poll::Pending;
                }
                b.phy_write(ACK, 1)?;
                self.message = match self.message {
                    Message::Major => match value {
                        7 | 255 => {
                            b.phy_write(RUN, 1)?;
                            b.phy_write(MUX, 0)?;
                            self.phase = Done;
                            return Poll::Ready(if value == 7 {
                                Ok(())
                            } else {
                                Err(TRAIN_FAILED)
                            });
                        }
                        8 => Message::Header,
                        _ => Message::Major,
                    },
                    Message::Header if value > 256 => return Poll::Ready(Err(STREAM_LIMIT)),
                    Message::Header if value > 0 => Message::Args(value),
                    Message::Args(n) if n > 1 => Message::Args(n - 1),
                    _ => Message::Major,
                };
                Receive
            }
            Done => return Poll::Ready(Err(BAD_IMAGE)),
        };
        Poll::Pending
    }
}

/// i.MX8MP LPDDR4 1D clock delay differences in the PMU message block.
/// Use after a successful 1D point while the host owns the PHY mux.
#[derive(Debug, PartialEq, Eq)]
pub struct Cdd {
    pub rr: u8,
    pub rw: u8,
    pub wr: u8,
    pub ww: u8,
}
impl Cdd {
    pub fn read_lpddr4(bus: &mut impl PhyBus) -> Result<Self, u32> {
        let mut a = [0u8; 12];
        let mut b = [0u8; 14];
        for (base, buf) in [(0x54013, &mut a[..]), (0x5402c, &mut b[..])] {
            for (i, pair) in buf.chunks_exact_mut(2).enumerate() {
                pair.copy_from_slice(&(bus.phy_read(base + i as u32)? as u16).to_le_bytes());
            }
        }
        // Channel B begins at the high byte and ends at the low byte.
        let b = &b[1..13];
        let max = |lo: usize, hi: usize| {
            a[lo..hi]
                .iter()
                .chain(&b[lo..hi])
                .copied()
                .filter(|v| v & 128 == 0)
                .max()
                .unwrap_or(0)
        };
        Ok(Self {
            rr: max(0, 2),
            rw: max(2, 6),
            wr: max(6, 10),
            ww: max(10, 12),
        })
    }
    /// Compute DRAMTMG2 and RANKCTL from the original per-frequency values once.
    pub fn imx8mp_timings(&self, timing: u32, rank: u32) -> (u32, u32) {
        fn add(reg: u32, shift: u32, mask: u32, delta: u8) -> u32 {
            let field = ((reg >> shift) & mask) + u32::from(delta >> 1);
            (reg & !(mask << shift)) | (field.min(mask) << shift)
        }
        (
            add(add(timing, 0, 63, self.wr), 8, 63, self.rw),
            add(add(rank, 4, 15, self.rr), 8, 15, self.ww),
        )
    }
}
