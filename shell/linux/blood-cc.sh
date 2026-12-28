#!/usr/bin/env bash
# Build Blood 0.0.25's Linux UI C sources with dbus-1 and wgpu-native flags.
set -euo pipefail
compiler="${CLANG:-clang}"
case "${!#}" in
  */linux/*.c)
    # The dispatcher discovers AT-SPI support by probing <dbus/dbus.h>.
    dbus_flags="$(pkg-config --cflags dbus-1)"
    read -ra includes <<< "${dbus_flags}"
    exec "${compiler}" "${includes[@]}" -DUI_LINUX_HAS_WGPU=1 "$@"
    ;;
  *) exec "${compiler}" "-Wl,-rpath,\$ORIGIN" "$@" ;;
esac
