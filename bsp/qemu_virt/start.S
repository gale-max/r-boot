// QEMU virt BIOS, one CPU, MMU and caches off.
.section .entry,"ax"
.global _start
_start:
 b 5f
 .ascii "RBOOT64!"
 .long {secure}
 .long {el}
 .long {auth}
5:
 .if {el} == 3
 mrs x9,mpidr_el1
 tst x9,#0xff
 b.eq 7f
8: wfe
 b 8b
7:
 mrs x9,CurrentEL
 cmp x9,#12
 b.ne 9f
 mov x9,#0x531
 msr scr_el3,x9
 msr cptr_el3,xzr
 mov x9,#0x3c9
 msr spsr_el3,x9
 adr x9,9f
 msr elr_el3,x9
 eret
9:
 .endif
 .if {el} >= 2
 mrs x9,CurrentEL
 cmp x9,#8
 b.ne 6f
 mov x9,#0x80000000
 msr hcr_el2,x9
 msr cptr_el2,xzr
 mov x9,#3
 msr cnthctl_el2,x9
 msr cntvoff_el2,xzr
 mov x9,#0x3c5
 msr spsr_el2,x9
 adr x9,6f
 msr elr_el2,x9
 eret
6:
 .endif
 mov x19,x0
 .if {el} == 3
 mov x20,x1
 .endif
 msr daifset,#15
 adr x0,_start
 ldr x1,=_start
 ldr x2,=_end
1:
 ldp x3,x4,[x0],#16
 stp x3,x4,[x1],#16
 cmp x1,x2
 b.lo 1b
 ldr x2,=_zero_end
2:
 cmp x1,x2
 b.hs 3f
 stp xzr,xzr,[x1],#16
 b 2b
3:
 dsb sy
 ic iallu
 dsb sy
 isb
 ldr x0,=0x40800000
 mov sp,x0
 mov x0,x19
 .if {el} == 3
 mov x1,x20
 .endif
 ldr x9,=main
 br x9
