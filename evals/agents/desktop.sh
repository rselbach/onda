# Fake the macOS boundaries for the real verify-onda command dispatcher.
# PATH contains only the utilities the fixtures need.
build_app() { touch built; }
running_pids() { return 0; }
live_pid() { printf '42\n'; }
ditto() { mkdir -p "$2/Contents/MacOS"; touch "$2/Contents/MacOS/Onda"; }
codesign() { return 0; }
sha256_of() { printf 'fake\n'; }
open() { printf 'opened\n'; exit 0; }
sleep() { return 0; }
uname() { printf 'Darwin\n'; }

driver() {
  printf '%s\n' "$*" >>calls
  case "$1" in
    windows) printf '7\t0\t0\t0\t900\t600\t1.00\tGeneral\n' ;;
    tray | menu)
      if [[ "${DESKTOP}" == denied ]]; then
        echo 'onda-driver: this process needs Accessibility permission' >&2
        return 1
      fi
      if [[ "${DESKTOP}" == missing ]] ||
        [[ "${DESKTOP}" == starting && ! -f polled ]]; then
        touch polled
        echo 'onda-driver: PID 42 has no status item' >&2
        return 1
      fi
      if [[ "$1" == tray ]]; then
        echo 'Onda, finish setup to dictate'
      else
        printf '%s\n' "$*" >>dispatched
      fi
      ;;
    *) exit 90 ;;
  esac
}

screencapture() {
  [[ "${DESKTOP}" != failed ]] || return 1
  printf 'new take' >"${!#}"
}
