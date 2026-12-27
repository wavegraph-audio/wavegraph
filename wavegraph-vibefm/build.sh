#!/bin/sh
# Link the Rust instrument with the C runtime used by the SDK examples.
set -eu

: "${VIBE_SDK_DIR:?Set VIBE_SDK_DIR to a checkout of vibe-fm-sdk (see README.md)}"
sdk=$(cd "$VIBE_SDK_DIR" && pwd)
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-"$PWD/target"}
out="$target_dir/vibefm"
mkdir -p "$out"

# vibefm's build script compiles and links the SDK and fonts once. Cargo
# runs it in the dependency directory, so give it an absolute checkout.
export VIBE_SDK_DIR="$sdk"
target=wasm32-unknown-unknown
# Allow room for all eight pattern banks and a WGQ7 restore buffer
# during startup. The project buffer alone can occupy 365,103 bytes.
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Ctarget-feature=+atomics,+bulk-memory,+mutable-globals,-reference-types" \
    cargo rustc --locked --lib -p wavegraph-vibefm --target "$target" \
        --target-dir "$target_dir" --profile firmware --crate-type cdylib -- \
        -Clink-arg=--shared-memory -Clink-arg=--max-memory=67108864 \
        -Clink-arg=-z -Clink-arg=stack-size=1310720 \
        -Clink-arg=--export=__heap_base -Clink-arg=--export=__data_end \
        -Clink-arg=--compress-relocations -Clink-arg=--strip-debug
cp "$target_dir/$target/firmware/wavegraph_vibefm.wasm" "$out/wavegraph-vibefm.wasm"

cp wavegraph-vibefm/firmware.json "$out/wavegraph-vibefm.json"
cp wavegraph-vibefm/NOTICES "$out/NOTICES"
cp instruments/wavegraph-909/samples/LICENSE-CC0 "$out/CYMBAL-LICENSE"
cp wavegraph-ui/assets/panel-type/OFL.txt "$out/WAVEGRAPH-FONT-LICENSE"
cp "$sdk/sdk/NOTICE" "$out/SDK-NOTICE"
cp "$sdk/sdk/LICENSE" "$out/SDK-LICENSE"
cp "$sdk/sdk/LICENSE-FONTS" "$out/SDK-LICENSE-FONTS"
(cd "$out" && zip -q -X - wavegraph-vibefm.wasm wavegraph-vibefm.json \
    NOTICES CYMBAL-LICENSE WAVEGRAPH-FONT-LICENSE SDK-NOTICE SDK-LICENSE SDK-LICENSE-FONTS > wavegraph-vibefm.zip)
echo "Built $out/wavegraph-vibefm.wasm and $out/wavegraph-vibefm.zip"
