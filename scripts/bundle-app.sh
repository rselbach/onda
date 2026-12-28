#!/usr/bin/env bash
#
# Builds the Blood desktop, MediaRemote adapter, and Rust macOS host and
# assembles a signed build/Onda.app (REL-1, REL-2). Signs with the
# "Developer ID Application" identity when the keychain has one, so the
# designated requirement (and with it the TCC grants) survives rebuilds;
# otherwise signs ad hoc. Override with SIGNING_IDENTITY. VERSION and BUILD,
# when set, replace the bundle's CFBundleShortVersionString and CFBundleVersion.
#
# Usage: scripts/bundle-app.sh [debug|release]

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly ROOT
readonly SHELL_DIR="${ROOT}/shell/macos"
readonly BUILD_DIR="${ROOT}/build"
readonly ADAPTER_DIR="${BUILD_DIR}/mediaremote-adapter"
readonly APP="${BUILD_DIR}/Onda.app"
readonly ENTITLEMENTS="${SHELL_DIR}/Onda.entitlements"
readonly DEVELOPER_ID="Developer ID Application"
STAGING=""

# keeps the failing status: bash 3.2 (macOS's /bin/bash) otherwise exits with
# the trap's last status, so a failed build would report success
cleanup() {
  local status=$?
  if [[ -n "${STAGING}" ]]; then
    rm -rf "${STAGING}"
  fi
  exit "${status}"
}

signing_identity() {
  if [[ -n "${SIGNING_IDENTITY:-}" ]]; then
    echo "${SIGNING_IDENTITY}"
    return
  fi
  local identities sha1
  identities="$(security find-identity -v -p codesigning)"
  sha1="$(awk -v dev="${DEVELOPER_ID}" \
    '$0 ~ "\"" dev && $2 ~ /^[0-9A-Fa-f]{40}$/ { print $2; exit }' <<<"${identities}")"
  if [[ -n "${sha1}" ]]; then
    echo "${sha1}"
    return
  fi
  echo "-"
}

build_shell() {
  local configuration="$1"
  local minimum
  minimum="$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' \
    "${SHELL_DIR}/Info.plist")"
  local cargo_flags=(--locked --manifest-path "${ROOT}/Cargo.toml" -p onda-macos -p onda-cleanup-helper)
  if [[ "${configuration}" == "release" ]]; then
    cargo_flags+=(--release)
  fi
  MACOSX_DEPLOYMENT_TARGET="${minimum}" cargo build "${cargo_flags[@]}"
}

compile_icon() {
  local resources="$1"
  local iconset="${STAGING}/AppIcon.iconset"
  mkdir -p "${iconset}"
  # the asset catalog's file names already follow the iconset convention
  cp "${ROOT}"/assets/AppIcon.appiconset/icon_*.png "${iconset}/"
  iconutil -c icns "${iconset}" -o "${resources}/AppIcon.icns"
}

# the media helper's dylib and script (MEDIA-1); the executable finds the
# dylib through @executable_path/../Frameworks
embed_frameworks() {
  local contents="${APP}/Contents"
  mkdir -p "${contents}/Frameworks" "${contents}/Resources/MediaRemoteAdapter"
  cp "${STAGING}/libOndaDesktop.dylib" "${contents}/Frameworks/"
  cp "${ADAPTER_DIR}/libMediaRemoteAdapter.dylib" "${contents}/Frameworks/"
  cp "${ADAPTER_DIR}/run.pl" "${contents}/Resources/MediaRemoteAdapter/run.pl"
}

stamp_version() {
  local plist="$1"
  if [[ -n "${VERSION:-}" ]]; then
    /usr/libexec/PlistBuddy \
      -c "Set :CFBundleShortVersionString ${VERSION}" "${plist}"
  fi
  if [[ -n "${BUILD:-}" ]]; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${BUILD}" "${plist}"
  fi
}

