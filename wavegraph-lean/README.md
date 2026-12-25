# wavegraph-lean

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

These examples raise two questions. Can the VM read a signal before it
exists? Can a backend replace either gain with a single right shift?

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
* [`Q23.gain64`](WaveGraph/Q23.lean) proves the shift rule for every
  signed 24-bit sample stored in an `Int32`. Even the largest gain byte
  gives a product of magnitude at most 2^23 x 255, below 2^31. The
  [software backend](../wavegraph-dsp/src/dsp.rs) shifts the product
  right by seven bits, then clips. At level 64 the result is floor(x / 2),
  which already fits Q23. In particular, -1 stays -1 and 1 becomes 0.

The theorems concern the Lean definitions. The Rust VM still checks actual
bindings, capacities, and events. The model gives no time bound for a
processor. A legal schedule can swap stereo channels, so preserving a
specific graph's routing, event order, and state requires a separate proof.

## Check locally

From this directory, use the [pinned Lean toolchain](lean-toolchain).
The model imports only Lean's bundled `Init`. Cargo builds and firmware
images have no Lean dependency.

```sh
lake build
LEAN_NUM_THREADS=1 lake env leanchecker WaveGraph
LEAN_ABORT_ON_PANIC=1 lake env leanexport WaveGraph -- \
  WaveGraph.verify_sound WaveGraph.render_total WaveGraph.Q23.gain64 \
  > .lake/proofs.ndjson
lake env nanoda_bin nanoda.json < .lake/proofs.ndjson
```

The build treats warnings as errors. Lean replays the modules, then
Nanoda independently checks the three named theorems and their transitive
dependencies with an [allowlist](nanoda.json) of standard Lean axioms.

## Compare with Rust

The [host test](../wavegraph-fm1/tests/reference/wire.rs) uses the actual
compiled rack bytes and output tables. It checks both programs, every
proper truncation, and every single-byte change to the code or taps.
An edit can produce another legal graph. Compare acceptance and all
seven resource counts on success. Additional cases exercise sparse IDs,
repeated taps, the last addressable bus, zero-output calls, and signed gain.

```sh
WAVEGRAPH_LEAN_CASES="$PWD/.lake/cases.txt" cargo test --locked -p wavegraph-fm1 --test reference
lake env lean -DwarningAsError=true --run Conformance.lean < .lake/cases.txt
```

These comparisons detect disagreement on the selected inputs. Proving
that the Rust implementation follows the model on every input remains open.
