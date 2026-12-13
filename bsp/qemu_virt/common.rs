use core::sync::atomic::{AtomicUsize, Ordering};
pub const DT: usize = 0x40000000;
pub const COPY: usize = 0x41800000;
pub const LOAD: usize = 0x42000000;
pub const BOOT_FLASH: usize = 0;
pub const TEXT: usize = 0x40200000;
pub const DYNAMIC: usize = 0x40800000;
pub const TABLES: usize = 0x40c00000;
pub const DMA: usize = 0x41000000;
pub const HEAP: usize = 0x41400000;
#[cfg(not(imx8mp))]
pub const EARLY_UART: usize = 0x09000000;
pub const DEFAULT_IP: [u8; 4] = [10, 0, 2, 15];
pub const GATEWAY: [u8; 4] = [10, 0, 2, 2];
static LIMIT: AtomicUsize = AtomicUsize::new(LOAD);
pub fn memory_end() -> usize {
    LIMIT.load(Ordering::Relaxed)
}
pub fn set_ram(start: usize, end: usize) -> crate::Res {
    if start != DT || end <= LOAD || end > 0x1_0000_0000 {
        return Err("unsupported RAM layout");
    }
    LIMIT.store(end, Ordering::Relaxed);
    Ok(())
}
pub fn blob() -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(DT as *const u8, 0x200000) }
}
pub fn fdt() -> Result<crate::fdt::Tree<'static>, &'static str> {
    // QEMU reserves 2 MiB below the relocation address. Firmware never writes here.
    crate::fdt::Tree::parse(blob())
}
pub fn reset() -> ! {
    reset_board()
}

// Read the optional recovery selector from the QEMU fw_cfg file directory.
pub fn mode() -> [u8; 3] {
    use crate::hw::{r8, w16};
    let mut mode = [0; 3];
    let Ok(tree) = fdt() else { return mode };
    let result = tree.walk(|node| {
        if node.enabled && node.text("compatible") == Some("qemu,fw-cfg-mmio") {
            let reg = node.reg(0)?;
            if reg.size < 10 {
                return Err("fw_cfg registers");
            }
            let p = reg.base;
            let read = || r8(p);
            w16(p + 8, 0x19u16.to_be());
            let count = u32::from_be_bytes(core::array::from_fn(|_| read()));
            for _ in 0..count.min(4096) {
                let entry: [u8; 64] = core::array::from_fn(|_| read());
                if entry[8..].starts_with(b"opt/rboot/recovery\0")
                    && entry[..4] == 3u32.to_be_bytes()
                {
                    w16(p + 8, u16::from_ne_bytes([entry[4], entry[5]]));
                    mode = [read(), read(), read()];
                    break;
                }
            }
        }
        Ok(())
    });
    if result.is_ok() {
        mode
    } else {
        [0; 3]
    }
}

/// XRGB8888 scanout occupies the reserved gap between DMA and heap.
pub fn framebuffer() -> Option<usize> {
    use crate::hw::*;
    let mut file = None;
    fdt()
        .ok()?
        .walk(|node| {
            if node.enabled && node.text("compatible") == Some("qemu,fw-cfg-mmio") {
                let reg = node.reg(0)?;
                if reg.size < 24 {
                    return Ok(());
                }
                let p = reg.base;
                w16(p + 8, 0x19u16.to_be());
                let count = u32::from_be_bytes(core::array::from_fn(|_| r8(p)));
                for _ in 0..count.min(4096) {
                    let e: [u8; 64] = core::array::from_fn(|_| r8(p));
                    if e[8..].starts_with(b"etc/ramfb\0") && e[..4] == 28u32.to_be_bytes() {
                        file = Some((p, u16::from_be_bytes([e[4], e[5]])));
                        break;
                    }
                }
            }
            Ok(())
        })
        .ok()?;
    let (base, selector) = file?;
    let fb = DMA + 0x200000;
    let buf = crate::memory::dma::Buffer::new(4096).ok()?;
    let p = buf.base();
    w64(p + 64, (fb as u64).to_be());
    for (i, val) in [0x34325258u32, 0, 800, 600, 3200].into_iter().enumerate() {
        w(p + 72 + i * 4, val.to_be())
    }
    w(p, ((selector as u32) << 16 | 24).to_be());
    w(p + 4, 28u32.to_be());
    w64(p + 8, ((p + 64) as u64).to_be());
    sync();
    w64(base + 16, (p as u64).to_be());
    wait(|| r(p).swap_bytes() <= 1).ok()?;
    (r(p) == 0).then_some(fb)
}
