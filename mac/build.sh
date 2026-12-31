#!/bin/sh
# Builds target/Brimful.app and target/Brimful.dmg, for Macs with Apple's chips and with Intel's.
set -e
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=13.0
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked --target aarch64-apple-darwin --target x86_64-apple-darwin
app=target/Brimful.app
rm -rf "$app" target/dmg target/Brimful.dmg
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" target/dmg
lipo -create -output "$app/Contents/MacOS/brimful" target/aarch64-apple-darwin/release/brimful target/x86_64-apple-darwin/release/brimful
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sed "s/VERSION/$version/" mac/Info.plist > "$app/Contents/Info.plist"
cp mac/icon.icns THIRD-PARTY.txt "$app/Contents/Resources/"
# No paid certificate: "-" only makes the app complete enough to start.
codesign --force --sign - "$app"
cp -R "$app" target/dmg/
ln -s /Applications target/dmg/Applications
hdiutil create -quiet -volname Brimful -srcfolder target/dmg -format UDZO target/Brimful.dmg
