use crate::{hw::*, memory::dma};
use smoltcp::{phy, time::Instant};
const TX: usize = 4096;
const N: usize = 32;
const DATA: usize = 8192;
pub struct Nic {
    ring: dma::Buffer,
    b: usize,
    rx: usize,
    tx: usize,
}
impl Nic {
    pub fn mac(&self) -> [u8; 6] {
        let lo = r(self.b + 0x5400).to_le_bytes();
        let hi = r(self.b + 0x5404).to_le_bytes();
        [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]]
    }
    pub fn open(b: usize) -> Result<Self, &'static str> {
        let ring = dma::Buffer::new(DATA + 2 * N * 2048)?;
        let base = ring.base();
        w(b + 0x100, 0);
        w(b + 0x400, 0);
        sync();

        for i in 0..N {
            w64(base + i * 16, (base + DATA + i * 2048) as u64);
            w64(base + TX + i * 16, (base + DATA + (N + i) * 2048) as u64);
            w8(base + TX + i * 16 + 12, 1)
        }
        for (off, a) in [(0x2800, base), (0x3800, base + TX)] {
            w(b + off, a as u32);
            w(b + off + 4, 0);
            w(b + off + 8, (16 * N) as u32);
            w(b + off + 16, 0);
            w(b + off + 24, 0)
        }
        w(b + 0x5404, r(b + 0x5404) | 0x80000000);
        dma::publish();
        w(b + 0x400, 0x400fa);
        w(b + 0x100, 0x4008002);
        w(b + 0x2818, (N - 1) as u32);
        let nic = Self {
            ring,
            b,
            rx: 0,
            tx: 0,
        };
        wait(|| r(b + 8) & 2 != 0)?;
        Ok(nic)
    }
}
pub struct Rx<'a>(usize, usize, &'a dma::Buffer);
pub struct Tx<'a>(usize, &'a mut usize, &'a dma::Buffer);
impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        let base = self.2.base();
        let p = base + self.1 * 16;
        let n = (r16(p + 8) as usize).min(2048);
        let ret = f(unsafe {
            core::slice::from_raw_parts((base + DATA + self.1 * 2048) as *const u8, n)
        });
        w8(p + 12, 0);
        dma::publish();
        w(self.0 + 0x2818, self.1 as u32);
        ret
    }
}
impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, n: usize, f: F) -> R {
        assert!(n <= 2048);
        let base = self.2.base();
        let i = *self.1;
        let p = base + TX + i * 16;
        let ret = f(unsafe {
            core::slice::from_raw_parts_mut((base + DATA + (N + i) * 2048) as *mut u8, n)
        });
        w(p + 8, n as u32 | 0x0b000000);
        w(p + 12, 0);
        *self.1 = (i + 1) % N;
        dma::publish();
        w(self.0 + 0x3818, *self.1 as u32);
        ret
    }
}
impl phy::Device for Nic {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;
    fn capabilities(&self) -> phy::DeviceCapabilities {
        let mut c = phy::DeviceCapabilities::default();
        c.max_transmission_unit = 1514;
        c
    }
    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        if r8(self.ring.base() + 16 * self.rx + 12) & 1 == 0
            || r8(self.ring.base() + TX + 16 * self.tx + 12) & 1 == 0
        {
            return None;
        }
        dma::complete();
        let i = self.rx;
        self.rx = (i + 1) % N;
        Some((
            Rx(self.b, i, &self.ring),
            Tx(self.b, &mut self.tx, &self.ring),
        ))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if r8(self.ring.base() + TX + 16 * self.tx + 12) & 1 == 0 {
            return None;
        }
        Some(Tx(self.b, &mut self.tx, &self.ring))
    }
}
impl Drop for Nic {
    fn drop(&mut self) {
        w(self.b + 0x100, 0);
        w(self.b + 0x400, 0);
        // Drain posted writes before returning the descriptor pages.
        let _ = r(self.b + 8);
        w(self.b + 0x2808, 0);
        w(self.b + 0x3808, 0);
        let _ = r(self.b + 8);
        dma::complete()
    }
}
