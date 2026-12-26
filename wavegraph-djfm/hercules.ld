/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* The CPU0-only codec benchmark shares the monitored runtime but never
   launches CPU1. Retain the BSP's stack record even without that call. */
EXTERN(fm1_cpu1_stack_record)
/* Split the same 88 KiB between RTICX startup and interrupt work. The
   browser's retained futures need about 31 KiB on the user stack. */
__wavegraph_cpu0_usp_size = DEFINED(__djfm_browser) ? 40K : 24K;
/* SOFT0 can use nearly 40 KiB walking a catalog. Leave headroom for
   radio, DAC, and panel interrupts preempting that walk. */
__wavegraph_cpu0_ssp_size = DEFINED(__djfm_browser) ? 48K : 32K;
INCLUDE wavegraph-app-only.ld

SECTIONS {
    /* Describe the CPU0 stack reservation to stackgauge. The reset prefix
       owns the watermark, so no initial stack contents belong in flash. */
    .wavegraph_cpu0 __sstack_bottom (NOLOAD) : {
        . += __stack_top - __sstack_bottom;
    } > ram
}
