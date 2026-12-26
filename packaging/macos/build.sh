#!/bin/bash
# Compiles the app for Apple silicon and Intel into target/macos/teamsay. Apart from
# bundle.sh, so that no build script of a dependency runs beside the signing key.
set -euo pipefail
export MACOSX_DEPLOYMENT_TARGET=11.0
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do
    cargo build --release --locked -p teamsay-desktop --target "$t"
done
mkdir -p target/macos
lipo -create -output target/macos/teamsay \
    "target/${targets[0]}/release/teamsay" "target/${targets[1]}/release/teamsay"
