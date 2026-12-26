# Compiling and running WaveGraph patches

While a 909 pattern plays, move the parallel distortion from the kick to
the snare. The kick should still duck the bass, the open hat should keep
ringing, and the next snare hit should pick up the drive. A bad edit
should leave the playing kit alone.

In the [909 patch](../instruments/wavegraph-909/tr909.wg), MIDI note 36
strikes the kick and note 38 strikes the snare. The [3389 rack](../wavegraph/patches/3389.wg)
sends the dry kick to the bass compressor's sidechain. Leave that cable
alone and change just the input to the parallel return.

```diff
-    connect kick.out drive.in
+    connect snare.out drive.in
```

**Today this edit requires a rebuild.** We propose letting the desktop
compiler search for an efficient execution plan and the FM-1 check it
before the player auditions the edit. The same portable program should
run in the interpreter and, eventually, through a just-in-time compiler
(JIT) on the device.

## What runs today

The [signal bytecode](../wavegraph-core/src/bytecode.rs) has three
instructions. `CALL` runs a native object for a block, `GAIN` scales a
bus, and `MIX` adds two buses. Object indices follow declaration order.
Each instruction appends its results in execution order. The host supplies
the objects and selects the output buses separately.

The [FM-1 rack](../wavegraph-fm1/assets/rack/graph.wg) already switches
between two programs. Both call the same nine objects. The [half-gain
route](../wavegraph-fm1/assets/rack/half.wg) adds two gains after the
master. The [rack test](../wavegraph-fm1/src/instrument.rs)
`changing_routes_preserves_the_sounding_oscillators_phase` checks that a
held note continues across the switch.

Inside those objects, the [909 build](../instruments/wavegraph-909/patch.rs)
generates direct Rust calls. The [303 build](../instruments/wavegraph-303/build/graph.rs)
fuses kernels into a sample loop. Swapping rack bytecode cannot change
either instrument's internal wiring. A host must explicitly expose a
replaceable graph and the kernels available to it.

## How the compiler and VM divide the work

1. **Share the signal schedule.** The [compiler IR](src/ir.rs) now records
   each native declaration, ordered operation, input value, output range,
   and selected tap. The [v1 encoder](src/ir/bytecode.rs) and
   [Rust fusion pass](src/build/fusion.rs) consume this schedule. An
   instrument can inspect setup and tick placement before emitting Rust.
2. **Reuse modules and unify bindings.** A [module](src/subpatch.rs)
   holds parsed definitions. Each expansion assigns the native state
   slots once for both signal calls and typed receivers. The
   [Hoover](../instruments/wavegraph-hoover/build/graph.rs) and
   [Super Saw](../instruments/wavegraph-supersaw/build/graph.rs) builds
   share one checked schedule across the variants of each region.
3. **Check the program independently.** The compiler counts the scheduled
   graph. The [VM](../wavegraph-vm/) checks the encoded operands and
   taps and computes its own counts. The two crates share the
   [resource report](../wavegraph-core/src/bytecode.rs) and wire format.
   Neither needs the other's implementation to process a program.

These steps keep the v1 wire format. Native code generation on the device
is a separate research project.

### What fits on the FM-1

The [rack build](../wavegraph-fm1/assets/rack.rs) checks the instruction,
port, and bus counts against the [device limits](../wavegraph-fm1/src/instrument/budget.rs).
The device loads the bytes and taps without trusting the build's counts.
At 128 frames per block, each mono bus stores 128 four-byte Q23 words,
or 512 bytes. The two gain operations each append one bus.

| Route | Calls | Instructions | Buses | Taps | Sample bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Full | 9 | 9 | 21 | 2 | 10,752 |
| Half | 9 | 11 | 23 | 2 | 11,776 |

The two programs share one buffer pool sized for the larger route.
Reusing the same storage for two different values *within* a block would
require the host to declare which intermediate signals it observes.
The scope, for example, can read a bus after its last use by the graph.

Equal counts would miss a stereo swap. The [reference test](../wavegraph-fm1/tests/reference.rs)
walks the IR directly and compares every bus, ordered output tap, emitted
event, and final processor state with the VM across a full, half, full
sequence. Stateful test processors make a skipped call or a different
port order visible. Separate gain and mix calculations check clipping
and the rounding of negative fractions. These are executable examples.
A general equivalence proof remains open.

### Specialize a control span

In Super Saw, velocity can stop moving while the filter continues to
sweep. After the first frame, the host knows which controls will remain
fixed for the rest of the span. It selects a loop generated at build time.

| Super Saw loop | Filter sweep | Velocity | Amplitude | Gain |
| --- | --- | --- | --- | --- |
| Moving | Tick | Tick | Tick | Tick |
| Held filter and velocity | Setup | Setup | Tick | Tick |
| Sweep only | Tick | Setup | Setup | Setup |

Gain multiplies velocity by amplitude. It can move out of the loop only
when both inputs are fixed. Each input precedes its consumer in the
schedule, so a single forward pass propagates a change through the graph.
`FusionPlan::specialize` shares the checked operations and recomputes
placement for each variant. The host supplies the purity assumptions
and must end a span when they cease to hold. No variant selector or
purity promise is encoded in v1.