assemble() {
  local binary="$1"
  local helper="$2"
  local contents="${APP}/Contents"
  rm -rf "${APP}"
  mkdir -p "${contents}/MacOS" "${contents}/Helpers" "${contents}/Resources"
  cp "${binary}" "${contents}/MacOS/Onda"
  cp "${helper}" "${contents}/Helpers/onda-cleanup-helper"
  cp "${SHELL_DIR}/Info.plist" "${contents}/Info.plist"
  stamp_version "${contents}/Info.plist"
  printf 'APPL????' >"${contents}/PkgInfo"
  cp "${ROOT}/desktop/LICENSE-Blood.txt" "${contents}/Resources/"
  cp "${ROOT}"/assets/providers/*.svg "${contents}/Resources/"
  compile_icon "${contents}/Resources"
  embed_frameworks
}

# Apple's timestamp server drops requests occasionally in CI.
codesign_run() {
  local retries="$1"
  shift
  local attempt
  local delay=5
  for ((attempt = 1; attempt <= retries; attempt++)); do
    if codesign "$@"; then
      return 0
    fi
    if ((attempt == retries)); then
      return 1
    fi
    echo "codesign attempt ${attempt} failed; retrying in ${delay}s" >&2
    sleep "${delay}"
    delay=$((delay * 2))
  done
}

sign() {
  local identity="$1"
  local profile="$2"
  local flags=(--force --sign "${identity}")
  local retries=1
  if [[ "${identity}" != "-" ]]; then
    # Hardened Runtime enforces Library Validation, which rejects ad-hoc dylibs.
    flags+=(--options runtime)
  fi
  if [[ "${identity}" != "-" && "${profile}" == "release" ]]; then
    flags+=(--timestamp)
    retries=5
  else
    flags+=(--timestamp=none)
  fi

  # REL-2: nested code first, then the executable, then the bundle
  codesign_run "${retries}" "${flags[@]}" \
    "${APP}/Contents/Frameworks/libOndaDesktop.dylib"
  codesign_run "${retries}" "${flags[@]}" \
    "${APP}/Contents/Frameworks/libMediaRemoteAdapter.dylib"
  codesign_run "${retries}" "${flags[@]}" \
    "${APP}/Contents/Helpers/onda-cleanup-helper"
  codesign_run "${retries}" "${flags[@]}" --entitlements "${ENTITLEMENTS}" \
    "${APP}/Contents/MacOS/Onda"
  codesign_run "${retries}" "${flags[@]}" --entitlements "${ENTITLEMENTS}" \
    "${APP}"
  codesign --verify --deep --strict --verbose=2 "${APP}"
}

main() {
  local profile="${1:-debug}"
  case "${profile}" in
    debug | release) ;;
    *)
      echo "usage: $0 [debug|release]" >&2
      exit 2
      ;;
  esac

  STAGING="$(mktemp -d)"
  trap cleanup EXIT

  export PATH="${PATH}:${HOME}/.blood/bin"
  local flags=()
  if [[ "${profile}" == debug ]]; then
    flags+=(--dev)
  fi
  (
    cd "${ROOT}/desktop"
    blood pkg fetch
    blood build onda ${flags[@]+"${flags[@]}"} --emit cdylib \
      -o "${STAGING}/libOndaDesktop.dylib"
  )
  "${ROOT}/scripts/build-mediaremote-adapter.sh" "${ADAPTER_DIR}"
  build_shell "${profile}"
  local target_dir="${CARGO_TARGET_DIR:-${ROOT}/target}"
  assemble "${target_dir}/${profile}/Onda" "${target_dir}/${profile}/onda-cleanup-helper"

  local identity
  identity="$(signing_identity)"
  if [[ "${identity}" == "-" ]]; then
    echo "no ${DEVELOPER_ID} identity; signing ad hoc" >&2
  fi
  sign "${identity}" "${profile}"
  # ad hoc signatures print it commented out: "# designated => cdhash ..."
  codesign --display --requirements - "${APP}" 2>&1 \
    | grep -E '^(# )?designated' >&2
  echo "built ${APP} (${profile})"
}

main "$@"
