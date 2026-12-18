#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

usage() {
    echo "Usage: scripts/package_macos.sh [--arch x86_64|arm64] [--out DIR] [--dmg]"
}

fail() {
    printf 'package_macos: %s\n' "$*" >&2
    exit 1
}

[[ "$(uname -s)" == Darwin ]] || fail "macOS packaging tools are required"
rust_root=$(cd "$(dirname "$0")/.." && pwd -P)
native=$(uname -m)
arch=$native
out="$rust_root/target/dist"
archive=false
while [[ $# -gt 0 ]]; do
    case "$1" in
        --arch|--out)
            [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || fail "$1 needs a value"
            if [[ "$1" == --arch ]]; then arch=$2; else out=$2; fi
            shift 2
            ;;
        --dmg) archive=true; shift ;;
        --help|-h) usage; exit 0 ;;
        *) fail "unknown argument $1" ;;
    esac
done

case "$arch" in
    x86_64) target=x86_64-apple-darwin ;;
    arm64) target=aarch64-apple-darwin ;;
    *) fail "unsupported architecture $arch" ;;
esac

mkdir -p -- "$out"
out=$(cd "$out" && pwd -P)
cd "$rust_root"

vendor="$rust_root/vendor/tdlib/$arch"
if [[ "$arch" == "$native" ]]; then
    bash scripts/build_tdlib.sh
else
    key=$(shasum -a 256 scripts/build_tdlib.sh scripts/tdlib.rev pixi.lock | shasum -a 256)
    [[ -f "$vendor/lib/build-key" && "$(<"$vendor/lib/build-key")" == "$key" ]] &&
        (cd "$vendor" && shasum -a 256 -c checksums) ||
        fail "build and verify the $arch TDLib cache on a native $arch Mac first"
fi

# Point Cargo at the same checked-in build recipe for which we package dylibs.
unset TDJSON_DIR CARGO_BUILD_TARGET
cargo_args=(build --locked --release -p exd-desktop --target-dir "$rust_root/target")
release="$rust_root/target/release"
if [[ "$arch" != "$native" ]]; then
    cargo_args+=(--target "$target")
    release="$rust_root/target/$target/release"
fi
cargo "${cargo_args[@]}"

stage=$(mktemp -d "$out/.exd-package.XXXXXXXX")
app_name=exDesktop-rs.app
app="$stage/$app_name"
backup="$stage/previous.app"
checksum=SHA256SUMS
stem="exDesktop-rs-macos-$arch"
cleanup() {
    if [[ -e "$backup" || -L "$backup" ]] && [[ ! -e "$out/$app_name" && ! -L "$out/$app_name" ]]; then
        mv -- "$backup" "$out/$app_name" || {
            printf 'Previous app retained at %s\n' "$backup" >&2
            return 1
        }
    fi
    rm -rf -- "$stage"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

libraries=(libtdjson.dylib libssl.3.dylib libcrypto.3.dylib libz.1.dylib)
mkdir -p "$app/Contents/"{MacOS,Frameworks,Resources}
install -m 755 "$release/exd-desktop" "$app/Contents/MacOS/exd-desktop"
for lib in "${libraries[@]}"; do
    install -m 755 "$vendor/lib/$lib" "$app/Contents/Frameworks/$lib"
done

# iconutil's macOS slots require the 16, 32, 128, 256 and 512 point pairs.
art="$rust_root/../Telegram/Resources/art"
iconset="$stage/AppIcon.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    install -m 644 "$art/icon$size.png" "$iconset/icon_${size}x${size}.png"
    install -m 644 "$art/icon$size@2x.png" "$iconset/icon_${size}x${size}@2x.png"
done
/usr/bin/iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

version=$(awk -F '"' '/^\[workspace.package\]$/{package=1;next} /^\[/{package=0} package && /^version[[:space:]]*=/{print $2;exit}' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "invalid bundle version $version"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleName</key><string>exDesktop-rs</string>
    <key>CFBundleDisplayName</key><string>exDesktop</string>
    <key>CFBundleIdentifier</key><string>io.github.kusesad1122.exdesktop-rs</string>
    <key>CFBundleExecutable</key><string>exd-desktop</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
/usr/bin/plutil -lint "$app/Contents/Info.plist"

load_paths() {
    awk -v cmd="$1" -v field="$2" '
        $1 == "cmd" { wanted = ($2 == cmd) }
        wanted && $1 == field {
            sub(/^[[:space:]]*[^[:space:]]+[[:space:]]+/, "")
            sub(/[[:space:]]+\(offset [0-9]+\)$/, "")
            print
            wanted = 0
        }
    '
}

linked_paths() {
    awk '/^[[:space:]]/ {
        sub(/^[[:space:]]+/, "")
        sub(/[[:space:]]+\(compatibility version .*$/, "")
        print
    }'
}

bundled_library() {
    case "$1" in
        libtdjson.dylib|libssl.3.dylib|libcrypto.3.dylib|libz.1.dylib) return 0 ;;
        *) return 1 ;;
    esac
}

