#!/bin/sh
# Link the Rust instrument with the C runtime used by the SDK examples.
set -eu

: "${VIBE_SDK_DIR:?Set VIBE_SDK_DIR to a checkout of vibe-fm-sdk (see README.md)}"
sdk=$(cd "$VIBE_SDK_DIR" && pwd)
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-"$PWD/target"}
out="$target_dir/vibefm"
mkdir -p "$out/obj"
zig=${ZIG:-zig}

for name in vibe_sdk vibe_font; do
    "$zig" cc -target wasm32-freestanding -O2 -ffast-math -fno-builtin-memset \
        -matomics -mbulk-memory -I"$sdk/sdk/include" -I"$sdk/sdk/src" \
        -c "$sdk/sdk/src/$name.c" -o "$out/obj/$name.o"
done

target=wasm32-unknown-unknown
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Ctarget-feature=+atomics,+bulk-memory,+mutable-globals,-reference-types" \
    cargo rustc --locked --lib -p wavegraph-vibefm --target "$target" \
        --target-dir "$target_dir" --profile firmware --crate-type staticlib

# Match the linker to Rust's LLVM. Short relocations keep indirect calls
# readable by VIBE hosts that implement the earlier Wasm instruction set.
rust_host=$(rustc -vV | sed -n 's/^host: //p')
linker="$(rustc --print sysroot)/lib/rustlib/$rust_host/bin/rust-lld"
# With four instrument banks per strip, Rust 1.100.1 uses 254576 bytes in
# start_controls alone. Reserve one more 64 KiB page than the SDK's 256 KiB
# for its callers and the nested factory clip decoder.
"$linker" -flavor wasm --no-entry --export-dynamic --shared-memory \
    --max-memory=67108864 -z stack-size=327680 --export=__heap_base \
    --export=__data_end --compress-relocations --strip-debug \
    "$out/obj/vibe_sdk.o" "$out/obj/vibe_font.o" \
    "$target_dir/$target/firmware/libwavegraph_vibefm.a" -o "$out/wavegraph-vibefm.wasm"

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
