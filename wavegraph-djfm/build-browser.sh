#!/bin/sh
# USB0 is a read-only storage host. The Mix Ultra uses BLE.
set -eu
# Limit inlining on the final browser link to fit the app partition.
export WAVEGRAPH_LTO_INLINEHINT_THRESHOLD="${WAVEGRAPH_LTO_INLINEHINT_THRESHOLD:-75}"
exec "$(dirname "$0")/build-hercules.sh" --features browser "$@"
