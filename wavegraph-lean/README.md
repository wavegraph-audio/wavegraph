# wavegraph-lean

[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

The [FM-1 rack](../wavegraph-fm1/assets/rack/graph.wg) has two ways to
play a held note. Both run nine native processors, ending with the left
and right master signals on buses 19 and 20. The
[half-gain route](../wavegraph-fm1/assets/rack/half.wg) appends two
instructions and selects buses 21 and 22 instead.

| Instruction | Reads | Writes | Native calls so far |
| --- | --- | --- | ---: |
| Master CALL | Eight earlier buses | 19, 20 | 9 |
| GAIN 64 | 19 | 21 | 9 |
| GAIN 64 | 20 | 22 | 9 |

The routes can switch between blocks while a note is held. Both must
advance the same processors and deliver the same events. Only the level
of the selected stereo pair should change.

## What the proofs establish

[Bytecode.lean](WaveGraph/Bytecode.lean) decodes the
[v1 wire format](../wavegraph-core/src/bytecode.rs) and checks the schedule
and taps. Before each instruction, let B count the buses produced so far.
Its inputs must be below B. If it writes N results, they occupy the range
`[B, B + N)`, and B + N becomes the next boundary.

* [`verify_sound`](WaveGraph/Verifier.lean) proves this rule at every
  instruction in every accepted program. The final count fits 256 buses
  and covers all taps. The reported object and port tables cover every
  call. No object ID occurs twice. Calling just object 7 requires eight
  slots, so a disconnected object can keep its slot without running.
* [`render_total`](WaveGraph/Render.lean) uses those bounds to prove that
  every input lookup succeeds, execution finishes with exactly the reported
  number of buses, and every tap can be read. Each step must return and
  fill its declared outputs. Blocks and processor state are arbitrary.
  [`run_total`](WaveGraph/Render.lean) also proves that executing a suffix
  preserves the entire prefix of stored signals.
* [`Q23.wideGain64`](WaveGraph/Headroom.lean) proves that GAIN 64 on
  any signed 32-bit bus count `x` gives floor(x / 2), exactly a one-bit
  arithmetic right shift. In particular, -1 stays -1 and 1 becomes 0.

### From cables to a stereo block

Start after expansion, catalog lookup, and native slot assignment.
[Graph.lean](WaveGraph/Graph.lean) names a signal by declaration and
outlet. Inserts is declaration 7, but its first four outputs feed the
mixer at declaration 4. The earliest ready declaration runs first.
`perm_order` and `ready_order` prove that a successful plan visits each
declaration once and visits its producers first, even for a sink.

The [source interpreter](WaveGraph/Translation.lean) looks up blocks by
those names. The compiler allocates a bus per outlet in execution order,
so the first insert output becomes bus 8. Pairing the allocated names
with the current bus table recovers the source environment after each
instruction. Both interpreters pass signed 24-bit samples to native
processors and widen their outputs without changing scale. `simulate`
proves that this relation survives a step and the final projection of
the selected taps to PCM. [Encoder.lean](WaveGraph/Encoder.lean)
proves both v1 round trips, including the 255-input CALL limit.

`Graph.translation_correct` proves that whenever `Graph.validates` accepts
a graph, byte stream, and tap table, both executions finish with identical
ordered blocks, processor state, and call and event traces. The validator
requires this compiler's exact translation. An alternative schedule
could sound identical and still fail the check.

[Rack.full_half](WaveGraph/Equivalence.lean) proves that appending two
half gains to an accepted stereo prefix with two spare buses shifts the
two **wide** signals and preserves every earlier block. In general,
halving an already clipped tap would lose the peak.
[FM1.routes](WaveGraph/FM1.lean) proves the shift law even for the observed
PCM outputs because the FM-1 master is a native CALL whose outputs already
fit I24. Both routes reach the same next state and trace, so the argument
applies again at the next boundary. An instantaneous level change can
still produce a discontinuity.

### Internal headroom and PCM outputs

A Q23 count `x` represents amplitude `x / 2^23`.
[Headroom.lean](WaveGraph/Headroom.lean) keeps the same scale in a
signed 32-bit bus, leaving eight extra bits above the 24-bit PCM rails.
MIX adds counts. GAIN multiplies by the
unsigned level byte, then shifts right by seven bits. `wideProduct_exact`
proves the product fits in 64 bits even at a bus rail. Each operation
saturates at the 32-bit limits, so repeated doubling can still exhaust
the headroom.

At three quarters of full scale, `x = 6291456`. A tap on `x + x` sees
8388607, but another arithmetic reader still sees 12582912. Subtracting
`x` or halving this sum recovers 6291456 exactly. `wideMix_assoc` proves
that either grouping of three valid PCM inputs gives their sum clipped
once at the output. `wideGain64_double` proves exact recovery after
doubling and halving every PCM input, including both rails.

The [standalone I24 kernels](../wavegraph-dsp/src/dsp.rs) return PCM
directly. `pcm_wideMix` and `pcm_wideGain` prove that observing a single
bytecode operation on PCM inputs agrees with those kernels. Chaining
clipped kernels can change the result. Clipping `x + x` before subtracting
`x` leaves only 2097151, as `mix_not_associative` illustrates.

[Q23.lean](WaveGraph/Q23.lean) proves that the integer PCM constructor
clips to the rails and preserves every valid count. Two operations can
construct a sample directly because their results stay within the rails.
For a fader from 0 to 128, the signed product fits in 31 bits and
shifting by seven gives exactly the standalone gain result.
For [PCM16 interpolation](WaveGraph/Interpolation.lean),
rounding the displacement toward zero keeps the result between the
two endpoints after scaling each by 256.

Even in range, half gain need not distribute over MIX. Halving two odd
counts separately loses one count. `gain64_mix_iff` proves the exact
condition for equality of the standalone kernels. An in-range sum needs
at least one even input. The only other case is a sum of 8388608 with
both inputs odd, where clipping first and rounding twice give the same
result.

### Live edits

[Routing.lean](WaveGraph/Routing.lean) proves that every nonempty batch
is either kept intact or returned intact to the host. Routing preserves
all inputs a CALL reads. [`delivery_order`](WaveGraph/Equivalence.lean)
connects those inputs to the actual trace of the model's run. Retirements
follow the old call order, once per removed processor. A rejected edit
retains the old schedule and therefore retires nobody.

These theorems assume total native processors producing valid Q23 blocks
and a common event source. The Rust VM still checks bindings, capacities,
and event validity. The proofs exclude floating-point arithmetic, WGL
parsing, native DSP internals, host reset policy, and real-time deadlines.

## Check locally

From this directory, use the [pinned Lean toolchain](lean-toolchain).
The model imports only Lean's bundled `Init`. Cargo builds and firmware
images have no Lean dependency.

```sh
lake build
LEAN_NUM_THREADS=1 lake env leanchecker WaveGraph
LEAN_ABORT_ON_PANIC=1 lake env leanexport WaveGraph -- \
  WaveGraph.verify_sound WaveGraph.render_total \
  WaveGraph.encode_iff WaveGraph.decode_encode WaveGraph.encode_decode \
  WaveGraph.Graph.ready_order WaveGraph.Graph.translation_correct \
  WaveGraph.Q23.pcm_valid WaveGraph.Q23.pcm_of_valid WaveGraph.Q23.gain64 \
  WaveGraph.Q23.attenuate_valid WaveGraph.Q23.attenuate_eq_gain \
  WaveGraph.Q23.interpolate_numerator WaveGraph.Q23.interpolate_valid \
  WaveGraph.Q23.sum_eq_saturating WaveGraph.Q23.mix_low WaveGraph.Q23.mix_in_range WaveGraph.Q23.mix_high \
  WaveGraph.Q23.mix_not_associative WaveGraph.Q23.gain64_mix_iff \
  WaveGraph.Q23.wideProduct_exact WaveGraph.Q23.wideGain_eq WaveGraph.Q23.wideGain64 \
  WaveGraph.Q23.wideMix_exact WaveGraph.Q23.pcm_wideMix WaveGraph.Q23.pcm_wideGain \
  WaveGraph.Q23.wideMix_assoc WaveGraph.Q23.wideMix_cancel WaveGraph.Q23.wideGain64_double \
  WaveGraph.Rack.run_gain WaveGraph.Rack.run_mix WaveGraph.Rack.full_half WaveGraph.Rack.run_routed \
  WaveGraph.Rack.partition_events WaveGraph.Rack.delivery_order WaveGraph.Rack.retired_self \
  WaveGraph.Rack.routeEvents_active WaveGraph.Rack.routeEvents_inactive \
  WaveGraph.Rack.mem_retired WaveGraph.Rack.retired_nodup \
  WaveGraph.FM1.routes \
  > .lake/proofs.ndjson
lake env nanoda_bin nanoda.json < .lake/proofs.ndjson
```

The build treats warnings as errors. Lean replays the modules, then
Nanoda independently checks the named theorems and their transitive
dependencies with an [allowlist](nanoda.json) of standard Lean axioms.

## Compare with Rust

The [host test](../wavegraph-fm1/tests/reference/wire.rs) uses the actual
compiled rack bytes and output tables. It checks both programs, every
proper truncation, and every single-byte change to the code or taps.
An edit can produce another legal graph. Compare acceptance and all
seven resource counts on success. Additional cases exercise sparse IDs,
repeated taps, the last addressable bus, zero-output calls, PCM clipping,
interpolation, signed gains, and both orders of half gain and mix. The
two unchanged images must also match the independently specified rack
graphs. Swapping their taps can leave all seven counts intact.

Each pair of mixer inputs also drives a bytecode program with a shared
sum. One branch copies it through a native PCM relay before halving.
Another halves it directly. A third amplifies it by 255/128 before a
quarter gain. Lean decodes the program and compares all four taps,
including the sum itself, with the Rust render.

The [edit test](../wavegraph-vm/tests/edits.rs) calls `replace_with`,
`route_events`, and `render` through plain `bind`. Three independent
bits per slot select membership in the old program, the candidate, and
the pending event table. Three slots give 2^9 = 512 cases. Two sparse
tables reach slot 255 or omit trailing batches. Three more candidates
fail on buffers, a missing object, or a port mismatch.

Lean decodes both schedules and predicts the replacement result using
the test processors' port layout. It checks retired IDs in old call
order, returned and retained batches in slot order, and messages recorded
inside each processor in the selected schedule's call order. A failed
replacement must still deliver the old program's events.

```sh
WAVEGRAPH_LEAN_CASES="$PWD/.lake/cases.txt" cargo test --locked -p wavegraph-fm1 --test reference
WAVEGRAPH_LEAN_EDITS="$PWD/.lake/edits.txt" cargo test --locked -p wavegraph-vm --test edits
cat .lake/cases.txt .lake/edits.txt | lake env lean -DwarningAsError=true --run Conformance.lean
```

These comparisons detect disagreement on the selected inputs. Proving
that the Rust implementation follows the model on every input remains open.

## License

See the [repository license](../LICENSE) for WaveGraph's Apache-2.0
and MIT licensing terms.

[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-lean.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-lean.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
