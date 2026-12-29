# wavegraph-vm

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

The WaveGraph VM checks and runs portable signal programs without a heap.
The host owns the processors, the sample buffers, and the event queues.
The VM owns the order in which each block visits the processors.

## From a program to a block

One oscillator can feed two speakers at different levels. Calling it
twice would advance its phase twice. Instead, the first instruction
calls it once and writes one mono block to bus 0. The second reads bus
0 and writes a quieter copy to bus 1. The two output taps select those
buses in playback order.

```rust
use wavegraph_vm::{Program, verify};

// A mono source produces bus 0. Gain 64/128 makes a quieter copy on bus 1.
let code = [1, 1, 0, 0, 1, 2, 0, 64];
let taps = [0, 1];
let report = verify(&code, &taps)?;
assert_eq!(report.signal_bytes::<f32>(128), Some(1024));

// Two instructions fit, with at most one input or output per native call.
let program = Program::<2, 1>::load(&code, &taps)?;
assert_eq!(program.resources(), report);
assert_eq!(program.taps(), [0, 1]);
# Ok::<(), wavegraph_vm::Error>(())
```

Each instruction reads only previously written buses, then appends its
results. The verifier therefore needs the number of buses written so
far and one bit per possible object index. Even a processor with no
outputs sets its bit, because it can still change state or emit events.
The final bus count bounds every output tap.

1. **Inspect.** `verify` checks the bytes and taps without keeping an
   instruction table. Use this optional step to choose a host budget.
   A call to object 7 needs eight table slots even if it is the only call.
2. **Load.** `Program::load` performs the same check while collecting
   instructions in fixed storage. It borrows the input indices and taps.
   `Program::decode` remains available for hosts that select buses themselves.
3. **Bind.** `Program::bind` checks each referenced object and its signal
   port counts. A host can bind one immutable program to several sets of
   processors. Each set keeps its own oscillator phases and filter history.
4. **Render.** `Patch::render` checks buffers and incoming events before
   running the block. The host supplies a `Dsp` backend and can observe
   every bus, including intermediate signals. Read `Patch::taps` for the
   current output order.

Between blocks, `Patch::replace` checks the candidate against the existing
processors and available bus count. Success switches the instructions
and taps together. Failure preserves both. The optional `async` feature
lets an editor wait for the first block accepted by the output.

### When a voice leaves the schedule

Suppose an edit disconnects a held voice just before its note-off arrives.
`render` rejects a nonempty batch for that slot before writing audio.
Silently dropping the release can leave the voice sounding on its return.
Use the two operations independently according to the lifetime of the voice.

* **Park and resume.** `replace` preserves the disconnected voice's state.
  Before rendering, `route_events` takes a mutable table of borrowed
  slices. It returns each nonempty inactive batch to a host callback in
  slot order and clears that entry. Reconcile pending releases before
  resuming. The active events still undergo the usual render checks.
* **Retire.** `replace_with` visits each newly disconnected processor once
  in the previous call order. Even through `Program::bind`, the callback
  can call `processor.try_reset()`. The mono and stereo one-shot players
  stop and keep their clips. The default returns `false` and keeps all
  state. In that case, reconcile the parked voice's releases before reuse.
  The new schedule is already active when the callback runs. A failed
  edit or a move within the schedule never triggers it.

Both operations use a temporary 256-bit set of called slots. No extra
storage is retained between blocks. Replacement still switches at a block
boundary. It does not smooth the change in level or topology.

## Headroom

Mix two copies of a signal at 0.8, then add a third at -0.8. The sum
reaches 1.6 before returning to 0.8. Clipping the first sum to 1 would
leave only 0.2. With the standard backends, an output tap can observe
the clipped sum while the next MIX still reads 1.6. Existing v1 graphs
that relied on early clipping can sound different.

* **Float.** GAIN and MIX carry the floating-point amplitude through
  later instructions and native processors. Only machine overflow is
  limited to the largest finite magnitude. After all readers finish,
  the VM clips the selected taps to `[-1, 1]`. With no taps, including
  `Program::decode` and the C API, it clips every arithmetic result for
  the host and leaves native planes as written. Float rounding can still
  make different groupings disagree.
