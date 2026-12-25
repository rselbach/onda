# Onda

Onda dictates into the active app on macOS and Linux.

The [Blood desktop](desktop/main.blood) owns the windows and rendering.
The [shared Blood core](crates/onda-domain/blood) handles shortcut gestures,
session decisions, transcript processing, provider requests, settings defaults,
history retention, model selection and progress. The Rust host passes snapshots
and borrowed buffers through a C ABI. It runs the audio and inference workers,
performs network and disk I/O, and applies the actions Blood returns.
AppKit and GTK handle platform services such as the tray, permissions and
secure input.

Install [Blood 0.0.22](https://github.com/anomalyco/blood/releases/tag/v0.0.22)
and put `blood` on PATH for all builds, including Cargo and the CLI.
For Linux, follow the [Linux build instructions](shell/linux/README.md#build).
The steps below are for macOS.

## Requirements

- macOS 26 or later on Apple Silicon (arm64 only)
- Rust stable 1.99 or later (`rustup`), with `rustfmt` and `clippy`
- Xcode 27
- [SwiftFormat](https://github.com/nicklockwood/SwiftFormat) for the Swift
  format check

## Build and run

```sh
scripts/bundle-app.sh            # debug build of build/Onda.app
scripts/bundle-app.sh release    # release build
open build/Onda.app
```

`bundle-app.sh` signs with the keychain's "Developer ID Application" identity
when there is one, so macOS privacy grants survive rebuilds; otherwise it
signs ad hoc. Set `SIGNING_IDENTITY` to override it (`-` for ad hoc).

To run against a scratch data folder instead of
`~/Library/Application Support/Onda`, set `ONDA_DATA_DIR`. Such runs also skip
background update checks:

```sh
ONDA_DATA_DIR="$(mktemp -d)" build/Onda.app/Contents/MacOS/Onda
```

The CLI exercises the core without the app (devices, recording, models,
transcription, dictation, settings). `--data-dir` selects the data folder:

```sh
cargo run -p onda-cli -- --help
cargo run -p onda-cli -- --data-dir /tmp/onda models list
```

## Test

These are the checks CI runs on every pull request and on `main`:

```sh
(cd desktop && blood pkg fetch && blood check && blood test)
(cd crates/onda-domain/blood && blood check && blood test)
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
swiftformat --lint .
scripts/build-ffi.sh debug && swift build --package-path shell/macos --arch arm64
SIGNING_IDENTITY=- scripts/bundle-app.sh release
```

### Faster local iteration

- Scope Rust test runs to the crate under edit (`cargo test -p <crate>`)
  during iteration, and pass `--lib --tests --bins` to skip empty doctest
  targets when running `--workspace`.
- Keep one shared Cargo target/build directory instead of setting per-task
  `CARGO_TARGET_DIR` paths, which trigger cold workspace rebuilds and CPU/RAM
  contention across concurrent sessions.
- Once `shell/macos/.build/checkouts` exists, pass
  `--disable-automatic-resolution --skip-update` to `swift test` to avoid
  package-resolution overhead on every run.
