# wavegraph-compiler

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Compile a WaveGraph Language (WGL) patch (`.wg`) to signal bytecode. The
caller supplies a catalog of native object types and their named signal ports.
The compiler returns the bytecode, the native object declarations in binding
order, and the left and right output bus IDs. It supports `no_std` with `alloc`.

This patch averages a stereo input on the left output and sends the original
right channel to the right output. The [render test][render] compiles
the [patch file][stereo] and checks both channels through the
`wavegraph-vm` interpreter with the software backend from `wavegraph-dsp`.

```text
node input stereo
gain halfLeft input.left 64
gain halfRight input.right 64
mix mono halfLeft.out halfRight.out
output left mono.out
output right input.right
```

## Compile a patch in `build.rs`

Add `wavegraph-compiler` as a build dependency with the `build` feature.
This build script compiles the stereo patch above and writes
`OUT_DIR/monitor.wgb`. Supply the ports of the native processors in your host.

```rust,no_run
# #[cfg(feature = "build")]
fn main() -> std::io::Result<()> {
    use wavegraph_compiler::{NodeSpec, build};

    let patch = build::compile(["patches/monitor.wg"], |kind| {
        (kind == "stereo").then_some(NodeSpec { inputs: &[], outputs: &["left", "right"] })
    })?;
    patch.write_bytecode("monitor.wgb")
}
# #[cfg(not(feature = "build"))]
# fn main() {}
```

Embed the result with `include_bytes!(concat!(env!("OUT_DIR"), "/monitor.wgb"))`.
The bytecode calls native processors by index. Use `patch.nodes` to bind them
in declaration order and `patch.outputs` to identify the stereo output buses.
Pass several paths to `build::compile` to share definitions or routing between
programs. Cargo watches every input. The [FM-1 rack][fm1-rack] builds its full-
and half-gain programs from the same graph and two different output routings.

## Language

Write one statement per line. Whitespace separates tokens. A `#` anywhere
starts a comment that runs to the end of the line. Blank lines are ignored.
Names are case-sensitive. An endpoint identifies a local object by its
alias or by the instance ID declared on a native node.

```text
name     = [A-Za-z][A-Za-z0-9_]*
serial   = [1-9][0-9]*
instance = name "." serial
port     = name ("." name)*
endpoint = name "." (serial ".")? port
```

In `node acid tb303 instance=tb303.1`, both `acid.out` and `tb303.1.out`
refer to the same outlet. The ID must match the node type, and its serial
must fit in a nonzero `u32` without leading zeros. Each ID is unique in the
expanded graph. Both spellings are local to the patch declaring the node.

Every port component starts with a letter. In `osc.2.audio.left` the
port is `audio.left`. A dotted port is a single catalog name. Subpatches
expose only their declared inlets and outlets. Hosts can use
`Endpoint::parse` for options that take an endpoint.