## Give WGL one meaning before choosing a backend

Resolve names and expand subpatches into a typed intermediate representation
(IR). Keep stable instance IDs, source locations, typed ports, and the order
of message delivery. Rust defines the native types. Check that a control in
`Hz` reaches a compatible receiver before erasing units. Across builds, use
versioned port descriptions derived from those declarations. Rust's
`TypeId` stays inside the build process.

Generalize the rack test's reference evaluator to arbitrary blocks. Given
input samples, ordered events, a frame count, and initial instance state,
it should return the observable samples, emitted events, and next state.
Preserve sender order at the same frame. A 303 slide can turn on,
change notes, and turn off at one offset.
Two schedules that sound identical for one block can still leave different
oscillator phases for the next.

Specialize what the host knows at compile time. Keep live controls as inputs.
A span ends when a relevant control changes. A pure calculation with fixed
inputs can run once per span. A filter with fixed coefficients still has to
advance its memory every sample.

Lower the typed graph to the existing signal schedule. Only callers
supplying an already encoded program need the bytecode import path.
Give a future JIT the same scheduling rules.

### Preserve the clocks

Describe when each region runs and what state it advances. A block can
contain spans, a span can contain sample ticks, and a kernel can own a
different internal rate. In the [303](../instruments/wavegraph-303/tb303.wg),
cutoff updates every fourth frame while the ladder takes two steps per
frame. Splitting a block at a note must preserve the cutoff clock's phase.

Fuse compatible ticks only when the result preserves those clocks, data
dependencies, and observable event order. Two whole-block calls can emit
events in a different order from two calls interleaved sample by sample.
Keep a block boundary wherever the compiler cannot justify the change.

## Separate the program from the execution plan

Keep v1 block instructions and their meaning. A portable module would
package code with its required native objects, port signatures, instance
bindings, message routes, and exports. Version any new semantics, such as
sample-level entry points, explicitly. A loader must reject a required
feature it does not understand.

An optional **execution plan** proposes how to run that program. The
compiler can search for a good schedule, compute last uses, allocate
temporary slots, and propose loop fusion. The VM checks the proposal
against the program and the actual host bindings. Without a plan, the
reference execution remains defined. The device can decline the patch
if it cannot afford that execution.

Consider the clean and driven taps in the 303. Both need the same sample
from the muffler. Two temporary slots suffice for the intermediate values.

| Operation | Reads | Writes | What must survive |
| --- | --- | --- | --- |
| VoiceFrame | Current voice sample | `t0` | The voice sample until the muffler reads it |
| Muffler | `t0` | `t0` | The clean sample until both consumers read it |
| Overdrive | `t0` | `t1` | The clean sample in `t0` |
| Outputs | `t0`, `t1` | Output taps | Both samples until the taps read them |

The muffler can reuse `t0` if it reads the old value before overwriting it.
The overdrive must leave `t0` intact for the clean tap. The checker derives
these lifetimes from the program. The interpreter can back slots with
scratch storage. A JIT can assign registers or spill to memory under the
chosen kernel's rules.

Block buffers have another constraint. The current render API exposes every
bus to the caller. The FM-1 reads buses for the scope, tape recorder, and
USB capture after rendering. An API that reuses storage must declare which
buses the host observes and keep them live through their final reads.

## Tune for pi32v2 and keep the bytecode portable

Give the compiler a tuning profile, for example `--tune=pi32v2` (proposed).
It can prefer a schedule with fewer live values or put independent stereo
operations together so a backend can recognize a pair. The same bytecode
must run on any compatible VM with the required imports and resources.
An older backend can miss every optimization and still give the same answer.

Share a library of idioms between the compiler and the JIT. Each rule
describes a portable pattern, the conditions for replacing it, the native
implementation, its cost, and a proof obligation. The compiler makes
profitable patterns easy to recognize. At load time the JIT selects a
replacement only when its conditions hold. Cranelift's [ISLE] is a precedent
for generating Rust pattern matchers from typed rules.

For example, the FM-1 half-gain route uses these two instructions in WGL.

```text
gain leftTrim master.left 64
gain rightTrim master.right 64
```

For a signed Q23 count `x`, [gain](../wavegraph-vm/src/bytecode/arithmetic.rs)
rounds down and limits the result to the 32-bit bus. Halving cannot exceed that range,
so the result is `floor(x * 64 / 128) = floor(x / 2)`. An arithmetic right
shift by one gives exactly that result. In particular, `-1` stays `-1`
while `1` becomes `0`. The rule requires that sample format and rounding
mode. Moving the gain through a mix can change where rounding occurs.

### Split the work with LLVM

