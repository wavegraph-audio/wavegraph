#!/bin/sh
# The beat bank is part of the application. No external asset image is needed.
set -eu
# Firmware Hub discovery and every app package must agree.
export FM1_PRODUCT_ID=FM-1_128
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
out=${CARGO_TARGET_DIR:-"$root/target"}
WAVEGRAPH_LINK_SCRIPT=${WAVEGRAPH_LINK_SCRIPT:-wavegraph-app-only.ld} "$root/wavegraph-fm1-core/build.sh" \
    --manifest-path "$root/Cargo.toml" -p wavegraph-djfm --target-dir "$out" "$@"
exec fm1 package --app-only --product-id "$FM1_PRODUCT_ID" "$out/pi32v2-none/firmware/wavegraph-djfm"
