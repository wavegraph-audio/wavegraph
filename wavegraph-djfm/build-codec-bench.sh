#!/bin/sh
# Same optimizations and AC791N instructions as the USB browser.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
out=${CARGO_TARGET_DIR:-"$root/target"}
example=${CODEC_EXAMPLE:-codec-bench}
# Retain the same reset prefix and stack reservations with CPU1 held.
export WAVEGRAPH_LINK_SCRIPT="${WAVEGRAPH_LINK_SCRIPT:-$root/wavegraph-djfm/controller.ld}"
export WAVEGRAPH_BUILD_STD_FEATURES=compiler-builtins-mem,optimize_for_size
export WAVEGRAPH_TARGET_RUSTFLAGS="-Zlocation-detail=file --cfg pi32v2_dsp"
export WAVEGRAPH_LTO_INLINEHINT_THRESHOLD=75
"$root/wavegraph-fm1-core/build.sh" --manifest-path "$root/Cargo.toml" \
    -p wavegraph-djfm --features browser --example "$example" --target-dir "$out" "$@"
exec fm1 package --app-only --product-id FM-1_128 "$out/pi32v2-none/firmware/examples/$example"
