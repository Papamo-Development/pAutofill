#!/bin/sh
# Assembles pAutofill.app from a built binary, signed ad hoc so macOS will run it.
#   desktop/packaging/macos/bundle.sh [debug|release]   (default: release)
set -eu
profile="${1:-release}"
root="$(cd "$(dirname "$0")/../../.." && pwd)"
binary="$root/target/$profile/pautofill"
[ -x "$binary" ] || { echo "Build first: cargo build -p pautofill-desktop (add --release for release; for Intel Macs too, also --target x86_64-apple-darwin)" >&2; exit 1; }
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/desktop/app/Cargo.toml" | head -1)"
app="$root/target/$profile/pAutofill.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
intel="$root/target/x86_64-apple-darwin/$profile/pautofill"
if [ "$profile" = release ] && [ -x "$intel" ]; then
  # One app for Apple silicon and Intel Macs.
  lipo -create "$binary" "$intel" -output "$app/Contents/MacOS/pautofill"
else
  cp "$binary" "$app/Contents/MacOS/pautofill"
fi
sed "s/VERSION/$version/g" "$root/desktop/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
# The app icon, in every size macOS asks for, from the same image the extension uses.
set="$(mktemp -d)/pAutofill.iconset"
mkdir -p "$set"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/desktop/app/assets/icon.png" --out "$set/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$root/desktop/app/assets/icon.png" --out "$set/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$set" -o "$app/Contents/Resources/pAutofill.icns"
if [ "$profile" = debug ]; then
  # macOS ties the Accessibility permission of an ad hoc build to its exact bytes, so every
  # rebuild would lose it. A debug build names itself by its identifier instead, which keeps
  # the permission while developing. Release builds must not: anyone could claim the name.
  codesign --force --sign - -r='designated => identifier "dev.papamo.pautofill"' "$app" >/dev/null 2>&1
elif [ -n "${PAUTOFILL_SIGN_IDENTITY:-}" ]; then
  # Releases are signed with pAutofill's own certificate, so the designated requirement names
  # that certificate and stays the same from one version to the next: an update keeps the
  # Accessibility permission, and no other app can claim it.
  codesign --force --sign "$PAUTOFILL_SIGN_IDENTITY" ${PAUTOFILL_SIGN_KEYCHAIN:+--keychain "$PAUTOFILL_SIGN_KEYCHAIN"} "$app"
else
  codesign --force --sign - "$app" >/dev/null 2>&1
fi
echo "$app"