normalize_macho() {
    local macho=$1 kind=$2 commands dependencies rpaths rpath dep lib id kept=false
    commands=$(/usr/bin/otool -l "$macho")
    rpaths=$(load_paths LC_RPATH path <<< "$commands" | sort -u)
    if [[ "$kind" == dylib ]]; then
        id="@rpath/${macho##*/}"
        if [[ "$(load_paths LC_ID_DYLIB name <<< "$commands")" != "$id" ]]; then
            /usr/bin/install_name_tool -id "$id" "$macho"
        fi
    fi
    while IFS= read -r rpath; do
        [[ -n "$rpath" ]] || continue
        if [[ "$kind" == dylib && ( "$rpath" == @loader_path || "$rpath" == @loader_path/ ) ]]; then
            kept=true
        else
            /usr/bin/install_name_tool -delete_rpath "$rpath" "$macho"
        fi
    done <<< "$rpaths"
    if [[ "$kind" == executable ]]; then
        /usr/bin/install_name_tool -add_rpath @executable_path/../Frameworks "$macho"
    elif ! "$kept"; then
        /usr/bin/install_name_tool -add_rpath @loader_path "$macho"
    fi

    dependencies=$(/usr/bin/otool -L "$macho")
    while IFS= read -r dep; do
        case "$dep" in
            ''|/usr/lib/*|/System/Library/*) continue ;;
        esac
        lib=${dep##*/}
        bundled_library "$lib" || fail "$macho has an unbundled dependency $dep"
        if [[ "$dep" != "@rpath/$lib" ]]; then
            /usr/bin/install_name_tool -change "$dep" "@rpath/$lib" "$macho"
        fi
    done <<< "$(linked_paths <<< "$dependencies")"
}

