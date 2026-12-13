ENTRY(_start)
MEMORY { SRAM (rwx) : ORIGIN = 0x920000, LENGTH = 0x26000 }
SECTIONS {
    .text : { KEEP(*(.entry)) *(.text*) } > SRAM
    .rodata : { *(.rodata*) } > SRAM
    .data : { *(.data*) *(.got*) } > SRAM
    .bss (NOLOAD) : ALIGN(8) {
        __bss = .;
        *(.bss*) *(COMMON)
        . = ALIGN(8);
        __end = .;
    } > SRAM
    __stack = 0x960000;
    /DISCARD/ : { *(.eh_frame*) *(.comment*) }
}
