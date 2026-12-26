# Embedding wavegraph-dsp from C

[`wavegraph-dsp`][dsp] provides an allocation-free C interface to the
[`wavegraph-vm` interpreter](../wavegraph-vm/).
A C or C++ application supplies processors, controls the audio callback, and
renders compiled bytecode into its own planar `float` buffers. Block lengths
can change from call to call. No Rust allocator, worker thread, audio device,
or event loop is required by the interpreter or wrapper.

Enable the `ffi` feature to compile the C ABI. Without it the crate forbids
unsafe code entirely; with it, only the `ffi` module has an exemption from
the crate-wide unsafe-code lint. The C ABI is `no_std` and does not use
`alloc`. An independent `std` feature links the standard Rust runtime when
building a standalone host library. Both builds use the same C API.

## Build and run the C example

From the workspace root, build a host static library:

```sh
cargo rustc -p wavegraph-dsp --lib --release --features ffi,std --locked \
  --crate-type staticlib
```

On Linux, compile and run the complete [C example](examples/render.c):

```sh
cc -std=c11 -Wall -Wextra -Werror -pedantic \
  -I wavegraph-dsp/include wavegraph-dsp/examples/render.c \
  target/release/libwavegraph_dsp.a -ldl -lpthread -lm -lrt -lutil \
  -o target/wavegraph-c-example
./target/wavegraph-c-example
```

### Follow one sample through the example

The oscillator starts at phase `-1` and advances by `0.25` per frame, even
while its level is zero. The event at frame 1 sets the level to `0.5` just
before the oscillator writes that sample. The gain instruction measures
level in units of `1 / 128`, so its operand `64` makes a half-strength copy.
The mixer adds it to the original.

For each bus `b`, look up frame `t` at `samples[b * frames + t]`. In the
first block, `frames = 3`.

| Bus | Operation | Sample at frame 1 | Index in `samples` |
| --- | --- | ---: | ---: |
| 0 | Oscillator, `-0.75 * 0.5` | -0.375 | 1 |
| 1 | Gain, `-0.375 * 64 / 128` | -0.1875 | 4 |
| 2 | Mix, `-0.375 + (-0.1875)` | -0.5625 | 7 |

The example prints bus 2. Its first sample lives at `2 * frames`, so its
starting index moves from 6 to 10 when the block length changes from three
to five. The oscillator keeps its phase and level in `user`. The second
block starts at phase `-0.25`, so bus 2 starts at `-0.1875` without a new
event. You can render inside an audio callback. Keep initialization and
printing outside it.

### Other linking options

For a shared library, use `--crate-type cdylib` instead. Rust produces the
target's normal shared-library format. For static linking on another target,
ask rustc which native libraries its runtime needs:

```sh
cargo rustc -p wavegraph-dsp --lib --release --features ffi,std --locked \
  --crate-type staticlib -- --print=native-static-libs
```

The supplied [header](include/wavegraph_dsp.h) supports C11 and C++11. Use the
header shipped with the library and check `wg_dsp_abi_version()` against
`WG_DSP_ABI_VERSION`. Size and alignment queries must come from the loaded
library, not hard-coded values from another target or build.

## API and ownership

| Operation | Purpose |
| --- | --- |
| `wg_dsp_abi_version()` | Report the C ABI revision |
| `wg_dsp_program_size()` / `wg_dsp_program_align()` | Describe caller-owned storage |
| `wg_dsp_program_init(...)` | Decode and validate immutable bytecode in that storage |
| `wg_dsp_program_buses(...)` | Report the number of required mono planes |
| `wg_dsp_render_f32(...)` | Validate a render request and execute one block |
| `wg_dsp_program_deinit(...)` | End the bytecode borrow without freeing caller storage |

Allocate aligned storage once, initialize a program, render repeatedly, then
deinitialize it before reclaiming the storage or bytecode. C11 `aligned_alloc`
works for program storage on platforms that provide it; another allocator or
sufficiently sized, aligned static storage works too. The library never frees
the application's memory. Do not copy a live handle.

