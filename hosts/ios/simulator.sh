#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
: "${SIMULATOR_ID:?Set SIMULATOR_ID to an installed iOS simulator UDID}"
case "$(uname -m)" in
    arm64) target=aarch64-apple-ios-sim ;;
    x86_64) target=x86_64-apple-ios ;;
    *) exit 2 ;;
esac
export CARGO_TARGET_DIR="$PWD/target"
cargo build --lib --locked
cargo run --locked --features bindgen --bin generate -- generate --no-format \
    --language swift --out-dir target/generated target/debug/libhebi_ios.dylib
mkdir -p Sources/hebi_iosFFI
cp target/generated/hebi_ios.swift Sources/HebiHost/
cp target/generated/hebi_iosFFI.h Sources/hebi_iosFFI/
cp target/generated/hebi_iosFFI.modulemap Sources/hebi_iosFFI/module.modulemap
cargo build --locked --lib --target "$target"
xcodebuild test -scheme HebiHost -destination "platform=iOS Simulator,id=$SIMULATOR_ID" \
    -derivedDataPath "$PWD/target/DerivedData" \
    "LIBRARY_SEARCH_PATHS=\$(inherited) $PWD/target/$target/debug" ONLY_ACTIVE_ARCH=YES
