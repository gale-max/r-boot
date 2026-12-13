//! Typed controls for a memory-mapped syscon. Convert to ordinary sequence
//! operations, keeping register access, deadlines and watchdogs in one place.
use super::sequence::Op;
pub const INVALID: u32 = 0xd020;
#[derive(Clone, Copy)]
pub struct Regmap {
    base: u64,
    size: u64,
}
#[derive(Clone, Copy)]
pub struct Field {
    addr: u64,
    mask: u32,
}
impl Regmap {
    pub const fn new(base: u64, size: u64) -> Self {
        Self { base, size }
    }
    pub fn field(self, offset: u64, mask: u32) -> Result<Field, u32> {
        if mask == 0
            || self.base & 3 != 0
            || offset & 3 != 0
            || offset.checked_add(4).is_none_or(|v| v > self.size)
            || self.base.checked_add(self.size).is_none()
        {
            return Err(INVALID);
        }
        let normalized = mask >> mask.trailing_zeros();
        if normalized & normalized.wrapping_add(1) != 0 {
            return Err(INVALID);
        }
        Ok(Field {
            addr: self.base + offset,
            mask,
        })
    }
}
impl Field {
    fn bits(self, value: u32) -> Result<u32, u32> {
        let shift = self.mask.trailing_zeros();
        if value > self.mask >> shift {
            return Err(INVALID);
        }
        Ok(value << shift)
    }
    pub fn set(self, value: u32) -> Result<Op, u32> {
        Ok(Op::Modify {
            addr: self.addr,
            mask: self.mask,
            value: self.bits(value)?,
        })
    }
    pub fn wait(self, value: u32) -> Result<Op, u32> {
        Ok(Op::Wait {
            addr: self.addr,
            mask: self.mask,
            value: self.bits(value)?,
        })
    }
    fn level(self, on: bool, active_low: bool) -> Result<Op, u32> {
        if self.mask.count_ones() != 1 {
            return Err(INVALID);
        }
        self.set((on ^ active_low) as u32)
    }
}
pub enum Control {
    ClockDivider {
        parent_hz: u32,
        hz: u32,
    },
    Reset {
        asserted: bool,
        active_low: bool,
    },
    Gpio {
        active: bool,
        active_low: bool,
    },
    Pinctrl {
        function: u32,
    },
    Regulator {
        uv: u32,
        min_uv: u32,
        max_uv: u32,
        step_uv: u32,
    },
    PowerDomain {
        on: bool,
    },
}
impl Control {
    /// Divider register encodes divisor minus one. Voltage selector zero is min_uv.
    pub fn op(self, field: Field) -> Result<Op, u32> {
        match self {
            Self::ClockDivider { parent_hz, hz } => {
                if hz == 0 || parent_hz < hz || parent_hz % hz != 0 {
                    return Err(INVALID);
                }
                field.set(parent_hz / hz - 1)
            }
            Self::Reset {
                asserted,
                active_low,
            } => field.level(asserted, active_low),
            Self::Gpio { active, active_low } => field.level(active, active_low),
            Self::Pinctrl { function } => field.set(function),
            Self::Regulator {
                uv,
                min_uv,
                max_uv,
                step_uv,
            } => {
                if !(min_uv..=max_uv).contains(&uv) || step_uv == 0 || (uv - min_uv) % step_uv != 0
                {
                    return Err(INVALID);
                }
                field.set((uv - min_uv) / step_uv)
            }
            Self::PowerDomain { on } => field.level(on, false),
        }
    }
}
