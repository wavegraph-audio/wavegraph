#!/bin/sh
# Keep the exact ELF used for the USB firmware alongside its packaged image.
set -eu
wavegraph-djfm/build-browser.sh "$@"
image=${CARGO_TARGET_DIR:-target}/pi32v2-none/firmware/wavegraph-djfm
cp "$image" "$image.elf"
# A single nonzero field can put both empty PCM rings into the flash
# image. Check placement in the linked binary, including compiler padding.
if ! nm -C --defined-only "$image.elf" | grep -E ' [bB] wavegraph_djfm::stream::player::PIPES$'; then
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
# Features shared with the browser must not link an installer by accident.
sections=$("$PI32V2_BIN/llvm-objdump" -h "$image.elf")
case "$sections" in
    *".fm1_product_id"*) echo "Unexpected installer in ordinary browser" >&2; exit 1 ;;
esac
# Only the standard browser artifact carries the codec probes.
if [ "${1:-}" = --linear ] || [ "${1:-}" = --key-lock ]; then
    exit 0
fi
wavegraph-djfm/build-codec-bench.sh "$@"
CODEC_LABEL="C DCT" wavegraph-djfm/build-codec-bench.sh --features fft-dct "$@"
CODEC_EXAMPLE=aac-bench wavegraph-djfm/build-codec-bench.sh "$@"
# Include the standalone image in the browser artifact, beside its normal firmware.
cp "$(dirname "$image")/examples/aac-bench.fwsc" "$image.bench-aac.fwsc"
