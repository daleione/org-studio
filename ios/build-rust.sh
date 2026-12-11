#!/bin/bash
# Xcode handles the bundle, provisioning and signing. Cargo supplies its executable.
set -euo pipefail
cd "$SRCROOT/.."
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
case "$PLATFORM_NAME" in
    iphoneos) target=aarch64-apple-ios ;;
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *) echo "Unsupported Apple platform: $PLATFORM_NAME" >&2; exit 1 ;;
esac
profile=ios
if [[ "$CONFIGURATION" == Release ]]; then profile=release; fi
# Cargo selects separate SDKs for host build scripts and the target executable.
unset SDKROOT
cargo build --locked --profile "$profile" --target "$target" --bin org-studio
build_dir="$(cargo metadata --no-deps --format-version 1 | /usr/bin/python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
install -m 755 "$build_dir/$target/$profile/org-studio" "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
