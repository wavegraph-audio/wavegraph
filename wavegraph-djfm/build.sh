#!/bin/sh
# Build the USB player unless the caller requests the standalone demo.
set -eu
# Firmware Hub discovery and every app package must agree.
export FM1_PRODUCT_ID=FM-1_128
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
out=${CARGO_TARGET_DIR:-"$root/target"}
loader=
export WAVEGRAPH_DJFM_HUB=0
if [ "${1:-}" = --demo ]; then
    shift
    set -- --no-default-features "$@"
    export WAVEGRAPH_LINK_SCRIPT=wavegraph-app-only.ld
else
    # Retain CPU1 during radio calibration and reserve both player stacks.
    export WAVEGRAPH_LINK_SCRIPT="$root/wavegraph-djfm/player.ld"
    export WAVEGRAPH_BUILD_STD_FEATURES="${WAVEGRAPH_BUILD_STD_FEATURES:-compiler-builtins-mem,optimize_for_size}"
    export WAVEGRAPH_TARGET_RUSTFLAGS="${WAVEGRAPH_TARGET_RUSTFLAGS:--Zlocation-detail=file} --cfg pi32v2_dsp"
    export WAVEGRAPH_LTO_INLINEHINT_THRESHOLD="${WAVEGRAPH_LTO_INLINEHINT_THRESHOLD:-75}"
    if [ "${1:-}" = --firmware-hub ]; then
        shift
        export WAVEGRAPH_DJFM_HUB=1
    fi
fi
if [ "${WAVEGRAPH_DJFM_HUB:-0}" = 1 ]; then
    # Append one major, two minor, and two patch digits to DJFM's 128.
    FM1_PRODUCT_ID=$(cargo metadata --manifest-path "$root/Cargo.toml" --locked --no-deps --format-version 1 |
        jq -er '.packages[] | select(.name == "wavegraph-djfm") | .version |
          split("+")[0] | split("-")[0] |
          capture("^(?<major>[0-9])\\.(?<minor>[0-9]{1,2})\\.(?<patch>[0-9]{1,2})$") |
          "FM-1_128" + .major + ("0" + .minor)[-2:] + ("0" + .patch)[-2:]')
    loader=${FM1_FELUCCA_BSP:-"$out/felucca-bsp"}
    if [ -z "${FM1_FELUCCA_BSP:-}" ]; then
        git init -q "$loader"
        rev=1469240242ff4bd7a5d8b0fe4ea910cb3c894daa
        git -C "$loader" cat-file -e "$rev^{commit}" 2>/dev/null ||
            git -C "$loader" fetch -q --depth=1 https://github.com/hugelton/felucca-bsp.git "$rev"
    fi
fi
"$root/wavegraph-fm1-core/build.sh" \
    --manifest-path "$root/Cargo.toml" -p wavegraph-djfm --target-dir "$out" "$@"
image="$out/pi32v2-none/firmware/wavegraph-djfm"
# DJFM has no external asset section. Both packages use the app-only layout.
set -- --app-only --product-id "$FM1_PRODUCT_ID"
if [ -n "$loader" ]; then
    set -- "$@" --firmware-hub "$loader"
fi
exec fm1 package "$@" "$image"
