#!/bin/sh
# Link an FM-1 binary or example from the selected Cargo project.
set -eu
: "${RUSTC:?set RUSTC to the patched rustc}"
: "${PI32V2_BIN:?set PI32V2_BIN to the patched LLVM bin directory}"
: "${PI32V2_TARGET:?set PI32V2_TARGET to the BSP pi32v2-none.json}"
export RUSTC_BOOTSTRAP=1
# The BSP linker wrapper strips Rust metadata from private copies of
# archives before LLD reads them. Follow the selected BSP for local builds.
target_dir=$(dirname "$PI32V2_TARGET")
export CARGO_TARGET_PI32V2_NONE_LINKER="${CARGO_TARGET_PI32V2_NONE_LINKER:-$target_dir/../scripts/pi32v2-ld.sh}"
# SRAM interrupt and worker code can call any XIP routine using call.xl.
checks=${PI32V2_RUSTFLAGS:--Dwarnings -Dlinker-messages -Cllvm-args=-verify-machineinstrs}
export RUSTFLAGS="$checks -C link-arg=-T${WAVEGRAPH_LINK_SCRIPT:-wavegraph-fm1.ld} -C link-arg=--wrap=_start -C llvm-args=-pi32v2-large-program=true ${WAVEGRAPH_TARGET_RUSTFLAGS:-}"
# Apply an application's inlining budget only to its final link. The core
# library, dependencies, and examples can keep their usual compiler settings.
command=build
if [ -n "${WAVEGRAPH_LTO_INLINEHINT_THRESHOLD:-}" ]; then
    command=rustc
    set -- "$@" -- "-Cllvm-args=-inlinehint-threshold=$WAVEGRAPH_LTO_INLINEHINT_THRESHOLD"
fi
exec cargo "$command" --locked --profile firmware --target "$PI32V2_TARGET" \
    -Zbuild-std=core,compiler_builtins \
    -Zbuild-std-features="${WAVEGRAPH_BUILD_STD_FEATURES:-compiler-builtins-mem}" \
    -Zjson-target-spec "$@"
