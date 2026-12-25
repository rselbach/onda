#!/usr/bin/env bash
#
# Builds the Blood desktop, native host and Rust services and assembles a signed
# build/Onda.app (REL-1, REL-2). Signs with the "Developer ID
# Application" identity when the keychain has one, so the designated
# requirement (and with it the TCC grants) survives rebuilds; otherwise
# signs ad hoc. Override with SIGNING_IDENTITY. VERSION and BUILD, when set,
# replace the bundle's CFBundleShortVersionString and CFBundleVersion.
#
# Usage: scripts/bundle-app.sh [debug|release]

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly ROOT
readonly SHELL_DIR="${ROOT}/shell/macos"
readonly BUILD_DIR="${ROOT}/build"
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

swift_common_flags() {
  local configuration="$1"
  local scratch="${SWIFTPM_SCRATCH_PATH:-${SHELL_DIR}/.build}"
  swift_flags=(
    --package-path "${SHELL_DIR}"
    --scratch-path "${scratch}"
    -c "${configuration}"
    --arch arm64
  )
  if [[ -d "${scratch}/checkouts" && -f "${SHELL_DIR}/Package.resolved" ]]; then
    swift_flags+=(--disable-automatic-resolution --skip-update)
  fi
}

# kept out of command substitutions, which would ignore a failed build and
# bundle the previous binary. SwiftPM records the deployment target as the
# SDK version, so newer macOS would run Onda in compatibility mode; record
# the SDK actually used instead.
build_shell() {
  local configuration="$1"
  local minimum
  local sdk
  local sdk_path
  local swift_flags=()
  minimum="$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' \
    "${SHELL_DIR}/Info.plist")"
  sdk="$(xcrun --sdk macosx --show-sdk-version)"
  sdk_path="$(xcrun --sdk macosx --show-sdk-path)"
  swift_common_flags "${configuration}"
  if [[ "${configuration}" == "release" ]]; then
    swift_flags+=(--disable-index-store)
  fi
  SDKROOT="${sdk_path}" swift build "${swift_flags[@]}" \
    -Xlinker -platform_version -Xlinker macos \
    -Xlinker "${minimum}" -Xlinker "${sdk}"
}

shell_bin_dir() {
  local configuration="$1"
  local scratch="${SWIFTPM_SCRATCH_PATH:-${SHELL_DIR}/.build}"
  local candidate="${scratch}/arm64-apple-macosx/${configuration}"
  if [[ -x "${candidate}/Onda" ]]; then
    printf '%s\n' "${candidate}"
    return
  fi
  local sdk_path
  local swift_flags=()
  sdk_path="$(xcrun --sdk macosx --show-sdk-path)"
  swift_common_flags "${configuration}"
  SDKROOT="${sdk_path}" swift build "${swift_flags[@]}" --show-bin-path
}

hash_files() {
  shasum -a 256 "$@" | shasum -a 256 | awk '{ print $1 }'
}

