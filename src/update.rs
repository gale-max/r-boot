//! Factory BIOS verifies every candidate. A trial gets one boot, with explicit
//! confirmation from the running image. A reset before confirmation reverts.
use crate::{arch, bsp, dm::Model, hw::*, image, persist::*, say, Res};
use alloc::vec::Vec;
pub const LIMIT: usize = 0x100000;
const FACTORY: u8 = 2;
const COOKIE: usize = 0x52424f4f5400;
fn name(slot: u8) -> &'static str {
    match slot {
        0 => "A",
        1 => "B",
        _ => "factory",
    }
}
fn base(slot: u8) -> usize {
    SLOTS + slot as usize * LIMIT
}
#[derive(Clone, Copy)]
pub struct State {
    pub active: u8,
    pub pending: u8,
    pub attempted: bool,
    versions: [u32; 2],
    pub highest: u32,
    pub running: u8,
}
impl State {
    pub fn load(dm: &mut Model, cookie: usize) -> Self {
        let mut b = [0; 16];
        let mut s = Self {
            active: FACTORY,
            pending: FACTORY,
            attempted: false,
            versions: [0; 2],
            highest: 0,
            running: FACTORY,
        };
        if exists(dm) && load(STATE, &mut b) && b[0] <= 2 && b[1] <= 2 && b[3] == 1 {
            s.active = b[0];
            s.pending = b[1];
            s.attempted = b[2] != 0;
            s.highest = u32::from_le_bytes(b[4..8].try_into().unwrap());
            s.versions = [
                u32::from_le_bytes(b[8..12].try_into().unwrap()),
                u32::from_le_bytes(b[12..16].try_into().unwrap()),
            ];
        }
        if (COOKIE..COOKIE + 2).contains(&cookie) {
            s.running = (cookie - COOKIE) as u8
        }
        s
    }
    fn commit(&mut self, dm: &mut Model, new: Self) -> Res {
        let mut b = [0; 16];
        b[..4].copy_from_slice(&[new.active, new.pending, new.attempted as u8, 1]);
        b[4..8].copy_from_slice(&new.highest.to_le_bytes());
        b[8..12].copy_from_slice(&new.versions[0].to_le_bytes());
        b[12..16].copy_from_slice(&new.versions[1].to_le_bytes());
        save(dm, STATE, &b)?;
        *self = new;
        Ok(())
    }
    pub fn status(&self) -> alloc::string::String {
        alloc::format!(
            "running={} active={} pending={} trial={} A={} B={} highest={}",
            name(self.running),
            name(self.active),
            if self.pending == FACTORY {
                "-"
            } else {
                name(self.pending)
            },
            self.attempted,
            self.versions[0],
            self.versions[1],
            self.highest
        )
    }
    pub fn install(&mut self, dm: &mut Model, blob: &[u8]) -> Res {
        if self.pending != FACTORY {
            return Err("trial already pending");
        }
        if blob.len() > LIMIT {
            return Err("FIT too large");
        }
        if !exists(dm) {
            return Err("upgrade flash missing");
        }
        let (version, _) = image::firmware(blob)?;
        if version <= self.highest {
            return Err("version must increase");
        }
        let slot = u8::from(self.active == 0);
        if slot == self.running {
            return Err("restart before installing");
        }
        let p = base(slot);
        say!("updating {} version {}", name(slot), version);
        for i in (0..blob.len()).step_by(ERASE) {
            erase(dm, p + i)?
        }
        write(dm, p, blob)?;
        let mut check = [0; 512];
        for (i, chunk) in blob.chunks(512).enumerate() {
            read(p + i * 512, &mut check[..chunk.len()]);
            if &check[..chunk.len()] != chunk {
                return Err("readback mismatch");
            }
        }
        let mut new = *self;
        new.pending = slot;
        new.attempted = false;
        new.highest = version;
        new.versions[slot as usize] = version;
        self.commit(dm, new)?;
        say!("verified {} pending reset", name(slot));
        Ok(())
    }
    fn verified(&self, slot: u8) -> Result<Vec<u8>, &'static str> {
        let p = base(slot);
        let n = r(p + 4).swap_bytes() as usize;
        if !(64..=LIMIT).contains(&n) {
            return Err("slot length");
        }
        let mut buf = alloc::vec![0;n];
        read(p, &mut buf);
        let (version, raw) = image::firmware(&buf)?;
        if self.versions[slot as usize] != version {
            return Err("slot version");
        }
        Ok(raw)
    }
    fn jump(&self, slot: u8, dm: &mut Model) -> Res {
        let raw = self.verified(slot)?;
        say!(
            "chainload {} version {}",
            name(slot),
            self.versions[slot as usize]
        );
        dm.quiesce()?;
        arch::cache::enter_linux(raw.as_ptr() as usize, COOKIE + slot as usize)
    }
    pub fn confirm(&mut self, dm: &mut Model) -> Res {
        if self.running == FACTORY || self.running != self.pending || !self.attempted {
            return Err("not running a trial");
        }
        let new = Self {
            active: self.running,
            pending: FACTORY,
            attempted: false,
            ..*self
        };
        self.commit(dm, new)?;
        say!("confirmed {}", name(self.active));
        Ok(())
    }
    pub fn rollback_version(&mut self, dm: &mut Model, version: u32) -> Res {
        if self.active == FACTORY
            || self.pending != FACTORY
            || version == 0
            || self.versions[1 - self.active as usize] != version
        {
            return Err("rollback version unavailable");
        }
        let alt = 1 - self.active;
        self.verified(alt)?;
        self.commit(
            dm,
            Self {
                active: alt,
                ..*self
            },
        )
    }
    pub fn rollback(&mut self, dm: &mut Model) -> Res {
        let mut new = *self;
        if self.pending != FACTORY {
            new.versions[self.pending as usize] = 0;
            new.pending = FACTORY;
            new.attempted = false
        } else if self.active != FACTORY {
            let other = 1 - self.active;
            new.active = if self.versions[other as usize] > 0 && self.verified(other).is_ok() {
                other
            } else {
                FACTORY
            };
        } else {
            return Err("no trial or active slot");
        }
        self.commit(dm, new)?;
        say!("rollback to {}", name(self.active));
        Ok(())
    }
    pub fn startup(&mut self, dm: &mut Model) -> Res {
        if self.running != FACTORY {
            say!("{}", self.status());
            return Ok(());
        }
        if self.pending == FACTORY && self.active == FACTORY {
            return Ok(());
        }
        say!("Press R for factory recovery");
        let end = ms() + 800;
        while ms() < end {
            if rx_ready() && matches!(receive(), b'r' | b'R') {
                return Err("factory recovery");
            }
        }
        if self.pending != FACTORY {
            if !self.attempted {
                self.commit(
                    dm,
                    Self {
                        attempted: true,
                        ..*self
                    },
                )?;
                if let Err(e) = self.jump(self.pending, dm) {
                    say!("trial rejected: {}", e)
                }
            }
            self.rollback(dm)?;
        }
        if self.active != FACTORY {
            if let Err(e) = self.jump(self.active, dm) {
                say!("active rejected: {}", e);
                let alt = 1 - self.active;
                if self.versions[alt as usize] > 0 && self.verified(alt).is_ok() {
                    self.commit(
                        dm,
                        Self {
                            active: alt,
                            ..*self
                        },
                    )?;
                    return self.jump(alt, dm);
                }
                return Err("factory recovery");
            }
        }
        Ok(())
    }
    pub fn command(&mut self, dm: &mut Model, mut args: core::str::SplitAsciiWhitespace) -> Res {
        match args.next().unwrap_or("status") {
            "status" => say!("{}", self.status()),
            "confirm" => self.confirm(dm)?,
            "rollback" => self.rollback(dm)?,
            "install" => {
                let p = crate::num(args.next().unwrap_or(""))?;
                let n = crate::num(args.next().unwrap_or(""))?;
                crate::range(p, n)?;
                self.install(dm, unsafe {
                    core::slice::from_raw_parts(p as *const u8, n)
                })?
            }
            "reset" => bsp::reset(),
            _ => return Err("ab status|install addr len|confirm|rollback|reset"),
        }
        Ok(())
    }
}
