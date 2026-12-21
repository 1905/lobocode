#!/usr/bin/env bash
set -euo pipefail

if [ "$(uname -s)" != "Darwin" ]; then
    echo "build-app.sh: macOS only" >&2
    exit 1
fi

if [ "$#" -ne 1 ] || [ -z "$1" ]; then
    echo "usage: build-app.sh <output .app path>" >&2
    exit 64
fi

OUT="$(python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$1")"

if [ -e "$OUT" ] || [ -L "$OUT" ]; then
    echo "build-app.sh: output already exists: $OUT" >&2
    exit 1
fi

cd "$(dirname "$0")/.."

cargo build --release --locked

VERSION="$(cargo pkgid | sed 's/.*[#@]//')"
TARGET_DIR="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"

mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
install -m 0755 "$TARGET_DIR/release/lobocode" "$OUT/Contents/MacOS/lobocode"
install -m 0644 "macos/lobocode.icns" "$OUT/Contents/Resources/lobocode.icns"
install -m 0644 "macos/Info.plist" "$OUT/Contents/Info.plist"

/usr/libexec/PlistBuddy \
    -c "Set :CFBundleShortVersionString ${VERSION}" \
    -c "Set :CFBundleVersion ${VERSION}" \
    "$OUT/Contents/Info.plist"

codesign --force --timestamp=none --sign "${SIGN_IDENTITY:--}" "$OUT"
codesign --verify --strict "$OUT"

echo "built $OUT $VERSION"
