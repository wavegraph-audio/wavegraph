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

Licensed under either [Apache-2.0] or [MIT], at your option.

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
[Apache-2.0]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/LICENSE-APACHE
[MIT]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/LICENSE-MIT
