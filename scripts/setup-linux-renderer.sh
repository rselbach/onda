#!/usr/bin/env bash
# Install the SDK used by Blood's Linux UI in its standard include path.
set -euo pipefail

main() {
  local arch digest
  arch="$(uname -m)"
  case "${arch}" in
    aarch64) digest=015fcdf1dbae82e614a783cc38017e5399ae0927a889fe9b69c9b664bc61b47a ;;
    x86_64) digest=95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a ;;
    *) echo "Unsupported Linux architecture: ${arch}" >&2; return 1 ;;
  esac
  work="$(mktemp -d)"
  trap 'rm -rf "${work}"' EXIT
  local archive="${work}/wgpu.zip"
  curl -fsSL --retry 3 -o "${archive}" \
    "https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-${arch}-release.zip"
  echo "${digest}  ${archive}" | sha256sum -c -
  unzip -q "${archive}" 'include/webgpu/*.h' 'lib/libwgpu_native.so' -d "${work}"
  local installer=(install)
  if (( EUID != 0 )); then installer=(sudo install); fi
  "${installer[@]}" -Dm644 -t /usr/local/include/webgpu "${work}"/include/webgpu/*.h
  "${installer[@]}" -Dm755 "${work}/lib/libwgpu_native.so" /usr/local/lib/libwgpu_native.so
}

main "$@"
