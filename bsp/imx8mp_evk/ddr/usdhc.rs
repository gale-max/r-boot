//! Read-only PIO for QEMU 10.2 imx-usdhc. No real-board pad or power setup.
use core::{
    arch::asm,
    ptr::{read_volatile, write_volatile},
};
type Result<T> = core::result::Result<T, &'static str>;
pub struct Card {
    base: usize,
    block_addressed: bool,
    capacity: u64,
}
fn counter() -> u64 {
    let v;
    unsafe { asm!("mrs {},cntpct_el0",out(reg)v,options(nostack)) }
    v
}
impl Card {
    fn read(&self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }
    fn write(&self, offset: usize, v: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, v) }
    }
    fn wait(&self, reg: usize, mask: u32, want: u32) -> Result<()> {
        let hz: u64;
        unsafe { asm!("mrs {},cntfrq_el0",out(reg)hz,options(nostack)) }
        let start = counter();
        for _ in 0..500000 {
            let status = self.read(reg);
            if reg == 0x30 && status & 0xffff8000 != 0 {
                return Err("sd irq error");
            }
            if status & mask == want {
                return Ok(());
            }
            if counter().wrapping_sub(start) > hz / 4 {
                break;
            }
        }
        Err("sd timeout")
    }
    fn cmd(&self, n: u32, arg: u32, flags: u32) -> Result<u32> {
        self.wait(0x24, 1, 0)?;
        self.write(0x30, !0);
        self.write(8, arg);
        self.write(0x48, if flags & 32 != 0 { 16 } else { 0 });
        self.write(12, (n << 24) | (flags << 16));
        self.wait(0x30, 1, 1)?;
        Ok(self.read(0x10))
    }
    fn reset(base: usize) -> Result<Self> {
        if !matches!(base, 0x30b40000 | 0x30b60000) {
            return Err("sd controller");
        }
        let c = Self {
            base,
            block_addressed: false,
            capacity: 8 << 20,
        };
        c.write(0x2c, 1 << 24);
        c.wait(0x2c, 1 << 24, 0)?;
        c.wait(0x24, 1 << 16, 1 << 16).map_err(|_| {
            if base == 0x30b40000 {
                "sd no card"
            } else {
                "no card"
            }
        })?;
        c.write(0x2c, 0xe0105);
        c.write(0xc0, 1 << 8);
        c.wait(0x24, 8, 8)?;
        c.write(0x34, !0);
        c.cmd(0, 0, 0)?;
        Ok(c)
    }
    pub fn open(base: usize) -> Result<Self> {
        let mut c = Self::reset(base)?;
        if c.cmd(8, 0x1aa, 2)? & 0xfff != 0x1aa {
            return Err("sd voltage");
        }
        let mut ocr = 0;
        for _ in 0..1000 {
            c.cmd(55, 0, 2)?;
            ocr = c.cmd(41, 0x40ff8000, 2)?;
            if ocr >> 31 != 0 {
                break;
            }
        }
        if ocr >> 31 == 0 {
            return Err("sd ocr");
        }
        c.block_addressed = ocr & (1 << 30) != 0;
        c.cmd(2, 0, 1)?;
        let rca = c.cmd(3, 0, 2)? & 0xffff0000;
        if rca == 0 {
            return Err("sd rca");
        }
        c.cmd(7, rca, 3)?;
        if !c.block_addressed {
            c.cmd(16, 512, 2)?;
        }
        Ok(c)
    }
    pub fn emmc(base: usize) -> Result<(Self, u8)> {
        let mut c = Self::reset(base)?;
        let mut ocr = 0;
        for _ in 0..1000 {
            ocr = c.cmd(1, 0x40ff8000, 2)?;
            if ocr >> 31 != 0 {
                break;
            }
        }
        if ocr >> 31 == 0 {
            return Err("emmc ocr");
        }
        c.block_addressed = ocr & (1 << 30) != 0;
        c.cmd(2, 0, 1)?;
        c.cmd(3, 1 << 16, 2)?;
        c.cmd(7, 1 << 16, 3)?;
        c.cmd(16, 512, 2)?;
        let mut ext = [0; 512];
        c.transfer(8, 0, &mut ext)?;
        // Only switch away from partitions we can restore after the read.
        if ext[179] & 7 > 2 {
            return Err("emmc initial access");
        }
        c.capacity = u64::from(ext[226]) * 128 * 1024;
        Ok((c, ext[179]))
    }
    // Only change PARTITION_ACCESS. Preserve boot selection and ACK bits.
    pub fn select(&self, original: u8, access: u8) -> Result<()> {
        if access > 2 {
            return Err("emmc access");
        }
        let value = (original & !7) | access;
        self.cmd(6, (3 << 24) | (179 << 16) | (u32::from(value) << 8), 3)?;
        for _ in 0..1000 {
            let status = self.cmd(13, 1 << 16, 2)?;
            if status & 0xfdffe088 != 0 {
                return Err("emmc switch");
            }
            if status & 0x1f00 == 0x900 {
                let mut ext = [0; 512];
                self.transfer(8, 0, &mut ext)?;
                return if ext[179] == value {
                    Ok(())
                } else {
                    Err("emmc readback")
                };
            }
        }
        Err("emmc busy")
    }
    pub fn sector(&self, lba: u32, out: &mut [u8]) -> Result<()> {
        if out.len() != 512 {
            return Err("sector length");
        }
        let arg = if self.block_addressed {
            lba
        } else {
            lba.checked_mul(512).ok_or("sd offset")?
        };
        self.transfer(17, arg, out)
    }
    fn transfer(&self, cmd: u32, arg: u32, out: &mut [u8]) -> Result<()> {
        self.wait(0x24, 3, 0)?;
        self.write(4, (1 << 16) | 512);
        let r1 = self.cmd(cmd, arg, 34)?;
        if r1 & 0xfdffe008 != 0 {
            return Err("sd read rejected");
        }
        self.wait(0x24, 1 << 11, 1 << 11)?;
        for word in out.chunks_exact_mut(4) {
            word.copy_from_slice(&self.read(0x20).to_le_bytes())
        }
        self.wait(0x30, 2, 2)
    }
}

impl super::media::Media for Card {
    fn capacity(&self) -> u64 {
        self.capacity
    }
    fn sector(&mut self, lba: u32, out: &mut [u8]) -> Result<()> {
        Card::sector(self, lba, out)
    }
}
