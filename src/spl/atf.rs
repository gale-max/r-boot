//! AArch64 TF-A bl_params_t v2, BL31 and nonsecure BL33, no BL32.
//! The parameter block lives above the diagnostic record, below the SPL stack.
use core::{arch::asm, ptr::write_volatile};
const PARAMS: usize = 0x947000;
#[repr(C)]
struct Header {
    kind: u8,
    version: u8,
    size: u16,
    attr: u32,
}
impl Header {
    fn new<T>(kind: u8, attr: u32) -> Self {
        Self {
            kind,
            version: 2,
            size: core::mem::size_of::<T>() as u16,
            attr,
        }
    }
}
#[repr(C)]
struct Params {
    h: Header,
    head: usize,
}
#[repr(C)]
struct Node {
    id: u32,
    pad: u32,
    image: usize,
    ep: usize,
    next: usize,
}
#[repr(C)]
struct Image {
    h: Header,
    base: usize,
    size: u32,
    max: u32,
}
#[repr(C)]
struct Entry {
    h: Header,
    pc: usize,
    spsr: u32,
    pad: u32,
    args: [u64; 8],
}
const _: () = {
    assert!(size_of::<Params>() == 16);
    assert!(size_of::<Node>() == 32);
    assert!(size_of::<Image>() == 24);
    assert!(size_of::<Entry>() == 88);
};
use core::mem::size_of;
/// # Safety
/// Called once at EL3, after verifying both images. OCRAM PARAMS is exclusive.
pub unsafe fn enter(bl31_size: usize, bl33_size: usize) -> ! {
    let first = PARAMS + 16;
    let second = first + 32;
    let ep = second + 32;
    let img = ep + 88;
    write_volatile(
        PARAMS as *mut Params,
        Params {
            h: Header::new::<Params>(5, 0),
            head: first,
        },
    );
    write_volatile(
        first as *mut Node,
        Node {
            id: 3,
            pad: 0,
            image: img,
            ep: 0,
            next: second,
        },
    );
    write_volatile(
        second as *mut Node,
        Node {
            id: 5,
            pad: 0,
            image: img + 24,
            ep,
            next: 0,
        },
    );
    for (addr, base, size, max) in [
        (img, super::fit::BL31, bl31_size, 0x20000),
        (img + 24, super::NEXT, bl33_size, 0x200000),
    ] {
        write_volatile(
            addr as *mut Image,
            Image {
                h: Header::new::<Image>(2, 0),
                base,
                size: size as u32,
                max,
            },
        );
    }
    let mut args = [0; 8];
    args[0] = super::DTB as u64;
    args[1] = ddr::handoff::ADDRESS as u64;
    write_volatile(
        ep as *mut Entry,
        Entry {
            h: Header::new::<Entry>(1, 1),
            pc: super::NEXT,
            spsr: 0x3c9,
            pad: 0,
            args,
        },
    );
    asm!("dsb sy","ic iallu","dsb sy","isb","br x9",in("x9")super::fit::BL31,in("x0")PARAMS,
        in("x1")super::DTB,in("x2")0usize,in("x3")0usize,options(noreturn))
}
