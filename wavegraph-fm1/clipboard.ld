/* Define geometry before the BSP computes its storage boundary. */
__fm1_storage_slots = 1;
__fm1_storage_copy_sectors = 3;
__wavegraph_job_reserve = 4928;
INCLUDE wavegraph-fm1.ld

/* XIP only. Reset to the loader before reuse of its workspaces. */
INCLUDE fm1-xip-ram.x
ASSERT(SIZEOF(.fm1_stage) > 0, "missing echo history")
ASSERT(SIZEOF(.fm1_plugins) > 0, "missing SEQ banks")
ASSERT(SIZEOF(.fm1_app) > 0, "missing sample clipboard")

/* The packager installs this ELF-only seed into copy A. It is outside the
   CRC-covered app and has no load segment of its own. */
SECTIONS {
    .wavegraph_factory 0 (INFO) : { KEEP(*(.wavegraph.factory)) }
}
