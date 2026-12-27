/* Linker script for Keychron G6 HE 8K executable code cave (MCUboot header padding) */
MEMORY {
    CAVE (rx) : ORIGIN = 0x20000820, LENGTH = 0x07e0 /* 2,016 bytes: 0x20000820..0x20000fff */
}

SECTIONS {
    .text 0x20000820 : {
        KEEP(*(.text.hook_hall_sample_trampoline))
        KEEP(*(.text.hook_hall_press))
        KEEP(*(.text.hook_paw_read_burst))
        KEEP(*(.text.cmd6b_trampoline))
        *(.text .text.*)
        . = ALIGN(4);
        KEEP(*(.rodata.defaults))
        *(.rodata .rodata.*)
        . = ALIGN(4);
    } > CAVE

    /DISCARD/ : {
        *(.ARM.exidx* .ARM.extab* .comment .note* .eh_frame*)
    }
}

ASSERT(SIZEOF(.text) <= 0x07e0, "Custom firmware payload exceeded 2,016-byte code cave!")
