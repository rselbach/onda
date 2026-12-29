#!/usr/bin/env bash
# Build Blood 0.0.26's Linux UI C sources with dbus-1 and wgpu-native flags,
# and wrap wgpuCreateInstance on the shared-library link (blood#2324).
set -euo pipefail

is_shared_link() {
  local has_shared=false
  local arg
  for arg in "$@"; do
    case "${arg}" in
      -c) return 1 ;;
      -shared) has_shared=true ;;
    esac
  done
  [[ "${has_shared}" == true ]]
}

main() {
  local compiler="${CLANG:-clang}"
  local last=""
  if (( $# > 0 )); then
    last="${!#}"
  fi
  case "${last}" in
    */linux/*.c)
      # The dispatcher discovers AT-SPI support by probing <dbus/dbus.h>.
      local dbus_flags
      dbus_flags="$(pkg-config --cflags dbus-1)"
      local -a includes
      read -ra includes <<< "${dbus_flags}"
      exec "${compiler}" "${includes[@]}" -DUI_LINUX_HAS_WGPU=1 "$@"
      ;;
  esac

  if is_shared_link "$@"; then
    local -a link_args=("-Wl,-rpath,\$ORIGIN")
    if [[ -n "${ONDA_WGPU_WRAP_OBJ:-}" ]]; then
      link_args+=(
        "-Wl,--wrap=wgpuCreateInstance"
        "${ONDA_WGPU_WRAP_OBJ}"
      )
    fi
    exec "${compiler}" "${link_args[@]}" "$@"
  fi

  exec "${compiler}" "-Wl,-rpath,\$ORIGIN" "$@"
}

main "$@"
