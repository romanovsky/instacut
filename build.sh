#!/bin/bash
set -e

# 1. Build optimized Rust CLI binary
cargo build --release

# 2. Create macOS .app bundle layout
APP_DIR="Instacut.app"
mkdir -p "$APP_DIR/Contents/MacOS"
mkdir -p "$APP_DIR/Contents/Resources"

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>InstacutUI</string>
    <key>CFBundleIdentifier</key>
    <string>com.local.instacut</string>
    <key>CFBundleName</key>
    <string>instacut</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
</dict>
</plist>
EOF

# 3. Compile SwiftUI frontend & bundle the instacut CLI binary inside Contents/MacOS
swiftc -parse-as-library -O InstacutApp.swift -o "$APP_DIR/Contents/MacOS/InstacutUI"
cp target/release/instacut "$APP_DIR/Contents/MacOS/instacut"

echo "Built $APP_DIR successfully."