#!/usr/bin/env bash
#
# Builds the Rust core as a static library, generates its Swift bindings, and
# packages both as shell/macos/Generated/OndaFFI.xcframework for SwiftPM.
#
# Usage: scripts/build-ffi.sh [debug|release]

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
readonly ROOT
readonly SHELL_DIR="${ROOT}/shell/macos"
readonly GENERATED_DIR="${SHELL_DIR}/Generated"
readonly SWIFT_OUT="${SHELL_DIR}/Sources/OndaCore/Generated"
readonly TARGET="aarch64-apple-darwin"
# keep the static library's objects, including cc-built C code, at the app's
# minimum macOS (Info.plist LSMinimumSystemVersion)
MACOSX_DEPLOYMENT_TARGET="$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' \
  "${SHELL_DIR}/Info.plist")"
export MACOSX_DEPLOYMENT_TARGET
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

main() {
  local profile="${1:-debug}"
  local cargo_flags=()
  case "${profile}" in
    debug) ;;
    release) cargo_flags+=(--release) ;;
    *)
      echo "usage: $0 [debug|release]" >&2
      exit 2
      ;;
  esac

  local target_root="${CARGO_TARGET_DIR:-${ROOT}/target}"
  local lib_dir="${target_root}/${profile}"
  if [[ -n "${CARGO_BUILD_TARGET:-}" ]]; then
    lib_dir="${target_root}/${CARGO_BUILD_TARGET}/${profile}"
  elif [[ "$(uname -m)" != "arm64" ]]; then
    cargo_flags+=(--target "${TARGET}")
    lib_dir="${target_root}/${TARGET}/${profile}"
  fi
  STAGING="$(mktemp -d)"
  trap cleanup EXIT

  cargo build --locked --manifest-path "${ROOT}/Cargo.toml" -p onda-ffi \
    ${cargo_flags[@]+"${cargo_flags[@]}"}

  local lib_path="${lib_dir}/libonda_ffi.a"
  if [[ -n "${UNIFFI_BINDGEN:-}" && -x "${UNIFFI_BINDGEN}" ]]; then
    "${UNIFFI_BINDGEN}" generate --library "${lib_path}" \
      --language swift --out-dir "${STAGING}"
  else
    # Host codegen tool: runs in milliseconds, so never compile it in --release
    # or with a cross-compile --target flag.
    cargo run --locked --quiet --manifest-path "${ROOT}/Cargo.toml" \
      -p uniffi-bindgen -- \
      generate --library "${lib_path}" \
      --language swift --out-dir "${STAGING}"
  fi

  mkdir -p "${STAGING}/headers" "${SWIFT_OUT}" "${GENERATED_DIR}"
  mv "${STAGING}/onda_ffiFFI.h" "${STAGING}/headers/"
  mv "${STAGING}/onda_ffiFFI.modulemap" "${STAGING}/headers/module.modulemap"
  if ! cmp -s "${STAGING}/onda_ffi.swift" "${SWIFT_OUT}/onda_ffi.swift"; then
    mv "${STAGING}/onda_ffi.swift" "${SWIFT_OUT}/onda_ffi.swift"
  fi

  local xcframework="${GENERATED_DIR}/OndaFFI.xcframework"
  local slice="${xcframework}/macos-arm64"
  if [[ -f "${xcframework}/Info.plist" \
    && -f "${slice}/libonda_ffi.a" \
    && -f "${slice}/Headers/onda_ffiFFI.h" \
    && -f "${slice}/Headers/module.modulemap" ]] \
    && cmp -s "${STAGING}/headers/onda_ffiFFI.h" \
      "${slice}/Headers/onda_ffiFFI.h" \
    && cmp -s "${STAGING}/headers/module.modulemap" \
      "${slice}/Headers/module.modulemap"; then
    if cmp -s "${lib_path}" "${slice}/libonda_ffi.a"; then
      echo "${xcframework} up to date (${profile})"
      return 0
    fi
    cp "${lib_path}" "${slice}/libonda_ffi.a"
    echo "updated ${xcframework} library (${profile})"
  else
    rm -rf "${xcframework}"
    xcodebuild -create-xcframework \
      -library "${lib_path}" \
      -headers "${STAGING}/headers" \
      -output "${xcframework}" >/dev/null
    echo "built ${xcframework} (${profile})"
  fi
}

main "$@"
