#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "${1:-}" != --in-pixi ]]; then
    exec pixi run --locked bash scripts/build_tdlib.sh --in-pixi
fi

arch=$(uname -m)
case "$(uname -s)/$arch" in
    Darwin/x86_64|Darwin/arm64) ;;
    *) echo "Build TDLib natively on Intel or Apple Silicon macOS" >&2; exit 1 ;;
esac

revision=$(<scripts/tdlib.rev)
[[ "$revision" =~ ^[0-9a-f]{40}$ ]] || { echo "Invalid TDLib revision" >&2; exit 1; }
root="$PWD/vendor/tdlib"
src="$root/src"
build="$root/build-$arch"
lib="$root/$arch/lib"
headers="$root/$arch/include/td/telegram"
mkdir -p "$headers" "$lib"
key=$(shasum -a 256 scripts/build_tdlib.sh scripts/tdlib.rev pixi.lock | shasum -a 256)
if [[ -f "$lib/build-key" && "$(<"$lib/build-key")" == "$key" ]] &&
    (cd "$root/$arch" && shasum -a 256 -c checksums >/dev/null); then
    echo "TDLib cache hit $revision ($arch)"
    exit 0
fi
if [[ ! -d "$src/.git" ]]; then
    git init -q "$src"
fi
if ! git -C "$src" cat-file -e "$revision^{commit}" 2>/dev/null; then
    git -C "$src" fetch --depth=1 https://github.com/tdlib/td.git "$revision"
fi
git -C "$src" checkout -q --detach "$revision"
git -C "$src" diff --quiet HEAD -- || { echo "Modified TDLib source in $src" >&2; exit 1; }

prefix=${CONDA_PREFIX:?missing Pixi environment}
cmake -S "$src" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=MinSizeRel -DTD_ENABLE_PCH=ON \
    -DCMAKE_OSX_ARCHITECTURES="$arch" -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 \
    -DCMAKE_PREFIX_PATH="$prefix" \
    -DOPENSSL_ROOT_DIR="$prefix" -DZLIB_ROOT="$prefix" \
    -DCMAKE_BUILD_RPATH="@loader_path" -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-headerpad_max_install_names"
cmake --build "$build" --target tdjson --parallel "${TDLIB_JOBS:-6}"

# Keep headers and dependencies with the exact library they were built for.
cp "$src/td/telegram/td_json_client.h" "$build/td/telegram/tdjson_export.h" "$headers/"
for dependency in libcrypto.3.dylib libssl.3.dylib libz.1.dylib; do
    cp -L "$prefix/lib/$dependency" "$lib/$dependency"
done
cp -L "$build/libtdjson.dylib" "$lib/libtdjson.dylib"
install_name_tool -id @rpath/libtdjson.dylib -delete_rpath "$prefix/lib" "$lib/libtdjson.dylib"
codesign --force --sign - "$lib/libtdjson.dylib"
codesign --verify --strict "$lib/libtdjson.dylib"
for file in "$lib"/*.dylib; do
    lipo "$file" -verify_arch "$arch"
done
otool -L "$lib/libtdjson.dylib"
(cd "$root/$arch" && shasum -a 256 lib/*.dylib include/td/telegram/*.h > checksums)
echo "$key" > "$lib/build-key"
