//! Managed ECSPI3 NOR. W25Q64 and W25Q256 have known page and opcode
//! semantics. Validate geometry against the SFDP basic parameter table.
use super::{Nor, Result};
use crate::say;

impl Nor {
    pub fn finish_read(&mut self) -> Result<()> {
        if self.cursor.take().is_some() {
            self.deselect()?
        }
        Ok(())
    }
    fn sfdp(&self, at: u32, out: &mut [u8]) -> Result<()> {
        let [_, a, b, c] = at.to_be_bytes();
        self.command(&[0x5a, a, b, c, 0], &[], out)
    }
    pub(super) fn probe(&mut self) -> Result<()> {
        self.deselect()?;
        let mut id = [0; 3];
        self.command(&[0x9f], &[], &mut id)?;
        self.size = match id {
            [0xef, 0x40, 0x17] => 8 << 20,
            [0xef, 0x40, 0x19] => 32 << 20,
            _ => return Err("spi jedec"),
        };
        let mut h = [0; 8];
        self.sfdp(0, &mut h)?;
        if &h[..4] != b"SFDP" {
            if self.size == 8 << 20 && (h == [0; 8] || h == [255; 8]) {
                say("spi nor w25q64 jedec fallback addr=3\n");
                return Ok(());
            }
            return Err("spi sfdp header");
        }
        if h[5] != 1 || h[6] > 15 {
            return Err("spi sfdp revision");
        }
        for index in 0..=h[6] {
            let mut p = [0; 8];
            self.sfdp(8 + 8 * u32::from(index), &mut p)?;
            if p[0] != 0 || p[7] != 255 || p[2] != 1 || p[3] < 9 {
                continue;
            }
            let ptr = u32::from_le_bytes([p[4], p[5], p[6], 0]);
            let mut table = [0; 44];
            let len = if p[3] >= 11 { 44 } else { 36 };
            if ptr + len > 1 << 24 {
                return Err("spi sfdp pointer");
            }
            self.sfdp(ptr, &mut table[..len as usize])?;
            let density = u32::from_le_bytes(table[4..8].try_into().unwrap());
            let bits = if density >> 31 == 0 {
                u64::from(density) + 1
            } else {
                1u64.checked_shl(density & 0x7fffffff)
                    .ok_or("spi density")?
            };
            let addr = (table[2] >> 1) & 3;
            if bits != self.size * 8
                || addr == 3
                || (self.size > 1 << 24 && addr == 0)
                || (self.size <= 1 << 24 && addr == 2)
                || !table[28..36].chunks_exact(2).any(|pair| pair == [12, 0x20])
                || (len == 44 && table[40] >> 4 != 8)
            {
                return Err("spi sfdp geometry");
            }
            say(if self.size > 1 << 24 {
                "spi sfdp 32 mib addr=4\n"
            } else {
                "spi sfdp 8 mib addr=3\n"
            });
            return Ok(());
        }
        Err("spi sfdp bfpt")
    }

    fn address(&self, op: u8, at: u32) -> ([u8; 5], usize) {
        let [a, b, c, d] = at.to_be_bytes();
        if self.size > 1 << 24 {
            (
                [
                    match op {
                        3 => 0x13,
                        2 => 0x12,
                        _ => 0x21,
                    },
                    a,
                    b,
                    c,
                    d,
                ],
                5,
            )
        } else {
            ([op, b, c, d, 0], 4)
        }
    }
    pub(super) fn begin_read(&self, at: u32) -> Result<()> {
        let (cmd, n) = self.address(3, at);
        self.xfer(&cmd[..n], &mut [])
    }
    pub fn fetch(&mut self, at: u32, out: &mut [u8]) -> Result<()> {
        self.finish_read()?;
        if u64::from(at) + out.len() as u64 > self.size {
            return Err("spi range");
        }
        let (cmd, n) = self.address(3, at);
        self.command(&cmd[..n], &[], out)
    }
    fn status(&self) -> Result<u8> {
        let mut b = [0];
        self.command(&[5], &[], &mut b)?;
        Ok(b[0])
    }
    fn change(&mut self, op: u8, at: u32, data: &[u8]) -> Result<()> {
        self.finish_read()?;
        self.command(&[6], &[], &mut [])?;
        if self.status()? & 3 != 2 {
            return Err("spi write enable");
        }
        let (cmd, n) = self.address(op, at);
        self.command(&cmd[..n], data, &mut [])?;
        for _ in 0..100000 {
            if self.status()? & 1 == 0 {
                return Ok(());
            }
        }
        Err("spi busy timeout")
    }
    pub fn replace(&mut self, at: u32, data: &[u8]) -> Result<()> {
        if !at.is_multiple_of(4096)
            || data.is_empty()
            || u64::from(at) + data.len().next_multiple_of(4096) as u64 > self.size
        {
            return Err("spi write bounds");
        }
        let mut verify = [0; 4096];
        for (i, chunk) in data.chunks(4096).enumerate() {
            let base = at + i as u32 * 4096;
            self.change(0x20, base, &[])?;
            for (j, page) in chunk.chunks(256).enumerate() {
                if page.iter().any(|&b| b != 255) {
                    self.change(2, base + j as u32 * 256, page)?;
                }
            }
            self.fetch(base, &mut verify)?;
            if &verify[..chunk.len()] != chunk || verify[chunk.len()..].iter().any(|&b| b != 255) {
                return Err("spi verify");
            }
        }
        Ok(())
    }
}
