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
    cargo build --lib --locked --features simulator-metrics
    cargo run --locked --features bindgen --bin generate -- generate --no-format \
        --language swift --out-dir target/generated target/debug/libhebi_ios.dylib
    mkdir -p Sources/hebi_iosFFI
    cp target/generated/hebi_ios.swift Sources/HebiHost/
    cp target/generated/hebi_iosFFI.h Sources/hebi_iosFFI/
    cp target/generated/hebi_iosFFI.modulemap Sources/hebi_iosFFI/module.modulemap
    # Keep the host dylib for bindgen, but expose only the archive to XCTest.
    cargo rustc --locked --lib --features simulator-metrics --target "$target" --crate-type staticlib
    mkdir -p "target/static/$target"
    cp "target/$target/debug/libhebi_ios.a" "target/static/$target/"
fi
if [[ ${1:-all} == build ]]; then exit 0; fi
results=$(mktemp -d "$PWD/target/ios-results.XXXXXX")
echo "Test evidence: $results"
{
    echo "iOS Simulator: $SIMULATOR_ID, $target"
    sw_vers
    xcodebuild -version
    xcrun --sdk iphonesimulator --show-sdk-version
    xcrun simctl list devices available
    swiftc --version
    rustc -Vv
    xcodegen --version
} > "$results/platform.txt"
# Do not carry over external sample files when switching to offline tests.
rm -f target/fixtures/{rtl.epub,offset.pdf}
if [[ -n ${HEBI_RTL_EPUB:-} || -n ${HEBI_OFFSET_PDF:-} ]]; then
    : "${HEBI_RTL_EPUB:?Specify the local RTL EPUB}" "${HEBI_OFFSET_PDF:?Specify the local offset PDF}"
    python3 -B fixtures.py target/fixtures --rtl "$HEBI_RTL_EPUB" --offset "$HEBI_OFFSET_PDF"
elif [[ ${HEBI_FETCH_FIXTURES:-0} == 1 ]]; then
    python3 -B fixtures.py target/fixtures --fetch
else
    python3 -B fixtures.py target/fixtures
fi | tee "$results/fixtures.txt"
matrix=target/fixtures/matrix
if [[ -d $matrix ]]; then mv "$matrix" "$(mktemp -d "$PWD/target/old-matrix.XXXXXX")/inputs"; fi
if [[ ${HEBI_FETCH_FIXTURES:-0} == 1 || -n ${HEBI_MATRIX_INPUTS:-} ]]; then
    if [[ -n ${HEBI_MATRIX_INPUTS:-} ]]; then
        python3 -B ../../scripts/verify_m1.py --external --prepared "$HEBI_MATRIX_INPUTS" > "$results/inputs.json"
        cp -R "$HEBI_MATRIX_INPUTS" "$matrix"
    else
        python3 -B ../../scripts/native_m1.py "$matrix" --fetch
    fi
    cp ../matrix.js "$matrix/"
    run_id=$(uuidgen)
    printf '%s' "$run_id" > "$matrix/run-id"
fi
(cd Harness && xcodegen generate)
status=0
xcodebuild test -project Harness/HebiHarness.xcodeproj -scheme HebiHarness \
    -destination "platform=iOS Simulator,id=$SIMULATOR_ID" \
    -parallel-testing-enabled NO \
    -derivedDataPath "$PWD/target/DerivedData" \
    -resultBundlePath "$results/ChapterTests.xcresult" \
    "LIBRARY_SEARCH_PATHS=\$(inherited) \"$PWD/target/static/$target\"" ONLY_ACTIVE_ARCH=YES \
    2>&1 | tee "$results/xcodebuild.log" || status=$?

if [[ -d $matrix ]]; then
    # Preserve a compiler or provisioning failure if XCTest never ran.
    if [[ $status != 0 ]] && ! grep -q "testNativeMatrix.*started" "$results/xcodebuild.log"; then
        exit "$status"
    fi
    container=$(xcrun simctl get_app_container "$SIMULATOR_ID" org.hebi.HebiHarness data)
    cp -R "$container/Documents/matrix-$run_id" "$results/matrix"
    python3 -B ../../scripts/native_results.py ios "$matrix" "$results/matrix"
    python3 -B ../../scripts/verify_m1.py --external --prepared "$matrix" --host ios \
        --results "$results/matrix/results.json" > "$results/ios.json"
    # Do not accept a missing or skipped supplemental test.
    test -s "$results/matrix/race.json"
    test -s "$results/matrix/heap.json"
fi
exit "$status"