The bytecode remains borrowed: keep it alive and unchanged until deinit. The
program stores decoded instructions, copied port layouts, and event scratch
in caller-owned memory. It does not own processor state. Processor descriptors,
port arrays, event arrays, payloads and audio buffers need only remain valid
for the render call that uses them. Scratch retains raw pointer values between
calls but never dereferences them after a call has returned.

To change routing, prepare a second program outside the audio callback, then
select its handle at a block boundary. Reusing the same processor table retains
instrument state. Keep the old program and its bytecode alive until no render
can still be using them. This API does not impose a particular thread handoff.

### Signals and processors

`WgDspRender.samples` is one contiguous allocation in **planar** order. For
`frames = 128`, bus zero occupies samples 0 through 127, bus one occupies 128
through 255, and so on. Supply at least `program_buses * frames` samples. Extra
samples are ignored. All samples in the required region must already be
initialized, for example with a zero-initialized array or `calloc`.

Each `WgDspProcessor` provides an opaque `user` pointer, a callback, and arrays
of `WG_DSP_MESSAGE` or `WG_DSP_SIGNAL` port tags. The interpreter validates these
layouts against the graph before calling any processor. Callbacks see a
`WgDspContext` with a read-only plane per signal inlet and a writable plane per
signal outlet. Message ports do not consume planes. A callback must completely
overwrite every output plane and leave its inputs unchanged.

During rendering, [gain and mix][kernels] preserve float headroom.
For example, doubling 0.75 sends 1.5 to a callback or a later gain.
After the last reader, the interpreter clips gain and mix planes to
`[-1, 1]`. Native planes retain the values their callbacks wrote.
The application chooses output buses and performs any required device
conversion or stereo interleaving.

### Events

`WgDspRender.events[i]` contains events for processor `i`. Omitted trailing
lists are empty. Events must be ordered by frame, with equal-frame events
delivered in their input order. A nonempty block accepts offsets less than
`frames`. A zero-frame call accepts only offset zero. The processor applies
each message immediately before the specified frame. WaveGraph passes the
borrowed `const void *` payload to the processor without dereferencing it.

A callback can emit events through `context->emit`. The wrapper checks the
frame, message outlet, and accepted-event ordering, then synchronously calls
the optional host sink with the object index and original frame offset. Return
one to accept an event or zero to reject it. A rejected event does not turn the
whole render into an error. With no sink, emission returns zero. The host owns
message routing and any queue needed to retain emitted messages.

The callback context, signal pointers and emitter context expire when the
callback returns. The host sink must copy an emitted event it retains and
arrange the payload's lifetime. Calls to one emitter context must not overlap
or recurse; in particular, its sink cannot call the same emitter again.

### Errors and concurrency

All render metadata is validated before a processor or sink runs or any sample
is written. Invalid input leaves audio buffers and processor state unchanged;
internal scratch is disposable. Status codes distinguish bytecode, capacity,
buffer, port, event and pointer-metadata errors. `(NULL, 0)` is accepted for
empty arrays. An empty bytecode stream still fails version validation.

The wrapper checks nullness, alignment, and lengths before borrowing nonempty
arrays. It validates each port tag before converting it to a Rust port.
These checks cannot establish that a non-null pointer refers to live storage.
Callers must obey the validity, initialization, and non-aliasing requirements
documented in the generated header. Output parameters
such as the program handle and bus count can be uninitialized C locals.

Serialize all use of a program handle, including queries and deinitialization.
Neither another thread nor a callback may reenter that handle. Samples must be
disjoint from bytecode, metadata, handle storage and processor/sink state.
Independent handles and independent processor state can render concurrently.

Callbacks must return normally: no C++ exception, `longjmp`, or Rust unwind may
cross this boundary. Recoverable input failures return status codes. An
unexpected Rust panic follows the linked runtime's panic policy; with the host
runtime it aborts at the non-unwinding C boundary. This API does not catch
panics and continue using partially processed state.

