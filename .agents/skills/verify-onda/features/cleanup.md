# Post-processing (cleanup)

Optional local (`Local Model` / Onda Cleanup 68M), on-device Apple Intelligence,
OpenRouter, Fireworks AI, or DeepSeek cleanup of transcripts, configured on the
Post-Processing page. Fresh installs default to `Local Model`.

- **Local Model (`onda-cleanup-68m`) and Apple Intelligence:** run fully
  on-device with no API key and no network calls. Prove real inference
  ("Test with Sample Text" and/or dictation) when changing
  `onda-cleanup-helper`, `onda-cleanup-local`, `llama-cpp-2`, or the pinned
  GGUF manifest — mocked shell-script unit tests cannot catch GGUF/llama.cpp
  tensor mismatches or signing/runtime failures.
- **Cloud providers (OpenRouter, Fireworks AI, DeepSeek):** verify the UI
  only: no real API key, no requests.

## Sub-features

- `cln-toggle`: enable toggle; details hidden while off.
- `cln-model-row`: clickable "Model" row naming the model and provider,
  with a chevron.
- `cln-model-sheet`: the sheet the Model row opens: provider sidebar with
  a checkmark (`image "In use"`) on the provider in use, the provider's
  name and privacy note, its secure API key field (loading and error
  states) with a "Get a key" link, a searchable model list where one click
  uses a model (checkmark and tint), one "Search or enter a model ID"
  search field that filters the list or offers "Use as model ID", a
  "Refresh Models" icon button, a red line for a failed listing, and a
  footer reading "In use: <model> · <provider>" beside "Done".
- `cln-prompt`: "Prompt" section naming the prompt in use ("Onda default"
  or "Custom prompt") over a three-line preview, and the "Post-processing
  prompt" sheet it opens: editor, "Onda default"/"Custom" badge, status
  line and character count, "What the model receives", "Restore Default",
  "Cancel", "Save". Hidden when `Local Model` is selected (Onda Cleanup uses
  its fixed prompt). One prompt serves every other provider and model.
- `cln-local`: `Local Model` provider row, "Download & Use" (selects Local
  immediately when starting the download), "Delete", and real on-device
  cleanup via `onda-cleanup-helper` (`--cleanup-model onda-cleanup-68m`).
- `cln-test`: Test button, result and error alert.
- `cln-overlay`: the pill stays closed during cleanup after release.
  Check that "Used Raw Transcript" notices still appear on fallback.

## How to get to it (user POV)

Main window > Post-Processing.

## Driving Local Model with verify-onda

1. Stage `onda-cleanup-68m` (`onda-cleanup-68m-Q4_K_M.gguf`) in
   `target/dev-models/onda-cleanup-68m/` (macOS) or
   `~/.cache/onda-dev-models/onda-cleanup-68m/` (Linux).
2. Launch with `--cleanup-model onda-cleanup-68m --setting cleanupProvider='"local"' --setting postProcessingEnabled=true`
   (plus `--model system-speech` on macOS if only testing Post-Processing).
3. Open Post-Processing: confirm `Model` shows `Onda Cleanup 68M · Local Model`
   and the `Prompt` section is hidden.
4. Click `Test with Sample Text`: confirm it returns a cleaned transcript
   (no helper exit or load error) and `log RUN_ID` shows `local cleanup finished`.
5. If switching from an existing cloud provider in the Model sheet, clicking
   `Download & Use` on `Local Model` must select `Local` right away (not
   leave the previous cloud provider active).

## Driving cloud providers with verify-onda

1. Open the main window and select the `Post-Processing` row with
   `llama-cu`. Screenshot the off state.
2. Toggle on; screenshot the details (Model row, Test).
   `onda-cli --data-dir <data> settings get postProcessingEnabled` is `true`.
3. Click the Model row; screenshot the sheet. The model list needs
   network access to `https://openrouter.ai/api/v1/models` (no key is
   sent). Click a listed model: the checkmark moves and `openRouterModel`
   in `<data>/settings.json` shows its ID (`onda-cli settings get` does not
   expose it).
4. Type `greendale/human-being` in the search field and click the "Use as
   model ID" row that appears; it shows
   under "Custom" with the checkmark. Click "Done"; the Model row names it
   and the choice survives switching pages.
