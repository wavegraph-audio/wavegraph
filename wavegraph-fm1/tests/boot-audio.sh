#!/usr/bin/env bash
# Exercise the raw release image with the same WebAssembly core as wavegraph.org.
set -euo pipefail
# CI checks out these same revisions once for both image formats.
bench_ref=736aded65c8e2e9d652cf595fca248734483a877
vendor_ref=dcde67ab0da7937bda348fea2f04a046e8f18986
if [[ ${1:-} == --revisions ]]; then
    printf 'bench=%s\nvendor=%s\n' "$bench_ref" "$vendor_ref"
    exit 0
fi

firmware=${1:?supply a packaged wavegraph-fm1 .bin}
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

if [[ -n ${FM1_BOOT_CHECKOUTS:-} ]]; then
    vendor="$FM1_BOOT_CHECKOUTS/pages/emulator/vendor"
    cp "$FM1_BOOT_CHECKOUTS/fm1-emu/web/bench.mjs" "$vendor/jit.js" "$vendor/fm1_web.wasm" "$tmp/"
else
    upstream=https://raw.githubusercontent.com/joakimeriksson/fm1-emu/$bench_ref
    vendor=https://raw.githubusercontent.com/wavegraph-audio/wavegraph/$vendor_ref/emulator/vendor
    curl -fsSL --retry 3 "$upstream/web/bench.mjs" -o "$tmp/bench.mjs"
    curl -fsSL --retry 3 "$vendor/jit.js" -o "$tmp/jit.js"
    curl -fsSL --retry 3 "$vendor/fm1_web.wasm" -o "$tmp/fm1_web.wasm"
fi
echo '{"type":"module"}' > "$tmp/package.json"

# The Pages worker maps the image at offset 0x120 from the XIP base.
{ head -c 288 /dev/zero; cat "$firmware"; } > "$tmp/image.xip"
FM1_FW="$tmp/image.xip" FM1_WASM="$tmp/fm1_web.wasm" FM1_CAP=0 FM1_BENCH_KEYS=3000:12 \
    node "$tmp/bench.mjs" 240 5 "$tmp/audio.pcm"

# Half-second windows of 44.1 kHz stereo PCM16, after the cue and after PLAY.
window=$((44100 * 2 * 2 / 2))
if (( $(wc -c < "$tmp/audio.pcm") < 9 * window )); then
    echo "Emulator stopped producing audio before the playback check" >&2
    exit 1
fi
if ! cmp -s -n "$window" "$tmp/audio.pcm" /dev/zero "$((4 * window))" 0; then
    echo "Expected silence from 2.0 to 2.5 seconds with the transport stopped" >&2
    exit 1
fi
if cmp -s -n "$window" "$tmp/audio.pcm" /dev/zero "$((8 * window))" 0; then
    echo "Expected the factory pattern to play from 4.0 to 4.5 seconds" >&2
    exit 1
fi
