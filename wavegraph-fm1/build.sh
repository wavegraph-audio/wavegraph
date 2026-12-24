#!/bin/sh
# Build a flashable FM-1 application with the FM-1 BSP's pi32v2 tools.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
out=${CARGO_TARGET_DIR:-"$root/target"}
extended=false
if [ "${1:-}" = --extended ]; then
    extended=true
    shift
fi
loader=
if [ "${1:-}" = --firmware-hub ]; then
    shift
    prefix=${1:?supply the three-digit firmware prefix after --firmware-hub}
    shift
    set -- --features firmware-hub "$@"
    # Keep the full ID identical in the firmware's USB reply and package.
    FM1_PRODUCT_ID=$(cargo metadata --manifest-path "$root/Cargo.toml" --locked --no-deps --format-version 1 |
        jq -er --arg prefix "$prefix" '
          if ($prefix | test("^[0-9]{3}$")) then . else error("expected a three-digit prefix") end |
          .packages[] | select(.name == "wavegraph-fm1") | .version |
          split("+")[0] | split("-")[0] |
          capture("^(?<major>[0-9])\\.(?<minor>[0-9]{1,2})\\.(?<patch>[0-9]{1,2})$") |
          "FM-1_" + $prefix + .major + ("0" + .minor)[-2:] + ("0" + .patch)[-2:]')
    export FM1_PRODUCT_ID
    loader=${FM1_FELUCCA_BSP:-"$out/felucca-bsp"}
    if [ -z "${FM1_FELUCCA_BSP:-}" ]; then
        git init -q "$loader"
        rev=1469240242ff4bd7a5d8b0fe4ea910cb3c894daa
        git -C "$loader" cat-file -e "$rev^{commit}" 2>/dev/null ||
            git -C "$loader" fetch -q --depth=1 https://github.com/hugelton/felucca-bsp.git "$rev"
    fi
fi
# Keep one panic location per file and build core with compact algorithms.
# USB copy faults come directly from the BSP, independent of panic locations.
# Limit duplication of inline-hinted helpers at the final LTO pass so the
# remote catalog and both writable banks fit alongside the factory sounds.
WAVEGRAPH_LTO_INLINEHINT_THRESHOLD=75 \
WAVEGRAPH_TARGET_RUSTFLAGS=-Zlocation-detail=file \
WAVEGRAPH_BUILD_STD_FEATURES=compiler-builtins-mem,optimize_for_size \
WAVEGRAPH_LINK_SCRIPT=clipboard.ld "$root/wavegraph-fm1-core/build.sh" --manifest-path "$root/Cargo.toml" \
    -p wavegraph-fm1 --target-dir "$out" -Ztrim-paths \
    --config 'profile.firmware.trim-paths="object"' "$@"
image="$out/pi32v2-none/firmware/wavegraph-fm1"
if [ "$extended" = true ]; then
    # Package the same ELF under a second name. The Hub loader and the
    # M-Flasher sample resource occupy mutually exclusive package entries.
    cp "$image" "$image-extended"
    fm1 package --high-assets --storage-seed WGSE:.wavegraph_factory "$image-extended"
    rm "$image-extended"
fi
if [ -n "$loader" ]; then
    exec fm1 package --firmware-hub "$loader" --storage-seed WGSE:.wavegraph_factory "$image"
fi
exec fm1 package --storage-seed WGSE:.wavegraph_factory "$image"
