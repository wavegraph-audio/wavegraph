/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* The CPU0-only codec benchmark shares the monitored runtime but never
   launches CPU1. Retain the BSP's stack record even without that call. */
EXTERN(fm1_cpu1_stack_record)
/* Queued reads keep both 4 KiB runs outside the USB future. Allow for
   radio calibration on the startup stack and nested USB, DAC, and panel
   interrupts on the supervisor stack. Check both images with Stackgauge. */
__wavegraph_cpu0_usp_size = 36K + 256;
__wavegraph_cpu0_ssp_size = 41K;
INCLUDE wavegraph-app-only.ld

SECTIONS {
    /* Describe the CPU0 stack reservation to stackgauge. The reset prefix
       owns the watermark, so no initial stack contents belong in flash. */
    .wavegraph_cpu0 __sstack_bottom (NOLOAD) : {
        . += __stack_top - __sstack_bottom;
    } > ram
}
