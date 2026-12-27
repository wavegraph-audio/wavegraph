/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* The CPU0-only codec benchmark shares the monitored runtime but never
   launches CPU1. Retain the BSP's stack record even without that call. */
EXTERN(fm1_cpu1_stack_record)
/* With AAC, radio setup and the retained USB future use almost 36 KiB
   in the key-lock image. Leave 5 KiB for startup variation and keep
   the independent supervisor and CPU1 reservations intact. */
__wavegraph_cpu0_usp_size = DEFINED(__djfm_browser) ? 41K : 24K;
/* Reserve 4 KiB for the second USB role. Keep room for SOFT0, the
   catalog walk, and nested radio, DAC, and panel interrupts. */
__wavegraph_cpu0_ssp_size = DEFINED(__djfm_browser) ? 44K : 32K;
INCLUDE wavegraph-app-only.ld

SECTIONS {
    /* Describe the CPU0 stack reservation to stackgauge. The reset prefix
       owns the watermark, so no initial stack contents belong in flash. */
    .wavegraph_cpu0 __sstack_bottom (NOLOAD) : {
        . += __stack_top - __sstack_bottom;
    } > ram
}
