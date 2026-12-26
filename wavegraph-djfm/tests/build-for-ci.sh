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
# Only the standard browser artifact carries the codec probes.
if [ "${1:-}" = --key-lock ]; then
    exit 0
fi
wavegraph-djfm/build-codec-bench.sh "$@"
CODEC_LABEL="C DCT" wavegraph-djfm/build-codec-bench.sh --features fft-dct "$@"
CODEC_EXAMPLE=aac-bench wavegraph-djfm/build-codec-bench.sh "$@"
# Include the standalone image in the browser artifact, beside its normal firmware.
cp "$(dirname "$image")/examples/aac-bench.fwsc" "$image.bench-aac.fwsc"
