#!/usr/bin/env bash
# Builds the command line and the graphical interface, and packs them in dist/.
# Usage: packaging/package.sh PLATFORM TARGET...
#   packaging/package.sh macos-universal aarch64-apple-darwin x86_64-apple-darwin
#   packaging/package.sh linux-x86_64 x86_64-unknown-linux-gnu
#   packaging/package.sh windows-x86_64 x86_64-pc-windows-msvc
set -euo pipefail
cd "$(dirname "$0")/.."

platform=$1
shift
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="loadcraft-$version-$platform"
out="dist/$name"
exe=""
case $platform in windows-*) exe=.exe ;; esac

# Oldest macOS supported by the binaries
export MACOSX_DEPLOYMENT_TARGET=11.0

# A single call, so that cargo builds the architectures in parallel
cargo build --release --locked --workspace "${@/#/--target=}"

rm -rf "$out"
mkdir -p "$out"
# From git, to leave out the files written by running the examples
git archive HEAD README.md LICENSE examples | tar -x -C "$out"

# install_bin NAME DESTINATION: merges the architectures when there are several
install_bin() {
    local files=()
    for target in "${targets[@]}"; do files+=("target/$target/release/$1$exe"); done
    if [ ${#files[@]} -gt 1 ]; then
        lipo -create -output "$2" "${files[@]}"
    else
        cp "${files[0]}" "$2"
    fi
}
targets=("$@")

install_bin loadcraft "$out/loadcraft$exe"

case $platform in
macos-*)
    app="$out/Loadcraft.app/Contents"
    mkdir -p "$app/MacOS" "$app/Resources"
    install_bin loadcraft-gui "$app/MacOS/loadcraft-gui"
    sed "s/@VERSION@/$version/g" packaging/Info.plist > "$app/Info.plist"
    cp gui/icon/loadcraft.icns "$app/Resources/"
    # The interface looks for the examples next to the program
    cp -R "$out/examples" "$app/Resources/examples"
    ln -s ../Resources/examples "$app/MacOS/examples"
    # Ad hoc signature: required on Apple Silicon, but not a notarization
    codesign --force --sign - "$out/loadcraft"
    codesign --force --sign - "$out/Loadcraft.app"
    codesign --verify --strict "$out/Loadcraft.app"
    # Shortcut onto which the application is dragged to install it
    ln -s /Applications "$out/Applications"
    # hdiutil sometimes fails with “Resource busy” on the GitHub machines
    for try in 1 2 3; do
        hdiutil create -quiet -ov -volname "Loadcraft $version" -srcfolder "$out" -fs HFS+ -format UDZO "dist/$name.dmg" && break
        [ "$try" -lt 3 ] || exit 1
        sleep 5
    done
    hdiutil verify -quiet "dist/$name.dmg"
    ;;
windows-*)
    install_bin loadcraft-gui "$out/loadcraft-gui.exe"
    (cd dist && 7z a -bso0 "$name.zip" "$name")
    ;;
*)
    install_bin loadcraft-gui "$out/loadcraft-gui"
    cp packaging/loadcraft.desktop gui/icon/loadcraft.png "$out/"
    tar -C dist -czf "dist/$name.tar.gz" "$name"
    ;;
esac
ls -l dist
