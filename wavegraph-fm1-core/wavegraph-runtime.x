/* Keep the BSP memory map and startup symbols. Graph initialization runs on
   the user stack. Nested panel, display and audio work uses the supervisor stack. */
INCLUDE fm1-storage.x
PROVIDE(__wavegraph_job_reserve = 0);
SECTIONS {
  /* The BSP enters the renderer on this allocation and keeps its private SSP. */
  .wavegraph_cpu1 (NOLOAD) : ALIGN(32) {
    __cpu1_mailbox = .;
    KEEP(*(.wavegraph.job))
    __cpu1_payload_end = .;
    . = MAX(., __cpu1_mailbox + __wavegraph_job_reserve);
    . = ALIGN(32);
    __cpu1_mailbox_end = .;
    __cpu1_ustack_bottom = .;
    . += 12K;
    __cpu1_ustack_top = .;
  } > ram
}
/* Applications with larger graphs can override these before the include. */
PROVIDE(__wavegraph_cpu0_usp_size = 16K);
PROVIDE(__wavegraph_cpu0_ssp_size = 20K);
__sstack_top = __stack_top - __wavegraph_cpu0_usp_size;
__sstack_bottom = __sstack_top - __wavegraph_cpu0_ssp_size;
ASSERT(__wavegraph_job_reserve == 0 || __cpu1_payload_end <= __cpu1_mailbox + __wavegraph_job_reserve,
       "WaveGraph block exceeds its mailbox")
ASSERT(__fm1_statics_end <= __cpu1_mailbox, "CPU1 storage overlaps BSP statics")
ASSERT(__cpu1_ustack_top + 1K <= __sstack_bottom, "WaveGraph needs a 1 KiB CPU0 stack margin")
/* The BSP's USB window experiments retained SRAM here across software reset.
   This app reserves one record, outside both stacks and the ROM update mailbox. */
__wavegraph_fault_sram = 0x01c7c000;
ASSERT(__stack_top <= __wavegraph_fault_sram && __wavegraph_fault_sram + 64 <= 0x01c7fd80,
       "USB fault record overlaps application RAM or the loader mailbox")

__fm1_cpu1_stack_bottom = __cpu1_ustack_bottom;
__fm1_cpu1_stack_top = __cpu1_ustack_top;
__fm1_cpu0_stack_floor = __sstack_bottom;
INCLUDE fm1-cpu1-stack.x
INCLUDE fm1-stack-watermark.x