build_desktop() {
  local profile="$1"
  local cache_dir="${BUILD_DIR}/blood-cache/${profile}"
  local cached_lib="${cache_dir}/libOndaDesktop.dylib"
  local stamp_file="${cache_dir}/inputs.sha256"
  local fetch_stamp="${ROOT}/desktop/.blood/package.lock.sha256"
  local lock_sum
  local blood_version
  local inputs_sum
  local flags=()
  local tmp_lib

  export PATH="${PATH}:${HOME}/.blood/bin"
  lock_sum="$(hash_files "${ROOT}/desktop/package.lock")"
  if [[ ! -d "${ROOT}/desktop/.blood/pkgs" \
    || ! -f "${fetch_stamp}" \
    || "$(<"${fetch_stamp}")" != "${lock_sum}" ]]; then
    (cd "${ROOT}/desktop" && blood pkg fetch)
    mkdir -p "${ROOT}/desktop/.blood"
    printf '%s\n' "${lock_sum}" >"${fetch_stamp}"
  fi

  blood_version="$(blood --version)"
  inputs_sum="$(
    {
      printf '%s\n%s\n' "${profile}" "${blood_version}"
      shasum -a 256 "${ROOT}/desktop/package.blood" \
        "${ROOT}/desktop/package.lock" \
        "${ROOT}/desktop/host.c" \
        "${ROOT}"/desktop/*.blood
    } | shasum -a 256 | awk '{ print $1 }'
  )"

  if [[ -f "${cached_lib}" \
    && -f "${stamp_file}" \
    && "$(<"${stamp_file}")" == "${inputs_sum}" ]]; then
    cp "${cached_lib}" "${STAGING}/libOndaDesktop.dylib"
    echo "${cached_lib} up to date (${profile})"
    return
  fi

  if [[ "${profile}" == debug ]]; then
    flags+=(--dev)
  fi
  mkdir -p "${cache_dir}"
  tmp_lib="${cache_dir}/libOndaDesktop.dylib.tmp.$$"
  (
    cd "${ROOT}/desktop"
    blood build onda ${flags[@]+"${flags[@]}"} --emit cdylib -o "${tmp_lib}"
  )
  mv "${tmp_lib}" "${cached_lib}"
  printf '%s\n' "${inputs_sum}" >"${stamp_file}"
  cp "${cached_lib}" "${STAGING}/libOndaDesktop.dylib"
}

compile_icon() {
  local resources="$1"
  local cache_dir="${BUILD_DIR}/icon-cache"
  local cached_icns="${cache_dir}/AppIcon.icns"
  local stamp_file="${cache_dir}/inputs.sha256"
  local inputs_sum
  inputs_sum="$(hash_files "${ROOT}"/assets/AppIcon.appiconset/icon_*.png)"
  if [[ -f "${cached_icns}" \
    && -f "${stamp_file}" \
    && "$(<"${stamp_file}")" == "${inputs_sum}" ]]; then
    cp "${cached_icns}" "${resources}/AppIcon.icns"
    return
  fi
  local iconset="${STAGING}/AppIcon.iconset"
  mkdir -p "${iconset}" "${cache_dir}"
  # the asset catalog's file names already follow the iconset convention
  cp "${ROOT}"/assets/AppIcon.appiconset/icon_*.png "${iconset}/"
  iconutil -c icns "${iconset}" -o "${cache_dir}/AppIcon.tmp.$$.icns"
  mv "${cache_dir}/AppIcon.tmp.$$.icns" "${cached_icns}"
  printf '%s\n' "${inputs_sum}" >"${stamp_file}"
  cp "${cached_icns}" "${resources}/AppIcon.icns"
}

# the media helper's dylib and script (MEDIA-1); the executable finds the
# dylib through @executable_path/../Frameworks
embed_frameworks() {
  local bin_dir="$1"
  local contents="${APP}/Contents"
  local adapter_script="${bin_dir}/MediaRemoteAdapter_MediaRemoteAdapter.bundle"
  adapter_script+="/Contents/Resources/run.pl"
  mkdir -p "${contents}/Frameworks" "${contents}/Resources/MediaRemoteAdapter"
  cp "${STAGING}/libOndaDesktop.dylib" "${contents}/Frameworks/"
  cp "${bin_dir}/libMediaRemoteAdapter.dylib" "${contents}/Frameworks/"
  cp "${adapter_script}" "${contents}/Resources/MediaRemoteAdapter/run.pl"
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
  local bin_dir="$1"
  local contents="${APP}/Contents"
  rm -rf "${APP}"
  mkdir -p "${contents}/MacOS" "${contents}/Resources"
  cp "${bin_dir}/Onda" "${contents}/MacOS/Onda"
  cp "${SHELL_DIR}/Info.plist" "${contents}/Info.plist"
  stamp_version "${contents}/Info.plist"
  printf 'APPL????' >"${contents}/PkgInfo"
  cp "${ROOT}"/assets/sounds/*.m4a "${contents}/Resources/"
  cp "${ROOT}/desktop/LICENSE-Blood.txt" "${contents}/Resources/"
  cp "${ROOT}"/assets/providers/*.svg "${contents}/Resources/"
  compile_icon "${contents}/Resources"
  embed_frameworks "${bin_dir}"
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
  local flags=(--force --options runtime --sign "${identity}")
  local retries=1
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

  build_desktop "${profile}"
  "${ROOT}/scripts/build-ffi.sh" "${profile}"
  build_shell "${profile}"
  local bin_dir
  bin_dir="$(shell_bin_dir "${profile}")"
  assemble "${bin_dir}"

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
