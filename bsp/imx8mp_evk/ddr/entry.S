.section .entry,"ax"
.global _start
_start:
    msr daifset,#15
    mrs x9,CurrentEL
    cmp x9,#12
    b.ne 2f
    mrs x9,mpidr_el1
    tst x9,#0xff
    b.ne 2f
    mrs x9,sctlr_el3
    tst x9,#1
    b.ne 2f
    tbnz x9,#2,2f
    ldr x9,=__stack
    mov sp,x9
    ldr x9,=__bss
    ldr x10,=__end
1:  cmp x9,x10
    b.hs stage
    str xzr,[x9],#8
    b 1b
2:  wfe
    b 2b
