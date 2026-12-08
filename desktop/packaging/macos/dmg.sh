#!/bin/sh
# Makes the disk image people download: pAutofill.app beside a link to Applications.
#   desktop/packaging/macos/dmg.sh   (after bundle.sh release)
set -eu
root="$(cd "$(dirname "$0")/../../.." && pwd)"
app="$root/target/release/pAutofill.app"
[ -d "$app" ] || { echo "Bundle first: desktop/packaging/macos/bundle.sh release" >&2; exit 1; }
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/desktop/app/Cargo.toml" | head -1)"
out="$root/target/release/pAutofill-$version-macos.dmg"
stage="$(mktemp -d)/pAutofill"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$out"
hdiutil create -volname "pAutofill" -srcfolder "$stage" -fs HFS+ -format UDZO -imagekey zlib-level=9 "$out" >/dev/null
codesign --force --sign - "$out" >/dev/null 2>&1
echo "$out"
