ENTRY(_start)
SECTIONS {
 . = 0x40200000;
 .text : { KEEP(*(.entry)) *(.text*) }
 .rodata : { *(.rodata*) }
 .data : { *(.data*) *(.got*) . = ALIGN(16); }
 _end = .;
 .bss (NOLOAD) : { *(.bss*) . = ALIGN(16); }
 _zero_end = .;
 ASSERT(_zero_end < 0x40400000, "firmware too large")
 /DISCARD/ : { *(.eh_frame*) }
}
