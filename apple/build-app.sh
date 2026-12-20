#!/bin/zsh
# Crea apple/dist/Omnix.app: libreria Rust (omnix-ffi) + app SwiftUI, firmata ad-hoc.
#   ./apple/build-app.sh            release
#   ./apple/build-app.sh debug      debug (più veloce da compilare)
set -euo pipefail
cd "$(dirname "$0")/.."
CONF=${1:-release}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --release -p omnix-ffi
swift build -c "$CONF" --package-path apple
BIN=$(swift build -c "$CONF" --package-path apple --show-bin-path)/Omnix

APP=apple/dist/Omnix.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Omnix"

# Icona dal logo (256 px: le dimensioni più grandi vengono ingrandite).
ICONSET=$(mktemp -d)/Omnix.iconset
mkdir -p "$ICONSET"
for s in 16 32 64 128 256 512; do
  sips -z $s $s docs/img/logo.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2)); sips -z $d $d docs/img/logo.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Omnix.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Omnix</string>
  <key>CFBundleDisplayName</key><string>Omnix</string>
  <key>CFBundleIdentifier</key><string>io.github.teopost.omnix</string>
  <key>CFBundleExecutable</key><string>Omnix</string>
  <key>CFBundleIconFile</key><string>Omnix</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDevelopmentRegion</key><string>it</string>
  <key>CFBundleLocalizations</key><array><string>it</string><string>en</string></array>
  <key>NSLocalNetworkUsageDescription</key><string>Omnix si collega ai server della rete locale (SSH, VNC, Wake-on-LAN).</string>
</dict>
</plist>
PLIST

# Firma: con il certificato "Omnix Dev" (autofirmato, nel portachiavi login) l'identità
# dell'app resta la stessa tra una compilazione e l'altra, e i permessi del Portachiavi
# ("Consenti sempre") restano validi. Senza il certificato: firma ad-hoc.
# OMNIX_SIGN="Developer ID Application: ..." per un'altra identità.
IDENTITY=${OMNIX_SIGN:-}
if [[ -z $IDENTITY ]] && security find-certificate -c "Omnix Dev" >/dev/null 2>&1; then
  IDENTITY="Omnix Dev"
fi
if [[ -n $IDENTITY ]]; then
  codesign --force --sign "$IDENTITY" "$APP" >/dev/null
  echo "Firmata con: $IDENTITY"
else
  codesign --force --sign - "$APP" >/dev/null
  echo "Firma ad-hoc (nessun certificato \"Omnix Dev\")"
fi
echo "Creata $APP (versione $VERSION)"
