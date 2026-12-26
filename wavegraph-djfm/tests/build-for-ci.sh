#!/bin/sh
# Keep the exact ELF used for the USB firmware alongside its packaged image.
set -eu
wavegraph-djfm/build-browser.sh "$@"
image=${CARGO_TARGET_DIR:-target}/pi32v2-none/firmware/wavegraph-djfm
cp "$image" "$image.elf"
wavegraph-djfm/build-codec-bench.sh "$@"
CODEC_LABEL="C DCT" wavegraph-djfm/build-codec-bench.sh --features fft-dct "$@"
