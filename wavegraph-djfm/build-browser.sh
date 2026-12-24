#!/bin/sh
# USB0 is a read-only storage host. The Mix Ultra uses BLE.
set -eu
# Keep the browser app-only. Reduce the embedded core and panic locations.
export WAVEGRAPH_BUILD_STD_FEATURES="${WAVEGRAPH_BUILD_STD_FEATURES:-compiler-builtins-mem,optimize_for_size}"
export WAVEGRAPH_TARGET_RUSTFLAGS="${WAVEGRAPH_TARGET_RUSTFLAGS:--Zlocation-detail=file}"
# Limit inlining on the final browser link to fit the app partition.
export WAVEGRAPH_LTO_INLINEHINT_THRESHOLD="${WAVEGRAPH_LTO_INLINEHINT_THRESHOLD:-75}"
exec "$(dirname "$0")/build-hercules.sh" --features browser "$@"
