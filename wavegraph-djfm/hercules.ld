/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* RTICX retains the USB session, including FAT cursors and both loaded tracks,
   in the startup frame. Keep the interrupt stack separate. */
__wavegraph_cpu0_usp_size = DEFINED(__djfm_browser) ? 48K : 24K;
/* USB and catalog polls run on the supervisor stack. Allow space for
   the catalog reader and for the radio and DAC to preempt it. */
__wavegraph_cpu0_ssp_size = DEFINED(__djfm_browser) ? 40K : 32K;
INCLUDE wavegraph-app-only.ld
