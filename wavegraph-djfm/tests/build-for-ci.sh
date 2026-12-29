#!/bin/sh
# Keep the exact ELF for each image alongside its packaged firmware.
set -eu
wavegraph-djfm/build.sh "$@"
image=${CARGO_TARGET_DIR:-target}/pi32v2-none/firmware/wavegraph-djfm
cp "$image" "$image.elf"
if [ "${1:-}" != --firmware-hub ]; then
    # Shared player features must not link an installer into ordinary images.
    sections=$("$PI32V2_BIN/llvm-objdump" -h "$image.elf")
    case "$sections" in
        *".fm1_product_id"*) echo "Unexpected installer in app-only firmware" >&2; exit 1 ;;
    esac
fi
# Fail if the symbol table cannot be read, even on the negative demo check.
symbols=$(nm -C --defined-only "$image.elf")
if [ "${1:-}" = --demo ]; then
    if printf '%s\n' "$symbols" | grep -E 'fm1_bluetooth::|wavegraph_djfm::(radio::|stream::player::PIPES$)'; then
        echo "Expected the demo to omit BLE MIDI and USB audio queues" >&2
        exit 1
    fi
    exit 0
fi
# A single nonzero field can put both empty PCM rings into the flash
# image. Check placement in the linked binary, including compiler padding.
if ! printf '%s\n' "$symbols" | grep -E ' [bB] wavegraph_djfm::stream::player::PIPES$'; then
    echo "Expected the DJFM PCM queues in zero-initialized BSS" >&2
    exit 1
fi
if [ "${1:-}" = --firmware-hub ]; then
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    fm1 unpack "$image.fwsc" "$work/app.bin"
    cmp "$image.bin" "$work/app.bin"
    # Exercise corruption and an interrupted write in the BSP loader model.
    base=$(realpath "$image")
    loader=$(realpath "${FM1_FELUCCA_BSP:-${CARGO_TARGET_DIR:-target}/felucca-bsp}")
    cd "$(dirname "$PI32V2_TARGET")/../.."
    sh .github/scripts/test-hub-install.sh "$loader" "$base"
    exit 0
fi
# Only the default player artifact carries the codec probes.
wavegraph-djfm/build-codec-bench.sh
CODEC_LABEL="C DCT" wavegraph-djfm/build-codec-bench.sh --features fft-dct
CODEC_EXAMPLE=aac-bench wavegraph-djfm/build-codec-bench.sh
# Include the standalone AAC image beside the normal firmware.
cp "$(dirname "$image")/examples/aac-bench.fwsc" "$image.bench-aac.fwsc"