## Capacity and embedded use

The first ABI supports `f32` samples and the following fixed capacities:

| Resource | Maximum |
| --- | ---: |
| Instructions | 256 |
| Processors | 256 |
| Mono buses | 256 |
| Total inlets per processor | 8 |
| Total outlets per processor | 8 |
| Input events per render, across all processors | 256 |

These bounds affect the C wrapper only. They do not change the Rust
interpreter's const-generic capacities. Control-only programs and zero-frame
rendering are supported. Sample count is checked with overflow-safe arithmetic.
The host must also bound callback work, emitted events, and the frame count
to meet its deadline.

Large processor/event arrays live in caller-owned program storage. Rendering
still uses temporary reference tables of approximately 10 KiB on a 64-bit
target or 5 KiB on a 32-bit target, plus interpreter and callback stack frames.
Initialization also needs temporary decoding storage. Budget the target stack
explicitly; allocation-free does not mean suitable for a tiny interrupt stack.
The existing Rust API remains the more flexible option for a small firmware's
specialized capacities and sample formats.

The default artifact is an `rlib`, so it does not install a panic handler into
an embedded application. A Rust firmware can link it without `std` and provide
its own final runtime. A C firmware that needs a standalone `no_std` static
library supplies a small target-specific final Rust crate with a panic handler
and abort policy, then links that crate as a `staticlib`. The `std` feature is
only the convenience runtime for supported host platforms.

This interface exposes the graph interpreter and C-supplied processors. An
instrument-specific Rust adapter can expose WaveGraph instruments separately.
The higher-level Tokio `wavegraph` host, transport ownership, and raw file
descriptors belong to a host embedding API.

## Generated header and tool choice

The checked-in header is generated directly from `src/ffi.rs` with
[`cbindgen` 0.29.4][cbindgen]. Normal builds and C consumers do not need the
generator. Parsing the FFI module directly avoids traversing the interpreter
and keeps the header independent of Cargo feature selection. Regenerate after
changing the ABI:

```sh
cargo install cbindgen --version 0.29.4 --locked
cbindgen --config wavegraph-dsp/cbindgen.toml \
  wavegraph-dsp/src/ffi.rs --output wavegraph-dsp/include/wavegraph_dsp.h
```

CI verifies the generated header, compiles real C consumers, exercises both
static and shared linking, and checks both the default and FFI-enabled `no_std`
builds on Thumb.

`cbindgen` generates declarations for an existing C ABI; it does not choose
ownership or translate arbitrary Rust traits and generics into C. Keeping the
small wrapper explicit makes buffer and callback contracts reviewable without
introducing a target-side dependency. Its source parser also works without
macro expansion for this interface.

[`safer-ffi`][safer-ffi] is the closest alternative when generated wrappers are
desired: it provides `ffi_export`, C-compatible types and header generation,
including a `no_std` configuration. It still needs a deliberate ownership
contract, and its automatic validity checks are not a replacement for this
API's recoverable validation. [`Diplomat`][diplomat] adds bridge and language
binding generation, which is more useful when several language SDKs are
required. [`cargo-c`][cargo-c] can later add installation and `pkg-config`
packaging around this API and its `cbindgen` configuration.

## License

Licensed under either [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT License](LICENSE-MIT), at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work shall be dual licensed as above, without additional
terms or conditions.

[dsp]: https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-dsp
[kernels]: https://docs.rs/wavegraph-dsp/latest/wavegraph_dsp/dsp/
[cbindgen]: https://github.com/mozilla/cbindgen/blob/main/docs.md
[safer-ffi]: https://docs.rs/safer-ffi/latest/safer_ffi/
[diplomat]: https://rust-diplomat.github.io/diplomat/basics
[cargo-c]: https://github.com/lu-zero/cargo-c
