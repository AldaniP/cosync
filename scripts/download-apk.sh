#!/usr/bin/env bash
# Download the latest Android release APK from GitHub Actions CI.
set -euo pipefail

DEST_DIR="${1:-.}"
mkdir -p "${DEST_DIR}"

echo "==> Fetching latest successful Android CI run..."
RUN_ID=$(gh run list --workflow=CI --status=success --limit 5 --json databaseId -q '.[0].databaseId')

if [ -z "${RUN_ID}" ]; then
    # Fallback to the latest run regardless of full matrix completion
    RUN_ID=$(gh run list --workflow=CI --limit 1 --json databaseId -q '.[0].databaseId')
fi

echo "==> Downloading APK artifact from run #${RUN_ID}..."
TEMP_DIR=$(mktemp -d)
trap 'rm -rf "${TEMP_DIR}"' EXIT

if gh run download "${RUN_ID}" -n cosync-android-apk -D "${TEMP_DIR}" 2>/dev/null; then
    cp "${TEMP_DIR}/cosync-release.apk" "${DEST_DIR}/cosync-release.apk"
elif gh run download "${RUN_ID}" -n cosync-android-arm64 -D "${TEMP_DIR}" 2>/dev/null; then
    FOUND_APK=$(find "${TEMP_DIR}" -name "*.apk" | head -n 1)
    if [ -n "${FOUND_APK}" ]; then
        cp "${FOUND_APK}" "${DEST_DIR}/cosync-release.apk"
    else
        echo "Error: No .apk found in artifact"
        exit 1
    fi
else
    echo "Error: Failed to download artifact from run #${RUN_ID}"
    exit 1
fi

APK_PATH="${DEST_DIR}/cosync-release.apk"
APK_SIZE=$(ls -lh "${APK_PATH}" | awk '{print $5}')
echo "✓ Successfully downloaded: ${APK_PATH} (${APK_SIZE})"
echo "==> To install on your connected Android device, run:"
echo "    adb install -r ${APK_PATH}"
