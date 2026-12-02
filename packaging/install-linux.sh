#!/usr/bin/env bash
set -euo pipefail

REPO="Grinnazar/yt-music-fast"
ASSET="resona-linux-x86_64"
BASE_URL="https://github.com/${REPO}/releases/latest/download"
INSTALL_DIR="${HOME}/.local/bin"
TARGET_BIN="${INSTALL_DIR}/resona"

if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required to install Resona." >&2
    exit 1
fi
if ! command -v sha256sum >/dev/null 2>&1; then
    echo "Error: sha256sum is required to verify the download." >&2
    exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "Downloading Resona (${ASSET}) from GitHub Releases..."
curl -fL --progress-bar "${BASE_URL}/${ASSET}" -o "${TMP_DIR}/${ASSET}"

echo "Downloading SHA256SUMS.txt..."
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"

EXPECTED_HASH="$(awk -v asset="${ASSET}" '
    /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
    {
        file = $2
        sub(/^\*/, "", file)
        sub(/^\.\//, "", file)
        if (file == asset) { print tolower($1); exit }
    }
' "${TMP_DIR}/SHA256SUMS.txt")"

if [[ -z "${EXPECTED_HASH}" ]]; then
    echo "Error: SHA256SUMS.txt does not contain an entry for ${ASSET}." >&2
    exit 1
fi

ACTUAL_HASH="$(sha256sum "${TMP_DIR}/${ASSET}" | awk '{print tolower($1)}')"
if [[ "${ACTUAL_HASH}" != "${EXPECTED_HASH}" ]]; then
    echo "Error: SHA-256 checksum mismatch for ${ASSET}!" >&2
    echo "  Expected: ${EXPECTED_HASH}" >&2
    echo "  Actual:   ${ACTUAL_HASH}" >&2
    exit 1
fi
echo "SHA-256 checksum verified."

mkdir -p "${INSTALL_DIR}"
install -m 0755 "${TMP_DIR}/${ASSET}" "${TARGET_BIN}"

echo "Registering Resona desktop entry and icons..."
"${TARGET_BIN}" --install

echo ""
echo "Resona installed successfully to ${TARGET_BIN}"
case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
        echo "Note: Add ${INSTALL_DIR} to your PATH to launch 'resona' from any terminal:"
        echo "  export PATH=\"\$HOME/.local/bin:\$PATH\""
        ;;
esac
echo "Launch Resona from your Applications menu or by running: ${TARGET_BIN}"
