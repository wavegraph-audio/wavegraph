/* Keep CPU1 held through RAM initialization and radio calibration. */
EXTERN(fm1_cpu1_probe_reset)
/* Keep the existing CPU0 stack reservations during dual-core testing. */
__wavegraph_cpu0_usp_size = 24K;
__wavegraph_cpu0_ssp_size = 32K;
INCLUDE wavegraph-app-only.ld
