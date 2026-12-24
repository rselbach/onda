#!/usr/bin/env bash
# Install the release archive for the current user or into a chosen prefix.
set -euo pipefail

main() {
  if (( $# > 1 )); then
    echo "usage: $0 [prefix (default: ~/.local)]" >&2
    return 2
  fi
  local source prefix data file relative
  source="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  prefix="${1:-${HOME}/.local}"
  data="${prefix}/share"
  if (( $# == 0 )); then
    data="${XDG_DATA_HOME:-${data}}"
  fi
  mkdir -p "${prefix}/bin" "${prefix}/lib/onda" "${data}"
  # Rename executable files so upgrades also work while Onda is running.
  for file in libgtk4-layer-shell.so.0 libOndaDesktop.so libwgpu_native.so; do
    install -m755 "${source}/lib/onda/${file}" "${prefix}/lib/onda/${file}.next"
    mv "${prefix}/lib/onda/${file}.next" "${prefix}/lib/onda/${file}"
  done
  install -m644 "${source}/lib/onda/package-kind" \
    "${prefix}/lib/onda/package-kind"
  install -m755 "${source}/bin/onda" "${prefix}/bin/onda.next"
  mv "${prefix}/bin/onda.next" "${prefix}/bin/onda"
  while IFS= read -r -d '' file; do
    relative="${file#"${source}/share/"}"
    install -Dm644 "${file}" "${data}/${relative}"
  done < <(find "${source}/share" -type f -print0)
  if command -v update-desktop-database >/dev/null; then
    update-desktop-database "${data}/applications" || true
  fi
  if command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -f -t "${data}/icons/hicolor" || true
  fi
  echo "Installed ${prefix}/bin/onda; ensure ${prefix}/bin is in PATH."
  echo "Restart Onda to use the new version."
}

main "$@"