Try [Xu and Kjolstad's copy-and-patch algorithm][copy-and-patch]
(sections 3 and 4). At firmware build time, use LLVM to compile reusable
machine-code templates for individual kernels. Record their operands,
clobbered registers and flags, state access, and permitted relocation
sites. Measure the flash cost of carrying variants.

The proposed `wavegraph-jit` on the FM-1 would select firmware templates,
assign physical locations, and patch approved fields off the audio thread.
The remote supplies no native code, addresses, or relocation sites. Check
the final bytes, including branches and hazards across template boundaries.
Hardware errata can rule out a sequence that is correct in an ideal ISA
model. Fall back to the interpreter if it meets the device's limits.
Otherwise reject the edit.

## From local replacement to remote edits

The [bounded interpreter](../wavegraph-vm/src/bytecode.rs) checks every
referenced object's signal arity against the native table. At a block
boundary, `Patch::replace` installs the instructions and taps together
only if the objects and buffer budget match. The optional
[commit protocol](../wavegraph-vm/src/control.rs) reports the first frame
accepted by the output. The host still chooses the objects and the DSP
backend, including the arithmetic supplied by `wavegraph-dsp`.

An immutable **module** can serve four 303s. Each **instance** owns its
oscillator phase, envelopes, and filter history. An **execution context**
supplies the current frames, events, and bounded scratch space. Loading,
verification, and linking must finish before the renderer sees an edit.

Extend [remote v2](../wavegraph-remote/README.md) with candidate edits,
following the [NETCONF confirmed commit] model. Start with rewiring the
existing objects of one 909.

1. **Stage.** Address the instance by session, revision, and assignment
   generation. Upload portable code and an optional plan into bounded
   storage. The playing kit keeps its own bytes.
2. **Validate and link.** Check versions, imports, types, bus definitions,
   plan, and resource limits against the device's catalog. Return the
   failing operation and port so the client can point to the WGL cable.
   Reject an incompatible state layout.
3. **Audition.** Recheck the target at a block boundary. Switch the
   schedule and output bindings together, retaining compatible state.
   Report the revision and first frame when the output accepts a block
   using the new schedule. A rejected edit leaves the running kit untouched.
4. **Confirm or revert.** Keep the old schedule available until confirmation.
   On timeout or explicit rollback, restore its routing at a block boundary.
   Time has advanced. A ringing hat keeps its current playback position.

## What we have to prove

The [portable VM model](../wavegraph-lean/) proves that its verifier
accepts only schedules with valid bus accesses and unique calls. Given
total processors that fill their declared outputs, each accepted schedule
can render a block. The Rust VM and Lean model run the same conformance
cases. A proof connecting the two implementations remains open.

The [translation proof](../wavegraph-lean/WaveGraph/Translation.lean)
starts with the resolved signal graph. Each cable names an outlet by
declaration and port. A successful translation preserves the resulting
blocks, ordered events, and processor state. CI checks both compiled FM-1
images, including tap order, against those graphs. Extending the check
back through WGL expansion and catalog resolution remains open.

| Check | Claim for every accepted result |
| --- | --- |
| Graph to program | The same inputs and initial state produce the same outputs, events, and next state. |
| Program to plan | The plan preserves those results within the storage bounds. Each required stateful operation runs exactly once per prescribed tick. |
| Plan to native code | Execution terminates, stays within its permitted memory and control flow, and implements the plan, including its observable state transitions. |

The [headroom proof](../wavegraph-lean/WaveGraph/Headroom.lean) establishes
the gain rule and permits either grouping of three PCM inputs. Wider
operands can reach the bus rails, and distributing a gain can round twice.
The [rack proof](../wavegraph-lean/WaveGraph/FM1.lean)
preserves the processor calls, emitted events, and next state when switching
between full and half gain. A swapped tap or stale effect binding can pass
the verifier and still fail the graph check.

**JIT soundness is a prerequisite for native deployment.** Model the
required pi32v2 subset separately, starting from the [instruction table
and hardware results][pi32v2]. Investigate [NoCompiler] for checking
equivalence and [LNSym] for its approach to testing an ISA model against
silicon. Establish how the deployed checker enforces the proved rules.
A Lean theorem about a reference checker alone leaves that step open.
Seek independent review of the proofs, hardware assumptions, and how
both cores see newly written code before executing it on the FM-1.

## Future work

**Adaptive optimization.** Four simultaneous 303s can stress the audio
worker differently from the default rack. Use measured worker time,
active voices, and overruns to identify a graph worth recompiling.
Prepare a different verified plan off the audio thread and audition it
through the same commit path. Revert if it misses deadlines or saves
too little time to justify the switch. Budget RAM for both plans and
limit retries so a busy rack cannot trigger continuous recompilation.

At 44,100 frames per second, 128 frames give the whole audio path about
2.90 ms. Compare plans under the same notes, automation, and effects.
Measurements can guide the choice. A deadline guarantee would also need
worst-case bounds for each kernel and the rest of the audio path.

[ISLE]: https://www.cfallin.org/blog/2023/01-20/cranelift-isle/
[copy-and-patch]: https://doi.org/10.1145/3485513
[NETCONF confirmed commit]: https://www.rfc-editor.org/rfc/rfc6241.html#section-8.4
[pi32v2]: https://github.com/jvitkauskas/pi32v2-isa
[NoCompiler]: https://github.com/nocompiler-dev/NoCompiler
[LNSym]: https://github.com/leanprover/LNSym