5. Click the Prompt row; screenshot the sheet. Replace the editor's text
   with `llama-cu set-value` on `text area "Prompt instructions"`: the
   badge, status, and count follow, and `settings.json` gains no
   `cleanupPrompt` until "Save". "Cancel" and Escape discard the draft. An
   empty or whitespace-only editor shows "Enter a prompt or restore the
   default." in red with "Save" disabled. "Save" closes the sheet, the row
   reads "Custom prompt", and `cleanupPrompt` in `<data>/settings.json`
   holds the text as typed. "Restore Default" then "Save" removes the key.
6. Toggle off again before cleanup.

## Gotchas

- Each provider's API key has its own Keychain account (service
  `com.rselbach.onda`: `openRouterApiKey`, `fireworksApiKey`, `deepseekApiKey`), shared with
  the user's Onda. If one is stored, every
  dictation with post-processing on sends a real request. `doctor` warns and
  `launch --setting postProcessingEnabled=true` refuses when it exists. With
  a key present, verify only the page, toggle it back off, and never dictate
  while it is on.
- Apple Intelligence uses no key and sends nothing off the Mac, so it is
  the one provider a run may dictate with while post-processing is on. It
  appears only on a Mac that can run it; its pane shows a status line when
  it is turned off or still getting ready, and dictation then delivers the
  raw transcript with history note "Apple Intelligence unavailable".
- Fireworks AI lists its models only with its key, so with no key stored its
  sheet shows "Enter your Fireworks AI API key to see its models." in
  secondary text, not red, and only the curated models. That is expected;
  do not add a key to get the list.
- DeepSeek also lists models only with its key. Without one, its pane asks
  for a DeepSeek API key and offers DeepSeek Flash and DeepSeek V4 Pro.
  Selecting a model saves its ID in `deepseekModel`.
- Never press "Get a key": it opens the provider's site in the browser.
- The search field takes `llama-cu set-value`; background `type-text`
  does not reach it.
- Never type a key, paste one, or press Test; never put the field's value in
  evidence.
- With no stored key, dictating with post-processing on is safe: CLN-2
  delivers the raw transcript and the entry's `metadata.json` records
  `postProcessingErrorDescription` "OpenRouter unavailable". Do not add a
  key to exercise cleanup.
- The prompt sheet does not take background mouse clicks or `type-text`;
  press its buttons by element (accessibility press) and edit with
  `set-value`. A fresh `get-ax-state` is needed after the sheet opens, or
  the button ids are stale.
- A saved prompt is sent with every later dictation, so restore the default
  before any run that dictates with post-processing on.
- Request behavior (headers, prompt, guardrails) is covered by Rust tests in
  `crates/onda-cleanup`, not by this skill.

## On Linux

The page offers Local Model (`Onda Cleanup 68M`), OpenRouter, Fireworks AI, and
DeepSeek. Apple Intelligence does not exist on Linux. Verify real on-device
cleanup with `--cleanup-model onda-cleanup-68m`, and verify only the UI and
proxy refusal for cloud providers.

What differs:

- With the switch off the page shows only `Post-process transcripts`. On,
  it adds the `Model` row, the privacy note, the `Prompt` group, and
  `Test with Sample Text`.
- API keys live in the Secret Service, stored with `secret-tool` under the
  attributes `application` and `account`. A run's keyring is its own and
  starts empty, and its application attribute is a scratch id, so a real
  key is out of reach by construction. `doctor` has nothing to warn about.

Driving it:

1. Open Post-Processing with a sidebar `click`, then `ui RUN_ID tree`.
2. `ui RUN_ID press "Post-process transcripts"`. The tree gains the Model
   row, and `postProcessingEnabled` in `<data>/settings.json` is `true`.
3. Turning it on asks OpenRouter for its model list. `requests.log` gains
   `CONNECT openrouter.ai:443`, refused.
4. `exec RUN_ID -- secret-tool search --all account openRouterApiKey`
   lists what the run stored. It prints nothing until a key is saved.

Gotchas:

- Use `sk-greendale-human-being` when a field needs a key. Every request
  with it is refused, so successful cloud cleanup and a real model list are out of
  reach in a run.
- `ui tree` never prints a password field. Keep keys out of screenshots
  too.
- A link that Onda asks the desktop to open lands in `opened.log`. No
  browser starts.
- When testing `Local Model` (`Download & Use` or enabling post-processing
  without a staged model), confirm the UI leaves `Downloading... 0%` (e.g.
  moves to an error state after the proxy refuses `huggingface.co`) and that
  `onda.log` has no `command after shutdown` warnings (`doctor` checks this).
- Request behavior is covered by the Rust tests in `crates/onda-cleanup`.