| Statement | Meaning |
| --- | --- |
| `node NAME TYPE [KEY=VALUE ...]` | Declare a native object. The caller interprets its constructor options. |
| `connect SOURCE.OUTLET DESTINATION.INLET` | Connect a named signal outlet to a named signal inlet. Each inlet takes one source. An outlet can feed several inlets. |
| `gain NAME SOURCE.OUTLET LEVEL` | Scale a signal by LEVEL/128 (0–255). The result is `NAME.out`. |
| `mix NAME A.OUTLET B.OUTLET` | Sum two signals with [internal headroom](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-vm/README.md#headroom). The result is `NAME.out`. |
| `output left SOURCE.OUTLET`, `output right SOURCE.OUTLET` | Bind the two physical outputs. Both can use the same bus. |
| `patch TYPE` … `end` | Define a reusable patch at file scope. Instantiate it with `node NAME TYPE`. |
| `inlet NAME` | Receive a cable from the parent. Use `NAME.out` inside the patch. |
| `outlet NAME SOURCE.OUTLET` | Expose a source as a named outlet of this instance. |
| `outlet NAME SOURCE.OUTLET keys=36,35` | Forward these keys on a MIDI note outlet. The first key is preferred for transmission. |

Connections may precede declarations. Native object IDs follow declaration
order. The compiler schedules producers before consumers, breaking ties by
declaration order. An invalid connection, an undriven inlet, or a signal cycle
produces a diagnostic with a source line. The bytecode can address 256 native
objects and 256 signal buses.

On a `node` line, each option occupies one token. Its first `=` separates a
nonempty key and value. Each key may appear once per node. The compiler
reserves `instance` and returns its canonical ID in the original option
position. It passes other options through in source order. For example,
the desktop sequencer reads
`steps=36!+39,42,-` as an accented 36 together with 39, then 42, then a rest.
Both `left` and `right` must be bound once in the top-level signal patch.

### Migrating existing patches

The compiler imports `instance=tb303_1` as `instance=tb303.1`. An alias
named `tb303_1` keeps its spelling and its cables. Rename catalog ports
such as `1.out` to `voice1.out` in both the catalog and its patches.
The compiler rejects invalid ports at the node declaration, even if unused.

### Subpatches

```text
patch Half
    inlet audio
    gain trim audio.out 64
    outlet out trim.out
end

node input stereo
node monitor Half
connect input.left monitor.audio
output left monitor.out
output right input.right
```

Definitions may follow their instances and refer to other definitions in the
same file. Local patch types take precedence over native types. Each instance
gets its own native leaves, identified by paths such as `kit.snare`. The
compiler expands them in declaration order. Wiring through a boundary adds
no native call, bus or audio block of latency. Constructor options belong to
native leaves. Recursive instantiation, feedback through transparent ports,
and expansion beyond 4,096 subpatch instances produce compile errors.

### Compile an instrument with named outputs

Use `compile_source` to select a named patch that generates sound without
external signal inputs. It returns the native nodes and scheduled bytecode
along with a list of `(name, bus)` pairs in outlet order. Each name taps an
existing bus. A patch can expose one signal under several names.

```rust
use wavegraph_compiler::{NodeSpec, compile_source};

let source = "
    patch Drum
        node body kick
        gain trim body.out 64
        outlet mix trim.out
        outlet key body.out
    end";
let drum = compile_source(source, "Drum", |kind| {
    (kind == "kick").then_some(NodeSpec { inputs: &[], outputs: &["out"] })
})?;
assert_eq!(drum.outputs, [("mix".into(), 1), ("key".into(), 0)]);
# Ok::<(), wavegraph_compiler::CompileError>(())
```

Here the kick drives the sidechain at full level while the mix hears it
at half level. The kick runs once. The caller can also instantiate `Drum`
inside a stereo rack and connect `drum.key` to a compressor.

### Inspect the signal schedule

The [808][tr808-wg] keeps signal and MIDI wiring in one file. Call
`Module::parse` once and keep the source text alive while choosing entry
points. Follow a Note On for key 42 through the top-level MIDI inlet.
`module.notes()` routes it to `ClosedHat`. To find the sound that the strike
gates, `module.source("Tr808", catalog)` expands the metal section. One
`Metal` call produces two values. Both hats read the first and the cowbell
reads the second.
The shared oscillator bank advances once.

The module borrows names from the text. Each expansion starts with fresh
instance bindings, so a kit and a single voice can use different catalogs.
A schedule owns the resolved names and can outlive the module. Use
`module.rack(catalog)` for the top-level stereo wiring. The text entry
points below parse a temporary module for callers with a single graph.

Use `ir::rack` for a stereo rack or `ir::source` for a named patch. Both
return a checked [schedule](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-compiler/src/ir.rs).
Its three tables answer different questions.

| Method | What determines the order? | What the backend sees |
| --- | --- | --- |
| `nodes()` | Native declaration order | A `NodeId` selects the state, options, and instance binding. |
| `operations()` | Dependencies, then declaration order for ties | Each step reads earlier `ValueId`s in port order and assigns a consecutive range of results. |
| `outputs()` | Stereo sides or named outlet order | Each outlet selects an existing value. Several names can share a tap. |

Count logical values with `value_count()`. A block host can turn the
schedule into v1 bytecode with `into_compiled()`. The existing `compile`
and `compile_source` functions do this automatically. A Rust generator
can use the same operations directly, leaving a shared sample in a
local variable. The schedule adds no buffers to the renderer.

### Size a block host

Call `schedule.resources()` before consuming a rack or named source.
With the `build` feature, `build::rack` returns this schedule for a set
of files. Budget one state slot per native object, one instruction per
operation, and one mono block per value. A shared tap adds no samples.

For example, sending one source to both sides of a stereo output takes
one block. Adding a gain to just the right side takes a second block.
At 128 frames per block and four bytes per sample, the two blocks need
`2 * 128 * 4 = 1024` bytes. The loader can recompute these counts from
the encoded instructions and the output list alone.

```rust
use wavegraph_compiler::{NodeSpec, ir};

let rack = ir::rack(
    "node mic input
     gain half mic.out 64
     output left mic.out
     output right half.out",
    |kind| (kind == "input").then_some(NodeSpec { inputs: &[], outputs: &["out"] }),
)?;
let usage = rack.resources();
assert_eq!(usage.signal_bytes::<f32>(128), Some(1024));
let patch = rack.into_compiled();
assert_eq!(wavegraph_vm::verify(&patch.bytecode, &patch.outputs), Ok(usage));
# Ok::<(), wavegraph_compiler::CompileError>(())
```

### Typed messages

Use `build::messages::schedule_module` to inspect typed routes, or
`module.scheduled_bindings(...)` to generate their Rust calls. Both bind
receivers to the same declaration slots as the signal schedule. A map can
have an instance ID, but it consumes no signal state. A cable inside a
subpatch can only use IDs from its own scope.

A cutoff edit and a decay edit can both fit in a `u16`. Sending one to the
other's receiver is still a wiring error. In the [subtractive example][lead],
the host declares `cutoff` as `Hz` and `decay` as `Millis` in Rust. The patch
decides where each value goes.

```text
    connect cutoff.out voice.cutoff
    connect decay.out shape.in
    connect shape.out voice.amp
    connect shape.out voice.filter
```

Here `shape` is a Rust function that turns milliseconds into an `Adsr`.
One call produces the settings for both envelopes. The voice continues to
advance each envelope at the sample rate. The [generated Rust][dispatch]
contains just the calls needed at the event frame.

```text
let v1 = voice::pluck(v0);
SubtractiveVoice::set_amp_envelope(synth, v1);
SubtractiveVoice::set_filter_envelope(synth, v1);
```

With the `build` feature, `build::messages::compile` returns a normal
`CompiledSource` and one straight-line route per public control. Use
`build::messages::rust_bindings` to compile the same patch and generate a
Rust function for each route. In the [host binding][lead-rust],
`bind_message!(control on: Note)` declares the payload and
`bind_message!(receiver "strike" => SubtractiveVoice::strike)` infers the
destination type from the method. The cable from `on.out` to
`voice.strike` becomes a direct call inside `route_on`.

Supply a mutable reference expression for each native signal node in
declaration order. Two voices might use `&mut synth.left` and
`&mut synth.right`. A conversion such as `bind_message!(map voice::pluck)`
uses a local variable and takes no state slot. The host provides the Rust
paths, checks or executes the returned signal schedule, and includes the
generated functions in a private module. The [shared synth patch][synth]
uses a single state slot, once per allocated voice. Its generator uses
`build::messages::scheduled_bindings` to inspect the dry signal path and
emit the same routes without encoding bytecode.

Print the bindings or compare the generated calls with handwritten
dispatch from the workspace root.

```sh
cargo run --locked -p wavegraph-dsp --example subtractive
cargo test --locked -p wavegraph-dsp --example subtractive
```

- Declare each public control with `Inlet::of::<T>`. Use `Inlet::receiver`
  to infer a destination's payload from `fn(&mut State, T)`. Rust type
  aliases match. Distinct newtypes require an explicit `Native::map`.
  Type identity stays in the build process. A type name in a diagnostic
  serves only to explain a mismatch.
- Each connected receiver or map has one driver. A map is a pure
  `fn(I) -> O` with ports `in` and `out`. Every public inlet and map must
  reach a receiver. Feedback and implicit merges are rejected.
- Follow each branch to completion in cable order, including through
  subpatches. At a frame boundary the host finishes one route before
  applying the next event in sender order. The host owns timing, parameter
  keys, and range checks.
- Routes carry `Copy + 'static` controls into signal
  processors. Public outputs are signals. The existing MIDI compiler,
  signal bytecode, and `Process` contract are unchanged.

### Fuse a source patch into one sample loop

For a graph of single-rate kernels, use `build::compile_region` with a
fixed binding table or `build::FusionPlan::analyze` on an `ir::Source`.
For already encoded programs, `build::fuse` and `build::fuse_span` check
the supplied bytes before using the same fusion pass. The build
script supplies a Rust callable for each object. WGL determines which
results feed which arguments. In the [subtractive patch][synth],
`Subtractive` handles typed controls at event boundaries. The voice
crate compiles `SubtractiveSignal` into this shared loop body.

```text
{
    let s0 = frame.oscillator();
    let s1 = frame.amp_envelope();
    let s2 = frame.filter_envelope();
    let s3 = frame.select(s1, s2);
    let s4 = frame.low_pass(s0, s3);
    frame.amplify(s4, s1)
}
```

The selector and the VCA read the same `s1`. Inlining the expression at
both uses would advance the amplitude envelope twice. Each bus therefore
becomes a local, with the final call returning the sample directly.
The host still splits the block at event frames and owns the sample loop.
There are no block buffers or bytecode instructions between these calls
on the target.

The contract is deliberately narrow. Each native call consumes one
value per input and produces one copyable result per tick. Each object
owns its state, every path leads to the same output, and no call needs
future samples. Rust checks the signal types at the generated call sites.
Block processors can participate through explicit adapters that pass
borrowed slices. Built-in gains and mixers and multi-output nodes still
use the ordinary signal backend. Fusion is opt-in.

This is the unit-rate case of [synchronous dataflow][sdf]. The fixed
rates give a repeating schedule one frame long. [StreamIt, section
4.1][streamit] uses local values to eliminate buffers during fusion.
[Faust][faust] also generates a scalar loop by default and can split
it for vectorization. [Halide's scheduling tutorial][halide] explores
the tradeoff between storing a result and computing it again. Here a
stateful producer rules out recomputation.

[sdf]: https://ptolemy.berkeley.edu/publications/papers/87/staticscheduling/
[streamit]: https://people.csail.mit.edu/thies/papers/streamit-622.pdf#page=8
[faust]: https://faustdoc.grame.fr/manual/compiler/
[halide]: https://halide-lang.org/docs/tutorial/lesson_08_scheduling_2.html

### Partial fusion across a voice bank

The host chooses the boundaries between loops. In [Hoover][hoover-wg],
the outer graph runs once per span. A modulation source fills a slice
with noise and pulse widths. The bank reads that slice, adds each key
to the same dry buffer, and lends the result to the stereo chorus.
The inner graph runs once per sample of one active key. Its intermediate
signals stay in locals. This preserves the shared clocks and the
existing block operations on either side of the fused loop.

To inspect a specialization, call `build::plan_region` and iterate over
`plan.steps()`. Each step pairs the original operation with a Rust binding
and its placement. The binding tells the compiler what can change.

- `Kernel::Tick` runs once per iteration. Use it for changing inputs,
  oscillator phases, delay lines, and filters with memory.
- `Kernel::Pure` depends only on its inputs and fixed span parameters.
  If every input is invariant, the compiler emits the call in `setup`
  before the loop. Otherwise it stays in the loop `body`.

Call `plan.emit()` to generate the two Rust fragments. Use
`span.into_expression()` when the caller evaluates a single tick. It
includes any setup in the same scope, even if a later change makes a
previously moving input constant.

The [Hoover bindings][hoover-build] use `module.plan_region` to schedule
the voice once, then derive the held plan from the moving plan.

```rust
# #[cfg(feature = "build")]
# fn example() -> Result<(), wavegraph_compiler::CompileError> {
use wavegraph_compiler::{Module, build::{Kernel::{Pure, Tick}, Placement}};

let module = Module::parse(
    "patch Voice
         node env Contour
         node pitch Pitch
         node osc Phase
         connect env.out pitch.level
         connect pitch.out osc.step
         outlet audio osc.out
     end",
)?;
let moving = module.plan_region("Voice", "audio", &[
    ("Contour", &[], Tick("envelope")),
    ("Pitch", &["level"], Pure("pitch")),
    ("Phase", &["step"], Tick("phase")),
])?;
let held = moving.specialize(&[("Contour", Pure("envelope"))])?;
assert!(moving.steps().all(|(_, _, p)| p == Placement::Tick));
assert!(held.steps().map(|(_, _, p)| p)
    .eq([Placement::Setup, Placement::Setup, Placement::Tick]));
# Ok(())
# }
# #[cfg(feature = "build")]
# example().unwrap();
```

While the contour moves, the level changes every frame. During sustain,
the source becomes constant, so its pitch and cutoff calculations move
out of the loop too. The phase accumulator remains stateful even with a
constant pitch. A control event ends the span before settings can change.
Rust supplies the purity declarations. WGL determines how far a constant
value propagates.

[hoover-wg]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/hoover.wg
[hoover-build]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-hoover/build/graph.rs

### Reuse a kernel with independent state

The [FM voice][fm-wg] runs three ADSRs. Renaming an envelope or moving
its declaration must preserve the attack and release of the same sound.
Give each one an explicit ID and bind that ID in Rust.

```text
node volume Adsr instance=Adsr.1
node brightness Adsr instance=Adsr.2
node pitch Adsr instance=Adsr.3
```

The [binding table][fm-build] maps `Adsr.2` to the Rust callable
`brightness`. The alias `brightness` in WGL is local to the patch.
Rewire its outlet to change which calculation uses its value.

For a repeated kind, `compile_region` requires a binding per ID with
the same input names in the same order. It consumes each binding once.
A single unnamed instance can still be bound by kind. All callables
come from Rust, so a WGL alias never becomes a Rust expression.

[fm-wg]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-fm/fm.wg
[fm-build]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-fm/build/graph.rs

### MIDI note routing

`compile_note_patch` compiles a single MIDI inlet and named message outlets.
An outlet without a filter forwards everything it receives. Chaining filters
intersects their key sets. Separate outlets can select the same key to layer
voices, in outlet declaration order. Routing selects destinations for the
original note. The host retains its frame, velocity and channel binding.

The 808 and 909 enable the compiler's `build` feature in their Cargo build
dependencies. Each calls `wavegraph_compiler::build::module_bindings` to
generate both `midi.rs` and `signals.rs` from one parse. The kit includes
`midi.rs` beside its `Voice` enum.
For example, the [909 patch][tr909-wg] accepts both 36 and 35 for the kick
and transmits 36. The firmware dispatches the strike with a static match.

See the [grammar design notes][grammar] for the rationale behind the syntax
and the PEG parser.

## Compile a patch in Rust

Add the compiler to your application with `cargo add wavegraph-compiler@0.3.0`.
The catalog below defines one object type with a single signal outlet.

```rust
use wavegraph_compiler::{NodeSpec, compile};

let source = "node source input\ngain half source.out 64\noutput left source.out\noutput right half.out";
let patch = compile(source, |kind| {
    (kind == "input").then_some(NodeSpec { inputs: &[], outputs: &["out"] })
})?;
assert_eq!(patch.nodes[0].alias, "source");
assert_eq!(patch.outputs, [0, 1]);
# Ok::<(), wavegraph_compiler::CompileError>(())
```

## Future work

The [compiler and VM design][design] follows a live 909 edit from WGL to
the FM-1. It explains how to tune portable bytecode for pi32v2, check a
precomputed execution plan, and establish what a JIT would have to prove.

[design]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-compiler/DESIGN.md

- **Verified compilation.** Have the Rust compiler emit a certificate mapping
  WGL nodes and cables to bytecode instructions and signal buses. A small,
  independent checker could validate each translation against the source
  patch. Keep the compiler in Rust and use Lean to prove that every
  translation the checker accepts preserves the patch's behavior.
- **Schedule coverage.** The [Lean VM model](https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-lean)
  proves that an accepted schedule calls each object at most once.
  A replacement can leave a voice disconnected. Prove that the compiler
  also covers every required node of the source graph, giving exactly
  one call per required instance per block.
- **Nominal types.** Extend [typed messages][lead] to
  controls such as `Seconds`, `Decibels`, and `MidiNote`. Require an explicit
  conversion from a MIDI note to a filter cutoff in hertz. Keep type checks
  in the compiler so the audio thread uses the underlying numbers.
- **Explicit execution budgets.** Let hosts supply per-object cost estimates
  for a given target and block size. The compiler could flag patches that
  exceed the FM-1's budget for rendering 128 frames. A deadline guarantee
  would require reliable worst-case bounds, especially for voices whose
  cost depends on which notes are ringing.

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[render]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/tests/render.rs
[lead]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/examples/subtractive/lead.wg
[synth]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-voices/subtractive.wg
[lead-rust]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/examples/subtractive/main.rs
[dispatch]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/examples/subtractive/dispatch.rs
[fm1-rack]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/assets/rack.rs
[tr808-wg]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-808/tr808.wg
[tr909-wg]: https://github.com/wavegraph-audio/wavegraph/blob/main/instruments/wavegraph-909/tr909.wg
[stereo]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/tests/fixtures/stereo.wg
[grammar]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-compiler/GRAMMAR.md
[crate-badge]: https://img.shields.io/crates/v/wavegraph-compiler?logo=rust
[crate]: https://crates.io/crates/wavegraph-compiler
[docs-badge]: https://docs.rs/wavegraph-compiler/badge.svg
[docs]: https://docs.rs/wavegraph-compiler/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-compiler.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-compiler.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-compiler/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-compiler/LICENSE-MIT
