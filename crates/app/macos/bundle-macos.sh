#!/bin/zsh
# Wraps a built vidpipe binary in Relay.app, so macOS shows the name Relay,
# its icon, and sends notifications as Relay.
#
#   crates/app/macos/bundle-macos.sh [debug|release]   (default: debug)
#
# Writes target/<profile>/Relay.app; build the binary first.
set -euo pipefail
cd "${0:A:h}/../../.."
profile=${1:-debug}
here=crates/app/macos
app=target/$profile/Relay.app
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp -f "target/$profile/vidpipe" "$app/Contents/MacOS/vidpipe"
# The Dub's native tools (native/build.sh), found beside vidpipe, and the data
# they need: codesign takes only code there.
cp -f target/native/bin/*(*) target/native/bin/*.dylib "$app/Contents/MacOS/"
cp -f target/native/bin/*.bin "$app/Contents/Resources/"

# Rebuild the icon only when its source changed.
icns=$app/Contents/Resources/Relay.icns
if [[ ! -f $icns || $here/icon.png -nt $icns ]]; then
  set=$(mktemp -d)/Relay.iconset
  mkdir -p "$set"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$here/icon.png" --out "$set/icon_${s}x${s}.png" >/dev/null
    sips -z $((s * 2)) $((s * 2)) "$here/icon.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$set" -o "$icns"
fi

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Relay</string>
  <key>CFBundleDisplayName</key><string>Relay</string>
  <key>CFBundleIdentifier</key><string>com.bayonlabs.relay</string>
  <key>CFBundleExecutable</key><string>vidpipe</string>
  <key>CFBundleIconFile</key><string>Relay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

# Sign with a stable identity. The linker's ad-hoc signature changes with
# every build, so the Keychain treats each rebuild as a new app and asks for
# the password again; a real certificate keeps "Always Allow" across builds.
# RELAY_SIGN_IDENTITY picks one; otherwise the first "Apple Development" one.
identity=${RELAY_SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -n 's/.*\([0-9A-F]\{40\}\) "Apple Development.*/\1/p' | head -1)}
if [[ -n $identity ]]; then
  codesign --force --sign "$identity" --identifier com.bayonlabs.relay "$app" 2>/dev/null
else
  echo "No signing identity: the Keychain will ask again after each rebuild." >&2
fi
echo "$app"
