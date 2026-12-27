#!/usr/bin/env bash
# Run inside fm1-build's tagged checkout, before it hashes and attests the files.
set -euo pipefail
prefix=${1:?missing FM-1 product prefix}
export RUSTUP_TOOLCHAIN=1.100.1
tools=$(mktemp -d)
trap 'rm -rf -- "$tools"' EXIT

# Same patched compiler and LLVM archives as fm1-rust's tagged BSP workflow.
install_tools() {
    local repo=$1 tag=$2 hash=$3 dest=$4
    local file="pi32v2-${repo#pi32v2-}-${tag#pi32v2-}-linux-x64.tar.xz"
    curl -fsSL --retry 3 -o "$tools/$file" "https://github.com/jvitkauskas/$repo/releases/download/$tag/$file"
    echo "$hash  $tools/$file" | sha256sum --check
    mkdir "$dest"
    tar -xf "$tools/$file" --strip-components=1 -C "$dest"
}
install_tools pi32v2-rust pi32v2-1.100.1-3 149f4842f2f54000f0c86f532b61c8c7eb867c74f65f299ff436332a29bf4113 "$tools/rust"
install_tools pi32v2-llvm pi32v2-23.1.8-5 2263abc2e20d76c1050af14a5896f8b7d9e23c957fc85d4b1e3156a434d41567 "$tools/llvm"

rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --no-self-update
# Use the fm1-cli 0.3.0 source revision for the target, linker wrapper,
# and loader notices. Cargo.lock selects the firmware crates separately.
git init -q "$tools/bsp"
git -C "$tools/bsp" fetch -q --depth=1 https://github.com/fm1-rust/fm1-rust.git 0fd47d4b52fc321c1f24f2f5b61f05853111c3d0
git -C "$tools/bsp" checkout -q --detach FETCH_HEAD
cargo install --locked --no-default-features --version '=0.3.0' --root "$tools/host" fm1-cli

export RUSTC="$tools/rust/bin/rustc"
export PI32V2_BIN="$tools/llvm/bin"
export PI32V2_TARGET="$tools/bsp/fm1/targets/pi32v2-none.json"
export PATH="$tools/host/bin:$PI32V2_BIN:$PATH"
# DJFM uses the same compiler, CLI, and loader notices. Publish exactly
# the package that passed the unpack and interrupted-install checks.
if [ "$prefix" = --djfm ]; then
    version=${GITHUB_REF_NAME#wavegraph-djfm/v}
    wavegraph-djfm/tests/build-for-ci.sh --firmware-hub
    dist=target/hub-release
    mkdir "$dist"
    cp target/pi32v2-none/firmware/wavegraph-djfm.fwsc "$dist/wavegraph-djfm-$version.fwsc"
    cp "$tools/bsp/fm1-cli/src/package/hub/"{NOTICE,LICENSE-APACHE,LICENSE-MPL} "$dist/"
    cp wavegraph-djfm/INSTALL.md "$dist/"
    exit 0
fi
./wavegraph-fm1/build.sh --extended --firmware-hub "$prefix"

version=${GITHUB_REF_NAME#wavegraph-fm1/v}
image=target/pi32v2-none/firmware/wavegraph-fm1
dist=target/hub-release
mkdir "$dist"
for ext in fwsc bin; do
    cp "$image.$ext" "$dist/wavegraph-fm1-$version.$ext"
done
# Leave a single .fwsc for Hub discovery. Keep the optional M-Flasher
# install and its backup instructions together in the attested archive.
extended="wavegraph-fm1-$version-extended"
cp "$image-extended.fwsc" "$tools/$extended.fwsc"
zip -j "$dist/$extended.zip" "$tools/$extended.fwsc" wavegraph-fm1/INSTALL.md
cp "$tools/bsp/fm1-cli/src/package/hub/"{NOTICE,LICENSE-APACHE,LICENSE-MPL} "$dist/"
cp wavegraph-fm1/INSTALL.md "$dist/"
