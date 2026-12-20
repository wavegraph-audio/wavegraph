/* Define geometry before the BSP computes its storage boundary. */
__fm1_storage_slots = 1;
__fm1_storage_copy_sectors = 3;
__wavegraph_job_reserve = 4928;
/* Startup reached 34,276 bytes of USP while decoding the factory graph in
   the emulator. Keep that frame out of the interrupt stack, including
   when the first panel tick arrives during initialization. */
__wavegraph_cpu0_usp_size = 40K;
__wavegraph_cpu0_ssp_size = 24K;
INCLUDE wavegraph-fm1.ld

/* XIP only. Reset to the loader before reuse of its workspaces. */
ASSERT(SIZEOF(.fm1_stage) > 0, "missing echo history")
ASSERT(SIZEOF(.fm1_plugins) > 0, "missing SEQ banks")
ASSERT(SIZEOF(.fm1_app) > 0, "missing sample clipboard")

SECTIONS {
    /* Give the stack checker a writable ELF interval for both CPU0 stacks.
       Only the reset prefix paints them. No stack bytes go into flash. */
    .wavegraph_cpu0 __sstack_bottom (NOLOAD) : {
        . += __stack_top - __sstack_bottom;
    } > ram

    /* The packager installs this ELF-only seed into copy A. It is outside
       the CRC-covered app and has no load segment of its own. */
    .wavegraph_factory 0 (INFO) : { KEEP(*(.wavegraph.factory)) }
}
