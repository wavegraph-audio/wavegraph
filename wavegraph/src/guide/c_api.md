Embed the host from C on Unix using a connected socketpair.

# Build and run

The `ffi` Cargo feature exports the functions declared in [`wavegraph.h`][header].
Build the shared library and run the [complete C example][example] from the workspace root.

```sh
cargo rustc --release --locked -p wavegraph --lib --no-default-features --features ffi --crate-type cdylib
cc -std=c11 -Iwavegraph/include wavegraph/examples/embed.c -Ltarget/release \
  -lwavegraph -Wl,-rpath,"$PWD/target/release" -o target/embed-c
target/embed-c
```

# Start a host

Create an `AF_UNIX`, `SOCK_STREAM` socketpair. For a UTF-8 patch already
in memory, pass its bytes and one endpoint to the host.

```c
WavegraphHost *host = NULL;
WavegraphStatus status = wavegraph_host_start_source(
    sockets[0], source_bytes, source_length, 122, false, &host);
close(sockets[0]);
```

The host duplicates the descriptor. The caller owns the original on every return
and can release the source buffer immediately. On success the graph is bound
and the peer can send length-prefixed MIDI or query it using the
[remote protocol][protocol]. The `ffi` build includes Remote v2 live loops.
The host keeps playing submitted loops when the peer disconnects and
discards any incomplete upload. Pass `true` for clocked headless output.

To reuse one patch, call `wavegraph_compile` once and pass its handle to
`wavegraph_host_start` with a new socketpair for each host. Free the patch
with `wavegraph_patch_free` after the last startup call. A null patch passed
to `wavegraph_host_start` selects the [factory rack](crate::RACK_3389).
On failure, `wavegraph_last_error()` returns a borrowed UTF-8 diagnostic for
the calling thread. Copy it before the next failed call or thread exit.

# Shut down

Call `wavegraph_host_shutdown(&host, timeout_ms)` even if the peer requested
shutdown or disconnected. The local call signals the engine directly and waits
for the DSP worker and runtime. Pass zero to poll. `WAVEGRAPH_TIMEOUT` leaves
the handle live for another call. On completion, including a terminal worker
error, the call joins the OS thread and clears the handle. Thread-local
cleanup during that final join can extend past the timeout.

The checked-in [header][header] gives the ownership rules for each function.
To regenerate it from the workspace root, run
`cbindgen --config wavegraph/cbindgen.toml wavegraph/src/ffi.rs --output wavegraph/include/wavegraph.h`
with cbindgen 0.29.4.

[protocol]: https://docs.rs/wavegraph-remote/latest/wavegraph_remote/protocol/