audit_bundle() (
    cd "$1"
    local macho commands dependencies rpaths rpath dep id count=0
    while IFS= read -r -d '' macho; do
        if ! /usr/bin/file -b "$macho" | grep -q Mach-O; then continue; fi
        /usr/bin/lipo "$macho" -verify_arch "$arch"
        commands=$(/usr/bin/otool -l "$macho")
        dependencies=$(/usr/bin/otool -L "$macho")
        if grep -Eq '/Users/|/opt/|/usr/local/|\.pixi|vendor/tdlib' <<< "$dependencies"$'\n'"$commands"; then
            fail "developer path in $macho"
        fi
        awk '
            $1 == "cmd" { cmd = $2 }
            (cmd == "LC_BUILD_VERSION" && $1 == "minos") ||
            (cmd == "LC_VERSION_MIN_MACOSX" && $1 == "version") {
                split($2,n,"."); seen=1
                if (n[1]>13 || (n[1]==13 && (n[2]>0 || n[3]>0))) bad=1
            }
            END {exit (!seen || bad)}
        ' <<< "$commands" || fail "$macho requires macOS later than 13.0 or has no deployment target"
        rpaths=$(load_paths LC_RPATH path <<< "$commands")
        case "$macho" in
            ./Contents/MacOS/exd-desktop)
                [[ "$rpaths" == @executable_path/../Frameworks ]] || fail "invalid executable rpaths" ;;
            ./Contents/Frameworks/*.dylib)
                id=$(load_paths LC_ID_DYLIB name <<< "$commands")
                [[ "$id" == "@rpath/${macho##*/}" ]] || fail "invalid dylib ID in $macho"
                while IFS= read -r rpath; do
                    [[ "$rpath" == @loader_path || "$rpath" == @loader_path/ ]] || fail "invalid library rpath in $macho"
                done <<< "$rpaths"
                ;;
            *) fail "unexpected Mach-O $macho" ;;
        esac
        while IFS= read -r dep; do
            case "$dep" in
                ''|/usr/lib/*|/System/Library/*) ;;
                @rpath/*)
                    bundled_library "${dep#@rpath/}" && [[ -f "Contents/Frameworks/${dep#@rpath/}" ]] ||
                        fail "unresolved bundle dependency in $macho: $dep" ;;
                *) fail "invalid dependency path in $macho: $dep" ;;
            esac
        done <<< "$(linked_paths <<< "$dependencies")"
        count=$((count + 1))
        printf '%s\n' "$dependencies" "rpaths: $rpaths"
    done < <(find . -type f -print0)
    [[ "$count" -eq 5 ]] || fail "expected five Mach-O files, found $count"
)

normalize_macho "$app/Contents/MacOS/exd-desktop" executable
for lib in "${libraries[@]}"; do
    normalize_macho "$app/Contents/Frameworks/$lib" dylib
    /usr/bin/codesign --force --sign - --timestamp=none "$app/Contents/Frameworks/$lib"
done
/usr/bin/codesign --force --deep --sign - --timestamp=none "$app"
# Keep copied-file timestamps constant in the distributable ZIP.
epoch=${SOURCE_DATE_EPOCH:-946684800}
[[ "$epoch" =~ ^[0-9]+$ ]] || fail "invalid SOURCE_DATE_EPOCH"
timestamp=$(/bin/date -u -r "$epoch" '+%Y%m%d%H%M.%S')
TZ=UTC find "$app" -exec /usr/bin/touch -h -mt "$timestamp" {} +
/usr/bin/codesign --verify --deep --strict --verbose=2 "$app"
audit_bundle "$app"

bytes=$(find "$app" -type f -exec /usr/bin/stat -f '%z' {} + | awk '{sum+=$1} END{printf "%.0f\n",sum}')
allocated=$(du -sk "$app" | awk '{print $1}')
[[ "$bytes" -le $((80 * 1024 * 1024)) && "$allocated" -le $((80 * 1024)) ]] ||
    fail "app exceeds 80 MiB ($bytes file bytes, $allocated allocated KiB)"

if "$archive"; then
    mkdir "$stage/image"
    /usr/bin/ditto "$app" "$stage/image/$app_name"
    ln -s /Applications "$stage/image/Applications"
    /usr/bin/hdiutil create -srcfolder "$stage/image" -volname exDesktop-rs -format UDZO "$stage/$stem.dmg"
    /usr/bin/ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/$stem.zip"
    (cd "$stage" && shasum -a 256 "$stem.dmg" "$stem.zip" > "$checksum")
fi

if [[ -e "$out/$app_name" || -L "$out/$app_name" ]]; then
    mv -- "$out/$app_name" "$backup"
fi
mv -- "$app" "$out/$app_name"
printf 'app=%s file_bytes=%s allocated_kib=%s\n' "$out/$app_name" "$bytes" "$allocated"
if "$archive"; then
    for artifact in "$stem.dmg" "$stem.zip" "$checksum"; do
        mv -f -- "$stage/$artifact" "$out/$artifact"
    done
    (cd "$out" && shasum -a 256 -c "$checksum")
fi
