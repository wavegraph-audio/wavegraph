/* Runs once on CPU0 after the BSP reset prefix established both CPU0
   stacks and held CPU1. No live Rust objects or stack frames exist yet. */
.section .text.wavegraph_init,"ax",@progbits
.global __wrap__start
__wrap__start:
    r0 = __cpu1_mailbox
    r1 = __cpu1_mailbox_end
    r2 = 0
2:  if (r0 >= r1) goto 3f
    [r0+0] = r2
    r0 = r0 + 4
    goto 2b
3:  goto __real__start

/* WaveGraph's 64-byte crash record is outside application allocations and
   bootloader mailboxes. A cold read can return any word. Mask byte offsets
   to aligned words inside the slot. SSYNC/CSYNC order individual accesses. */
.section .text.wavegraph_fault,"ax",@progbits
.global wavegraph_fault_read
wavegraph_fault_read:
    r1 = __wavegraph_fault_sram
    r0 = r0 & 60
    r1 = r1 + r0
    ssync
    r0 = [r1+0]
    rts
.global wavegraph_fault_write
wavegraph_fault_write:
    r2 = __wavegraph_fault_sram
    r0 = r0 & 60
    r2 = r2 + r0
    [r2+0] = r1
    csync
    rts
