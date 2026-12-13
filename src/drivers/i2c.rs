use crate::{hw::*, say, Res};
struct Ddc(usize);
impl Ddc {
    fn pins(&self, clk: bool, data: bool) -> bool {
        w(self.0, 0x30000 | (clk as u32) << 1 | data as u32);
        r(self.0) & 256 != 0
    }
    fn start(&self) {
        self.pins(false, true);
        self.pins(true, true);
        self.pins(true, false);
        self.pins(false, false);
    }
    fn stop(&self) {
        self.pins(false, false);
        self.pins(true, false);
        self.pins(true, true);
    }
    fn bit(&self, d: bool) -> bool {
        self.pins(false, d);
        let x = self.pins(true, d);
        self.pins(false, d);
        x
    }
    fn send(&self, x: u8) -> Res {
        for i in (0..8).rev() {
            self.bit(x & (1 << i) != 0);
        }
        if self.bit(true) {
            return Err("I2C NACK");
        }
        Ok(())
    }
    fn read(&self, last: bool) -> u8 {
        let mut x = 0;
        for _ in 0..8 {
            x = x << 1 | self.bit(true) as u8
        }
        self.bit(last);
        x
    }
}
pub fn read(base: usize, addr: usize, off: usize, len: usize, dst: usize) -> Res {
    if addr > 127 || off > 255 || len == 0 || len > 256 - off {
        return Err("I2C range");
    }
    crate::range(dst, len)?;
    let io = Ddc(base + 0x64);
    let a = (addr * 2) as u8;
    let result = (|| {
        io.start();
        io.send(a)?;
        io.send(off as u8)?;
        io.start();
        io.send(a | 1)?;
        let mut sum = 0u8;
        for i in 0..len {
            let v = io.read(i + 1 == len);
            sum = sum.wrapping_add(v);
            w8(dst + i, v)
        }
        say!("I2C {} bytes sum8={:02x}", len, sum);
        Ok(())
    })();
    io.stop();
    result
}
