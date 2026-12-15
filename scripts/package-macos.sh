#!/usr/bin/env bash
# Package cosync-macos into a minimal native .app bundle and apply ad-hoc codesign.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${ROOT_DIR}/target"
RELEASE_BIN="${TARGET_DIR}/release/cosync-macos"
APP_NAME="CoSync.app"
APP_DIR="${TARGET_DIR}/bundle/${APP_NAME}"
CONTENTS_DIR="${APP_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

echo "==> Building cosync-macos in release mode..."
cargo build --release -p cosync-macos

echo "==> Creating .app bundle structure..."
rm -rf "${APP_DIR}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

cp "${RELEASE_BIN}" "${MACOS_DIR}/cosync-macos"
chmod +x "${MACOS_DIR}/cosync-macos"
cp "${ROOT_DIR}/crates/cosync-macos/Info.plist" "${CONTENTS_DIR}/Info.plist"

# The version in the plist follows the workspace version, so the bundle, the
# binary and the update check all name the same release.
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "${ROOT_DIR}/Cargo.toml" | head -n 1)
if [ -n "${VERSION}" ]; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION}" "${CONTENTS_DIR}/Info.plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${VERSION}" "${CONTENTS_DIR}/Info.plist"
fi

# The icon. Info.plist names it (CFBundleIconFile = AppIcon), so the bundle is
# incomplete without it.
if [ -f "${ROOT_DIR}/crates/cosync-macos/Resources/AppIcon.icns" ]; then
    cp "${ROOT_DIR}/crates/cosync-macos/Resources/AppIcon.icns" "${RESOURCES_DIR}/AppIcon.icns"
else
    echo "! AppIcon.icns is missing, run scripts/make-icons.py"
fi

echo "==> Applying ad-hoc codesign..."
if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - \
        --entitlements "${ROOT_DIR}/crates/cosync-macos/entitlements.plist" \
        "${APP_DIR}"
    echo "✓ Ad-hoc codesign successful"
    codesign -dv "${APP_DIR}" 2>&1 | grep -E "Signature|Identifier|Format" || true
else
    echo "! codesign tool not found, skipping signature"
fi

BUNDLE_SIZE=$(du -sh "${APP_DIR}" | awk '{print $1}')
BIN_SIZE=$(ls -lh "${MACOS_DIR}/cosync-macos" | awk '{print $5}')
echo "==> Successfully created ${APP_NAME} (${BUNDLE_SIZE}, binary ${BIN_SIZE}) at ${APP_DIR}"
