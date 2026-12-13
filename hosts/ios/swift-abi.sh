#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
lib="$CARGO_TARGET_DIR/debug"
case "$(uname -s)" in
    Linux) suffix=so ;;
    Darwin) suffix=dylib ;;
    *) exit 2 ;;
esac
cargo build --lib --locked
bindings="${HEBI_SWIFT_BINDINGS:-$CARGO_TARGET_DIR/generated}"
if [[ -z "${HEBI_SWIFT_BINDINGS:-}" ]]; then
    cargo run --locked --features bindgen --bin generate -- generate --no-format \
        --language swift --out-dir "$bindings" "$lib/libhebi_ios.$suffix"
fi
swiftc -parse-as-library -Xcc "-fmodule-map-file=$bindings/hebi_iosFFI.modulemap" \
    "$bindings/hebi_ios.swift" AbiProbe.swift -L "$lib" -lhebi_ios \
    -Xlinker -rpath -Xlinker "$lib" -o "$lib/swift-probe"
"$lib/swift-probe" "$@"
