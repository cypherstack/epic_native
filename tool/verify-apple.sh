#!/usr/bin/env bash
# Release builds of epic-ffi for the Apple targets with the host toolchain
# (rustup and Xcode), and the symbol gate on each: 31 exported epic_
# functions and no epic_test_ ones. To verify the dnix release instead, run
# dart tool/verify_release.dart macos or ios from packages/epic_native.
#
#   tool/verify-apple.sh
#
# With FLUTTER=1 the example app is also built for macOS through the hook.
# The epic-wallet and epic-node forks are fetched from github.com/cypherstack.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd -P)
# The deployment floors the hook also passes. Without them rustc links for
# iOS 10 while Xcode's clang compiles the C code (secp256k1-zkp, lmdb) for
# the SDK's own version, and the iOS 10 runtime lacks ___chkstk_darwin.
export IPHONEOS_DEPLOYMENT_TARGET=13.0
export MACOSX_DEPLOYMENT_TARGET=12.0
export CARGO_NET_GIT_FETCH_WITH_CLI=true

echo "== host"; sw_vers 2>/dev/null || true; xcodebuild -version 2>/dev/null | head -2 || true; rustc --version; cargo --version

cd "$root/packages/epic_native/rust"
fail=0
for t in aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
  echo "== cargo build --release --target $t"
  if ! cargo build -p epic-ffi --release --locked --target "$t"; then
    echo "BUILD_FAIL $t"; fail=1; continue
  fi
  lib="target/$t/release/libepic_ffi.dylib"
  std=$(nm -gU "$lib" | awk '{print $3}' | grep -c '^_epic_' || true)
  test=$(nm -gU "$lib" | awk '{print $3}' | grep -c '^_epic_test_' || true)
  echo "nm $t: $std standard, $test test symbols"
  if [ "$std" != 31 ] || [ "$test" != 0 ]; then echo "NM_FAIL $t"; fail=1; fi
done

if [ "${FLUTTER:-0}" = 1 ] && command -v flutter >/dev/null; then
  echo "== flutter build macos (example)"
  (cd "$root" && dart pub get >/dev/null && cd packages/epic_native/example && flutter build macos) || { echo "FLUTTER_FAIL"; fail=1; }
fi

if [ "$fail" = 0 ]; then echo "VERIFY_APPLE_OK"; else echo "VERIFY_APPLE_FAIL"; exit 1; fi
