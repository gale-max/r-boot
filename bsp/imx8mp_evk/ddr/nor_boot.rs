//! Two independent erase sectors hold the boot decision. The prior decision
//! stays readable until a new image and its next record have both verified.
use super::{
    attempt_slots,
    media::{self, Media, Result},
    nor::Nor,
    say, Loaded, Region,
};
const JOURNAL: u32 = 0x80000;
const TRIES: u8 = 2;
const STAGING: usize = 0x44800000;

#[derive(Clone, Copy, Default)]
struct State {
    seq: u64,
    active: u8,
    pending: bool,
    left: u8,
    rejected: bool,
    version: u32,
}
impl State {
    fn decode(b: &[u8; 32]) -> Option<Self> {
        let crc = ddr::spl::crc32(&b[..28], &mut || {});
        if &b[..8] != b"RBNOR001"
            || b[28..] != crc.to_le_bytes()
            || b[16] > 1
            || b[17] > 1
            || b[18] > TRIES
            || b[19] > 1
            || b[17] + b[19] > 1
        {
            return None;
        }
        Some(Self {
            seq: u64::from_le_bytes(b[8..16].try_into().ok()?),
            active: b[16],
            pending: b[17] != 0,
            left: b[18],
            rejected: b[19] != 0,
            version: u32::from_le_bytes(b[20..24].try_into().ok()?),
        })
    }
    fn load(dev: &mut Nor) -> Result<Self> {
        let mut state = Self::default();
        let mut empty = false;
        for index in 0..2 {
            let mut bytes = [0; 32];
            dev.fetch(JOURNAL + 4096 * index, &mut bytes)?;
            empty |= bytes == [0; 32] || bytes == [255; 32];
            if let Some(s) = Self::decode(&bytes) {
                if s.seq > state.seq && s.seq % 2 == u64::from(index) {
                    state = s
                }
            }
        }
        if state.seq == 0 && !empty {
            return Err("nor journal damaged");
        }
        Ok(state)
    }
    fn commit(&mut self, dev: &mut Nor) -> Result<()> {
        let next = self.seq.checked_add(1).ok_or("nor journal exhausted")?;
        let mut b = [0; 32];
        b[..8].copy_from_slice(b"RBNOR001");
        b[8..16].copy_from_slice(&next.to_le_bytes());
        b[16..20].copy_from_slice(&[
            self.active,
            self.pending as u8,
            self.left,
            self.rejected as u8,
        ]);
        b[20..24].copy_from_slice(&self.version.to_le_bytes());
        let crc = ddr::spl::crc32(&b[..28], &mut || {});
        b[28..].copy_from_slice(&crc.to_le_bytes());
        dev.replace(JOURNAL + (next % 2) as u32 * 4096, &b)?;
        self.seq = next;
        Ok(())
    }
}

fn slot(dev: &Nor, index: u8) -> u32 {
    if index == 0 {
        1 << 20
    } else if dev.capacity() > 1 << 24 {
        17 << 20
    } else {
        4 << 20
    }
}

fn load(dev: &mut Nor, index: u8, bank: Region) -> Result<Option<Loaded>> {
    let lba = slot(dev, index) / 512;
    let image = attempt_slots(
        dev,
        media::Device::Nor,
        bank,
        core::iter::once((index as usize, lba)),
    );
    dev.finish_read()?;
    Ok(image)
}

fn install(dev: &mut Nor, bank: Region, state: &mut State) -> Result<()> {
    if state.pending {
        return Err("nor trial in progress");
    }
    let current = load(dev, state.active, bank)?.ok_or("nor active unavailable")?;
    // The prepared bank is at least 96 MiB. Staging and the normal FIT
    // buffer are disjoint and neither overlaps BL31, BL33 or the DTB.
    let buf = unsafe { core::slice::from_raw_parts_mut(STAGING as *mut u8, media::SLOT_SIZE) };
    let mut card = super::usdhc::Card::open(0x30b40000)?;
    let image = media::read(&mut card, buf, 2048, bank)?;
    let version = image.version;
    let bytes = image.blob;
    if u64::from(version) <= current.version {
        return Err("nor version not newer");
    }
    if state.seq == 0 {
        state.commit(dev)?
    }
    let target = 1 - state.active;
    say("nor writing inactive\n");
    dev.replace(slot(dev, target), bytes)?;
    if load(dev, target, bank)?.map(|v| v.version) != Some(version.into()) {
        return Err("nor readback");
    }
    state.pending = true;
    state.rejected = false;
    state.version = version;
    state.left = TRIES;
    say("nor publishing trial\n");
    state.commit(dev)
}

fn action() -> u8 {
    say("nor action [u=sd c=confirm enter=boot]\n");
    let now = || {
        let t: u64;
        unsafe { core::arch::asm!("mrs {},cntpct_el0",out(reg)t) }
        t
    };
    let hz: u64;
    unsafe { core::arch::asm!("mrs {},cntfrq_el0",out(reg)hz) }
    let start = now();
    while now().wrapping_sub(start) < hz {
        unsafe {
            if core::ptr::read_volatile(super::reg(0x98)) & 1 != 0 {
                return core::ptr::read_volatile(super::reg(0)) as u8;
            }
        }
    }
    0
}

pub fn boot(dev: &mut Nor, bank: Region) -> Result<Option<Loaded>> {
    let mut state = State::load(dev)?;
    let cmd = action();
    if cmd == b'u' {
        if let Err(e) = install(dev, bank, &mut state) {
            say("nor update rejected: ");
            say(e);
            say("\n");
            state = State::load(dev)?;
        }
    }
    if state.pending {
        let other = 1 - state.active;
        let confirm = cmd == b'c' && state.left < TRIES;
        if confirm || state.left > 0 {
            if let Some(img) =
                load(dev, other, bank)?.filter(|v| v.version == u64::from(state.version))
            {
                if confirm {
                    state.active = other;
                    state.pending = false;
                    state.left = 0;
                } else {
                    state.left -= 1;
                }
                state.commit(dev)?;
                if !confirm {
                    // Arm WDOG1 only after the attempt is durably debited.
                    // WCR WT uses half-second units. Keep SRS/WDA deasserted.
                    let ticks = if cfg!(feature = "qtest-cs") {
                        12u16
                    } else {
                        60u16
                    };
                    unsafe {
                        core::ptr::write_volatile(
                            0x30280000 as *mut u16,
                            ((ticks - 1) << 8) | 0x34,
                        );
                        core::arch::asm!("dsb sy");
                    }
                    say("nor watchdog armed, confirm with c on next reset\n");
                }
                say(if confirm {
                    "nor confirmed\n"
                } else {
                    "nor trial\n"
                });
                return Ok(Some(img));
            }
        }
        state.rejected = true;
        state.pending = false;
        state.left = 0;
        state.commit(dev)?;
        say("nor automatic rollback\n");
    }
    let active = load(dev, state.active, bank)?;
    if active.is_none() && !state.rejected {
        return load(dev, 1 - state.active, bank);
    }
    Ok(active)
}
