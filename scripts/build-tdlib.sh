#!/usr/bin/env bash
# Builds libtdjson.so for Android with TDLib's own scripts.
# Run on Linux or WSL2. Usage: scripts/build-tdlib.sh <work-dir>
set -euo pipefail

TD_COMMIT=c8828d5      # TDLib 1.8.70
TD_VERSION=1.8.70

work=${1:?usage: $0 <work-dir>}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$work"

[ -d "$work/td/.git" ] || git clone https://github.com/tdlib/td.git "$work/td"
git -C "$work/td" checkout --detach "$TD_COMMIT"
grep -q "project(TDLib VERSION $TD_VERSION " "$work/td/CMakeLists.txt" || {
    echo "commit $TD_COMMIT is not TDLib $TD_VERSION" >&2
    exit 1
}

cd "$work/td/example/android"
./check-environment.sh
./fetch-sdk.sh
./build-openssl.sh
./build-tdlib.sh '' '' '' '' 'JSON'

lib=$(find tdlib/libs -path '*arm64-v8a*' -name libtdjson.so | head -n 1)
[ -n "$lib" ] || { echo "libtdjson.so for arm64-v8a not found" >&2; exit 1; }
dest="$repo/android/app/src/main/jniLibs/arm64-v8a"
mkdir -p "$dest"
cp "$lib" "$dest/"
echo "copied to $dest/libtdjson.so"
