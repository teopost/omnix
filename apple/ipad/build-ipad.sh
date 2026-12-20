#!/bin/zsh
# App Omnix per iPad: libreria Rust per iOS (dispositivo e simulatore), progetto Xcode con
# XcodeGen, compilazione per il simulatore.
#   ./apple/ipad/build-ipad.sh          compila per il simulatore
#   ./apple/ipad/build-ipad.sh run      compila, installa e apre nel simulatore (iPad)
#   ./apple/ipad/build-ipad.sh device   compila per un iPad vero (serve un team di firma in Xcode)
# Requisiti: Xcode, XcodeGen (brew install xcodegen),
#   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
set -euo pipefail
cd "$(dirname "$0")/../.."
export IPHONEOS_DEPLOYMENT_TARGET=17.0
MODE=${1:-sim}
if [[ $MODE == device ]]; then
  cargo build --release -p omnix-ffi --target aarch64-apple-ios
else
  cargo build --release -p omnix-ffi --target aarch64-apple-ios-sim
fi
(cd apple/ipad && xcodegen generate --quiet)
DERIVED=apple/ipad/build
if [[ $MODE == device ]]; then
  xcodebuild -project apple/ipad/OmnixPad.xcodeproj -scheme OmnixPad -configuration Release \
    -destination 'generic/platform=iOS' -derivedDataPath "$DERIVED" -skipPackagePluginValidation -allowProvisioningUpdates build
  exit 0
fi
xcodebuild -project apple/ipad/OmnixPad.xcodeproj -scheme OmnixPad -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath "$DERIVED" -skipPackagePluginValidation build -quiet
APP="$DERIVED/Build/Products/Debug-iphonesimulator/OmnixPad.app"
echo "App: $APP"
if [[ $MODE == run ]]; then
  DEV=$(xcrun simctl list devices available | grep -m1 'iPad Pro 13' | sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/')
  xcrun simctl boot "$DEV" 2>/dev/null || true
  open -a Simulator
  xcrun simctl install "$DEV" "$APP"
  xcrun simctl launch "$DEV" io.github.teopost.OmnixPad
fi
