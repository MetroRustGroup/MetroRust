#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

VERSION="${VERSION:-$(grep -m1 '^version =' Cargo.toml | cut -d'"' -f2)}"
VERSION="${VERSION#v}"
WORK_DIR="${ROOT_DIR}/target/appimage"
APPDIR="${WORK_DIR}/MetroRust.AppDir"
TOOLS_DIR="${WORK_DIR}/tools"
DIST_DIR="${ROOT_DIR}/dist"
OUT_NAME="MetroRust-v${VERSION}-linux-x64.AppImage"
OUT_PATH="${DIST_DIR}/${OUT_NAME}"

echo "==> Building MetroRust v${VERSION} (release)..."
cargo build --release --locked

rm -rf "$APPDIR"
mkdir -p \
  "${APPDIR}/usr/bin" \
  "${APPDIR}/usr/share/applications" \
  "${APPDIR}/usr/share/metainfo" \
  "${APPDIR}/usr/share/icons/hicolor/256x256/apps" \
  "${APPDIR}/usr/share/icons/hicolor/scalable/apps" \
  "$TOOLS_DIR" \
  "$DIST_DIR"

install -Dm755 "${ROOT_DIR}/target/release/metrorust" "${APPDIR}/usr/bin/metrorust"
install -Dm644 "${ROOT_DIR}/packaging/linux/metrorust.desktop" "${APPDIR}/usr/share/applications/metrorust.desktop"
install -Dm644 "${ROOT_DIR}/packaging/linux/com.metrorust.app.metainfo.xml" "${APPDIR}/usr/share/metainfo/com.metrorust.app.metainfo.xml"
install -Dm644 "${ROOT_DIR}/packaging/linux/metrorust.png" "${APPDIR}/usr/share/icons/hicolor/256x256/apps/metrorust.png"
install -Dm644 "${ROOT_DIR}/packaging/linux/metrorust.svg" "${APPDIR}/usr/share/icons/hicolor/scalable/apps/metrorust.svg"

if command -v linuxdeploy >/dev/null 2>&1; then
  LINUXDEPLOY="linuxdeploy"
else
  LINUXDEPLOY="${TOOLS_DIR}/linuxdeploy-x86_64.AppImage"
  if [[ ! -x "$LINUXDEPLOY" ]]; then
    echo "==> Downloading linuxdeploy-x86_64.AppImage..."
    curl -fSL -o "$LINUXDEPLOY" \
      "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage"
    chmod +x "$LINUXDEPLOY"
  fi
fi

echo "==> Packaging ${OUT_NAME}..."
export ARCH=x86_64
export LDAI_OUTPUT="$OUT_PATH"
export NO_STRIP=1
export APPIMAGE_EXTRACT_AND_RUN=1

pushd "$WORK_DIR" >/dev/null
if [[ "$LINUXDEPLOY" == *.AppImage ]]; then
  "$LINUXDEPLOY" --appimage-extract-and-run \
    --appdir "$APPDIR" \
    --desktop-file "${APPDIR}/usr/share/applications/metrorust.desktop" \
    --icon-file "${APPDIR}/usr/share/icons/hicolor/256x256/apps/metrorust.png" \
    --output appimage
else
  "$LINUXDEPLOY" \
    --appdir "$APPDIR" \
    --desktop-file "${APPDIR}/usr/share/applications/metrorust.desktop" \
    --icon-file "${APPDIR}/usr/share/icons/hicolor/256x256/apps/metrorust.png" \
    --output appimage
fi

# Fallback rename if linuxdeploy ignored LDAI_OUTPUT
if [[ ! -f "$OUT_PATH" ]]; then
  GENERATED="$(ls -1t MetroRust*.AppImage 2>/dev/null | head -n1 || true)"
  if [[ -n "$GENERATED" ]]; then
    mv -f "$GENERATED" "$OUT_PATH"
  fi
fi
popd >/dev/null

if [[ ! -f "$OUT_PATH" ]]; then
  echo "ERROR: AppImage was not created at ${OUT_PATH}" >&2
  exit 1
fi

chmod +x "$OUT_PATH"
(cd "$DIST_DIR" && sha256sum "$OUT_NAME" > "${OUT_NAME}.sha256")

echo "==> Created: ${OUT_PATH}"
echo "==> Checksum: ${OUT_PATH}.sha256"
