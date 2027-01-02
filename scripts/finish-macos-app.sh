#!/usr/bin/env bash
# Gives a macOS app its description, its icon and a signature. The signature names nobody: macOS
# asks for one on Apple processors, and warns at the first start as long as it is not a paid one.
#
# Usage: scripts/finish-macos-app.sh APP
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CONTENTS="$1/Contents"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "${ROOT}/Cargo.toml" | head -1)"

icons="$(mktemp -d)/Mujrim.iconset"
mkdir -p "${icons}"
for size in 16 32 128 256 512; do
  for scale in 1 2; do
    name="icon_${size}x${size}"
    ((scale == 1)) || name+="@2x"
    sips -z $((size * scale)) $((size * scale)) "${ROOT}/assets/branding/mujrim-icon.png" \
      --out "${icons}/${name}.png" >/dev/null
  done
done
iconutil -c icns "${icons}" -o "${CONTENTS}/Resources/Mujrim.icns"
rm -rf "$(dirname "${icons}")"

cat >"${CONTENTS}/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Mujrim Hub</string>
  <key>CFBundleDisplayName</key><string>Mujrim Hub</string>
  <key>CFBundleIdentifier</key><string>com.mujrim.app</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>mujrim-hub</string>
  <key>CFBundleIconFile</key><string>Mujrim</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.board-games</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "${CONTENTS}/Info.plist"

# What lies deepest is signed first.
find "${CONTENTS}/Resources" -type f -perm -u+x -exec codesign --force --sign - {} \;
codesign --force --sign - "$1"
codesign --verify --strict "$1"
