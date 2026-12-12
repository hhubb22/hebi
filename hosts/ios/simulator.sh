#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
case "${1:-all}" in
    build) ;;
    test|all) : "${SIMULATOR_ID:?Set SIMULATOR_ID to an installed iOS simulator UDID}" ;;
    *) echo "Usage: bash simulator.sh [build|test|all]" >&2; exit 2 ;;
esac
case "$(uname -m)" in
    arm64) target=aarch64-apple-ios-sim ;;
    x86_64) target=x86_64-apple-ios ;;
    *) exit 2 ;;
esac
if [[ ${1:-all} != test ]]; then
    export CARGO_TARGET_DIR="$PWD/target"
    cargo build --lib --locked
    cargo run --locked --features bindgen --bin generate -- generate --no-format \
        --language swift --out-dir target/generated target/debug/libhebi_ios.dylib
    mkdir -p Sources/hebi_iosFFI
    cp target/generated/hebi_ios.swift Sources/HebiHost/
    cp target/generated/hebi_iosFFI.h Sources/hebi_iosFFI/
    cp target/generated/hebi_iosFFI.modulemap Sources/hebi_iosFFI/module.modulemap
    # Keep the host dylib for bindgen, but expose only the archive to XCTest.
    cargo rustc --locked --lib --target "$target" --crate-type staticlib
    mkdir -p "target/static/$target"
    cp "target/$target/debug/libhebi_ios.a" "target/static/$target/"
fi
if [[ ${1:-all} == build ]]; then exit 0; fi
results=$(mktemp -d "$PWD/target/ios-results.XXXXXX")
echo "Test evidence: $results"
(cd Harness && xcodegen generate)
xcodebuild test -project Harness/HebiHarness.xcodeproj -scheme HebiHarness \
    -destination "platform=iOS Simulator,id=$SIMULATOR_ID" \
    -parallel-testing-enabled NO \
    -derivedDataPath "$PWD/target/DerivedData" \
    -resultBundlePath "$results/ChapterTests.xcresult" \
    "LIBRARY_SEARCH_PATHS=\$(inherited) \"$PWD/target/static/$target\"" ONLY_ACTIVE_ARCH=YES \
    2>&1 | tee "$results/xcodebuild.log"
