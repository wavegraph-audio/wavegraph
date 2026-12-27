#!/bin/sh
# The USB port switches roles. The Mix Ultra stays on Bluetooth.
set -eu
# Only the explicit Hub build lets the connected computer start an update.
export WAVEGRAPH_DJFM_HUB=0
if [ "${1:-}" = --firmware-hub ]; then
    shift
    export WAVEGRAPH_DJFM_HUB=1
fi
# Reduce the embedded core and panic locations.
export WAVEGRAPH_BUILD_STD_FEATURES="${WAVEGRAPH_BUILD_STD_FEATURES:-compiler-builtins-mem,optimize_for_size}"
# The FM-1's AC791N supports the wide multiply-accumulates used by FLAC.
export WAVEGRAPH_TARGET_RUSTFLAGS="${WAVEGRAPH_TARGET_RUSTFLAGS:--Zlocation-detail=file} --cfg pi32v2_dsp"
# Limit inlining on the final browser link to fit the app partition.
export WAVEGRAPH_LTO_INLINEHINT_THRESHOLD="${WAVEGRAPH_LTO_INLINEHINT_THRESHOLD:-75}"
# Compare the same player and USB scheduler with linear interpolation.
feature=phase-fir
if [ "${1:-}" = --key-lock ]; then
    feature=key-lock
    export WAVEGRAPH_TARGET_RUSTFLAGS="$WAVEGRAPH_TARGET_RUSTFLAGS --cfg pi32v2_legacy_copex"
    shift
elif [ "${1:-}" = --linear ]; then
    feature=browser
    shift
fi
exec "$(dirname "$0")/build-hercules.sh" --features "$feature" "$@"
