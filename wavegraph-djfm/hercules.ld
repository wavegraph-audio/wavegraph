/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* The CPU0-only codec benchmark shares the monitored runtime but never
   launches CPU1. Retain the BSP's stack record even without that call. */
EXTERN(fm1_cpu1_stack_record)
/* Size the RTICX startup and interrupt stacks separately. The
   browser's retained futures need about 36 KiB on the user stack. */
__wavegraph_cpu0_usp_size = DEFINED(__djfm_browser) ? 40K : 24K;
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
