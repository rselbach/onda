# Post-processing (cleanup)

Optional local transcript cleanup using Onda's built-in `Onda Cleanup 68M`
model (English only, ~41 MB), configured on the Post-Processing page.

`Onda Cleanup 68M` runs fully on-device with no API key and no network calls
at inference time. Prove real inference ("Test with Sample Text" and/or
dictation) when changing `onda-cleanup-helper`, `onda-cleanup-local`,
`llama-cpp-2`, or the pinned GGUF manifest — mocked shell-script unit tests
cannot catch GGUF/llama.cpp tensor mismatches or signing/runtime failures.

## Sub-features

- `cln-toggle`: enable toggle; turning it on automatically downloads
  `Onda Cleanup 68M` when not yet on disk; turning it off cancels any in-flight
  download and hides details.
- `cln-local`: inline `Onda Cleanup 68M · English only · ~41 MB` status row,
  download progress bar + "Cancel" (switches toggle back off), "Retry Download"
  on error, "Downloaded" + "Delete Model" (confirmation turns toggle off on
  delete), and real on-device cleanup via `onda-cleanup-helper`
  (`--cleanup-model onda-cleanup-68m`).
- `cln-test`: "Test with Sample Text" button (disabled until downloaded),
  result (`Said:` / `Result:`), and error alert with "Dismiss".
- `cln-overlay`: the pill stays closed during cleanup after release.
  Check that "Used Raw Transcript" notices still appear on fallback.

## How to get to it (user POV)

Main window > Post-Processing.

## Driving with verify-onda

1. Stage `onda-cleanup-68m` (`onda-cleanup-68m-Q4_K_M.gguf`) in
   `target/dev-models/onda-cleanup-68m/` (macOS) or
   `~/.cache/onda-dev-models/onda-cleanup-68m/` (Linux).
2. Launch with `--cleanup-model onda-cleanup-68m --setting postProcessingEnabled=true`
   (plus `--model system-speech` on macOS if only testing Post-Processing).
3. Open Post-Processing: confirm the card shows `Post-process transcripts` on,
   `Onda Cleanup 68M · English only · ~41 MB`, `Downloaded`, `Delete Model`,
   the local privacy caption, and enabled `Test with Sample Text`.
4. Click `Test with Sample Text`: confirm it returns a cleaned transcript
   (no helper exit or load error) and `log RUN_ID` shows `local cleanup finished`.
5. Toggle `Post-process transcripts` off and confirm details hide and
   `onda-cli --data-dir <data> settings get postProcessingEnabled` is `false`.
6. Toggle back on to verify re-display.

## Gotchas

- Without a staged `onda-cleanup-68m` model, dictating with post-processing on
  is safe: Onda delivers the raw transcript and records
  `postProcessingErrorDescription` `"Local Model unavailable"` in history.
- Do not press "Download & Use" unless testing real download behavior or
  running behind Linux's refusing proxy.

## On Linux

The Post-Processing page is identical to macOS (one shared Blood view). Verify
real on-device cleanup with `--cleanup-model onda-cleanup-68m`, and verify
download refusal behavior without a staged model.

Gotchas:

- When enabling post-processing without a staged model, confirm the UI leaves
  `Downloading… 0%` (moves to an error state with `Retry Download` after the
  proxy refuses `huggingface.co`) and that `onda.log` has no `command after
  shutdown` warnings (`doctor` checks this).
