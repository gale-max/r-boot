use core::{
    arch::asm,
    ptr::{read_volatile, write_volatile},
};
macro_rules! io {
    ($r:ident,$w:ident,$t:ty) => {
        pub fn $r(a: usize) -> $t {
            unsafe { read_volatile(a as *const $t) }
        }
        pub fn $w(a: usize, x: $t) {
            unsafe { write_volatile(a as *mut $t, x) }
        }
    };
}
io!(r8, w8, u8);
io!(r16, w16, u16);
io!(r, w, u32);
io!(r64, w64, u64);
pub fn sync() {
    unsafe { asm!("dsb sy") }
}
pub fn ms() -> i64 {
    let (a, b): (u64, u64);
    unsafe { asm!("mrs {},cntpct_el0","mrs {},cntfrq_el0",out(reg)a,out(reg)b) }
    (a / (b / 1000)) as i64
}
pub fn wait(f: impl Fn() -> bool) -> Result<(), &'static str> {
    let end = ms() + 2000;
    while !f() {
        if ms() > end {
            return Err("timeout");
        }
    }
    Ok(())
}
use core::sync::atomic::{AtomicUsize, Ordering};
static UART: AtomicUsize = AtomicUsize::new(crate::bsp::EARLY_UART);
pub fn uart() -> usize {
    UART.load(Ordering::Relaxed)
}
pub fn set_uart(base: usize) {
    UART.store(base, Ordering::Relaxed)
}
pub fn rx_ready() -> bool {
    if cfg!(imx8mp) {
        r(uart() + 0x98) & 1 != 0
    } else {
        r(uart() + 24) & 16 == 0
    }
}
pub fn receive() -> u8 {
    if cfg!(imx8mp) {
        r(uart()) as u8
    } else {
        r8(uart())
    }
}
pub fn put(b: u8) {
    if cfg!(imx8mp) {
        while r(uart() + 0xb4) & 16 != 0 {}
        w(uart() + 64, b as u32);
        return;
    }
    while r(uart() + 24) & 32 != 0 {}
    w(uart(), b as u32)
}
pub struct Console;
impl core::fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for c in s.bytes() {
            if c == 10 {
                put(13)
            }
            put(c)
        }
        Ok(())
    }
}
#[macro_export]
macro_rules! say {($($a:tt)*)=>{{use core::fmt::Write;let _=writeln!($crate::hw::Console,$($a)*);}}}
