#!/usr/bin/env bash
# Blood 0.0.22's Linux UI emits ELF dependency records using GNU asm.
# Limit that language extension to the locked UI package's C sources.
set -euo pipefail
compiler="${CLANG:-clang}"
case "${!#}" in
  */linux/*.c)
    # The dispatcher discovers AT-SPI support by probing <dbus/dbus.h>.
    dbus_flags="$(pkg-config --cflags dbus-1)"
    read -ra includes <<< "${dbus_flags}"
    exec "${compiler}" "${includes[@]}" -DUI_LINUX_HAS_WGPU=1 \
      "${@/-fno-gnu-inline-asm/-fgnu-inline-asm}"
    ;;
  *) exec "${compiler}" "-Wl,-rpath,\$ORIGIN" "$@" ;;
esac
