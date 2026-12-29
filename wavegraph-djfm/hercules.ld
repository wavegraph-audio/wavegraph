/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* The CPU0-only codec benchmark shares the monitored runtime but never
   launches CPU1. Retain the BSP's stack record even without that call. */
EXTERN(fm1_cpu1_stack_record)
/* With AAC, radio setup and the retained USB future use almost 36 KiB
   in the key-lock image. Leave 5 KiB for startup variation and keep
   the independent supervisor and CPU1 reservations intact. */
/* Two eight-sector runs add 4 KiB to the retained future. Give the
   diagnostic 3 KiB of spare RAM and keep the 4 KiB radio route margin.
   The linker still enforces the 1 KiB gap above CPU1's stack. */
/* The queue moves both runs (8 KiB) out of the task. Keep an extra
   256 bytes on the startup stack for the radio path. */
__wavegraph_cpu0_usp_size = DEFINED(__djfm_queue) ? (36K + 256) :
    (DEFINED(__djfm_read8) ? 44K : (DEFINED(__djfm_browser) ? 41K : 24K));
/* Reserve 4 KiB for the second USB role. Keep room for SOFT0, the
   catalog walk, and nested radio, DAC, and panel interrupts. IRQ reads
   move 2 KiB of this reservation to the BSP's packet staging. */
/* Extra command state, status bytes and retained future. Preserve the
   independent stack gap and the complete startup reservation. */
/* The extracted vocoder increases the RAM-resident DSP code. In queue
   builds give 256 bytes to startup and 512 to the inter-stack gap.
   Check all selected supervisor and IRQ routes on the linked image. */
__wavegraph_cpu0_ssp_size = DEFINED(__djfm_queue) ? 41K :
    (DEFINED(__djfm_command) ? (42K - 256) :
    (DEFINED(__djfm_usb_irq) ? 42K : (DEFINED(__djfm_browser) ? 44K : 32K)));
INCLUDE wavegraph-app-only.ld

SECTIONS {
    /* Describe the CPU0 stack reservation to stackgauge. The reset prefix
       owns the watermark, so no initial stack contents belong in flash. */
    .wavegraph_cpu0 __sstack_bottom (NOLOAD) : {
        . += __stack_top - __sstack_bottom;
    } > ram
}