* **Q23.** The VM counts units of 2^-23 in a signed 32-bit accumulator.
  This gives eight extra bits, about 48 dB of headroom. GAIN multiplies
  in 64 bits and rounds down after dividing by 128. Both operations
  saturate at the 32-bit limits. An `I24` inlet or caller-owned plane
  always contains valid 24-bit PCM. Other arithmetic readers still get
  the full count. An explicit PCM processor can therefore impose a
  clipping boundary in a graph.

### When Q23 arithmetic runs

Suppose each channel declares a voice, an insert, a fader, and an
addition to a running sum. The next voice has no use for the sum.
The VM reserves its bus number immediately but waits to compute the
samples until a native inlet reads them or the block ends. It follows
dependencies backwards to the oldest required instruction and evaluates
them in forward order. The unmetered mixer computes each sum once.
Each native processor still runs once, in bytecode order, and the host
can still inspect every plane. Independent trims and deck sums use the
existing block kernels.

A meter after every strip needs each partial sum immediately. It gets
24-bit PCM, but the next addition needs all 32 bits. A wide count is
live while a pending GAIN or MIX reads it. A native processor's own
output always starts a new PCM signal.

For blocks of up to 128 frames on hosted targets, the VM keeps up to
four live planes across calls. That covers the two dry signals of a
stereo insert alongside the two running sums. Each plane stays with
its bus until the last arithmetic reader runs. A short-lived trim can
then miss the cache without displacing a long running sum. The reverse
walk finds replacements in descending bus order as it visits their
producers. While the live counts fit, each instruction runs once.

The cache has room for 512 counts. A block of 129 to 170 frames gets
three planes, up to 256 frames two, up to 512 frames one, and longer
blocks none. It costs 2 KiB of stack on hosted targets, plus 256 bytes
of reader counts. To skip unrelated instructions in the sample loop,
hosted builds also reserve up to 2 KiB for compact operands during wide
arithmetic. Bare-metal builds (`target_os = "none"`) omit all three and
walk the original instructions. Both paths use one 1 KiB scratch frame
outside native calls, plus small sets of bus indices.

When a required count is not cached, the VM reconstructs it from the
original native outputs. Repeated reads of growing chains can cost
quadratic work when more counts are live than there are planes, or on
targets without the cache. Sparse dependencies can also require
repeated scans over intervening instructions. A long-lived bus with a
distant reader can hold a slot even if other buses need it more often.

Run `cargo kani -p wavegraph-vm --lib --no-default-features` to check
Q23 gain, plane capacity, and the bounded reader and slot transitions.
A one-frame proof runs the wide MIX loop on arbitrary signed counts.
It checks both the clipped meter value and the wide result when either
input slot becomes the output. The DSP tests compare the deferred
evaluator with an eager integer model across all cache sizes, including
a graph with six competing sums.

Custom backends choose `Dsp::bus_format`. The default retains their
existing gain and mix operations. A standalone call to a saturating
kernel still writes a clipped output.

## Boundaries

The VM is `no_std` and forbids unsafe code. The resource report counts
signal storage separately from processor state, queues, and the decoded
table. It cannot bound the running time of a native processor. The host
chooses trusted implementations and checks that they meet its deadline.

The [Lean model](https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-lean)
proves bus bounds, unique calls, and successful block execution for
schedules accepted by its verifier under an explicit processor contract.
Host tests compare the Rust and Lean verifiers on compiled FM-1 rack
programs and edits to their bytes and taps. A separate test records
retirement, event routing, and the batches seen inside each processor
for comparison with the Lean model.

See [wavegraph-core] for the v1 wire format, [wavegraph-compiler] for
WGL source, and [wavegraph-dsp] for a software backend and a worked example
of changing the route during a held note.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-vm?logo=rust
[crate]: https://crates.io/crates/wavegraph-vm
[docs-badge]: https://docs.rs/wavegraph-vm/badge.svg
[docs]: https://docs.rs/wavegraph-vm/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vm.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-vm.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[wavegraph-core]: https://docs.rs/wavegraph-core/latest/wavegraph_core/bytecode/
[wavegraph-compiler]: https://docs.rs/wavegraph-compiler/
[wavegraph-dsp]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/bytecode/
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/LICENSE-MIT
