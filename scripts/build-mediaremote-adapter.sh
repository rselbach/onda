#!/usr/bin/env bash
#
# Fetches the pinned mediaremote-adapter source archive (SHA-256 verified),
# compiles its Objective-C helper into libMediaRemoteAdapter.dylib, and copies
# run.pl into build/mediaremote-adapter/.
#
# Usage: scripts/build-mediaremote-adapter.sh [output-dir]

set -euo pipefail

readonly COMMIT="78aae86c03adab11a7b352211cc82381737cf854"
readonly ARCHIVE_SHA256="1a9a04f9f0c05b0aa5dfd81dbc971869628386e65557d45cfeafb51069a2ff4a"
readonly ARCHIVE_URL="https://github.com/ejbills/mediaremote-adapter/archive/${COMMIT}.tar.gz"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly ROOT
OUT_DIR="${1:-${ROOT}/build/mediaremote-adapter}"
STAGING=""

cleanup() {
  local status=$?
  if [[ -n "${STAGING}" ]]; then
    rm -rf "${STAGING}"
  fi
  exit "${status}"
}

main() {
  local stamp="${OUT_DIR}/.commit"
  local dylib="${OUT_DIR}/libMediaRemoteAdapter.dylib"
  local script="${OUT_DIR}/run.pl"
  if [[ -f "${stamp}" && -f "${dylib}" && -f "${script}" ]] \
    && [[ "$(cat "${stamp}")" == "${COMMIT}" ]]; then
    echo "${dylib} up to date (${COMMIT})"
    return 0
  fi

  local minimum
  minimum="$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' \
    "${ROOT}/shell/macos/Info.plist")"

  STAGING="$(mktemp -d)"
  trap cleanup EXIT

  local archive="${STAGING}/mediaremote-adapter.tar.gz"
  curl -fsSL --retry 3 --retry-delay 2 "${ARCHIVE_URL}" -o "${archive}"
  printf '%s  %s\n' "${ARCHIVE_SHA256}" "${archive}" | shasum -a 256 -c - >/dev/null
  tar -xzf "${archive}" -C "${STAGING}"

  local src="${STAGING}/mediaremote-adapter-${COMMIT}/Sources"
  mkdir -p "${OUT_DIR}"
  xcrun clang \
    -arch arm64 \
    -mmacosx-version-min="${minimum}" \
    -dynamiclib \
    -fno-objc-arc \
    -fobjc-exceptions \
    -I"${src}/CIMediaRemote/include" \
    -framework Foundation \
    -framework AppKit \
    -install_name @rpath/libMediaRemoteAdapter.dylib \
    "${src}/CIMediaRemote/MediaRemote.m" \
    "${src}/CIMediaRemote/MediaRemoteAdapter.m" \
    "${src}/CIMediaRemote/MediaRemoteAdapterKeys.m" \
    -o "${dylib}.next"
  mv "${dylib}.next" "${dylib}"
  cp "${src}/MediaRemoteAdapter/Resources/run.pl" "${script}.next"
  mv "${script}.next" "${script}"
  printf '%s\n' "${COMMIT}" >"${stamp}"
  echo "built ${dylib} (${COMMIT})"
}

main "$@"
