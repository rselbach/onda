# Onboarding

The wizard goes from Welcome to Language, Permissions, Hotkey and Ready.
Leaving Language starts any required download. Manual model selection lives
in Speech settings.

## Sub-features

- `onb-auto-open`: appears 750 ms after launch while onboarding is pending
  (ONB-13); tray label `Onda, finish setup to dictate`.
- `onb-welcome`: "Welcome to Onda", "On-device dictation for any app.",
  `Get Started`.
- `onb-language`: search, Show All / Popular Only, selection sets the
  recommended model (ONB-4, ONB-5).
- `onb-permissions`: Microphone and Typing Access cards, "Use the clipboard
  instead" (ONB-6).
- `onb-hotkey`: preset cards and the "Another shortcut" recorder (ONB-7).
- `onb-download-strip`: while the selected model downloads, every later
  step's footer shows "Downloading <model>... N%" over a thin bar (ONB-1).
  Reaching Ready mid-download loads the model once the download ends.
- `onb-ready`: while the model downloads or loads, check that there is no
  success checkmark or Try It box. Both appear once the model is ready.
  `Finish Setup` closes the wizard in either state and opens the main
  window (ONB-9, ONB-10).
- `onb-abandon`: closing early keeps first-run pending (ONB-11).
- `onb-run-again`: Getting Started "Run Setup Again" reopens it.

## How to get to it (user POV)

First launch, or Getting Started > "Run Setup Again".

## Driving it with verify-onda

1. Use `launch RUN_ID --fresh --model parakeet-unified` for offline English
   setup or `launch RUN_ID --fresh` to check download progress. Continue
   from Language and verify that Permissions opens directly.
2. `sleep 2`, `screenshot RUN_ID onboarding-welcome --window onboarding`,
   `menu RUN_ID list` (header `Finish Setup to Dictate`).
3. `llama-cu get-app com.rselbach.onda`, `get-ax-state`: window
   `"Set Up Onda"`, `button "Get Started"`. Click it, screenshot each step,
   and continue with the named buttons (`Continue`, `Back`,
   `Finish Setup`).
4. Ready step: focus the Try It box with `llama-cu click`, then dictate with
   `hotkey RUN_ID hold` + `say`; screenshot the box with the text.
5. After `Finish Setup`: the onboarding window closes, the main window
   opens, `wait-ready` succeeds, and the app log confirms the expected
   model loaded. An implicit default may have no explicit `selectedModel`
   setting.
6. Abandon: close the window on an early step with `llama-cu` (`close
   button`). The tray label stays `Onda, finish setup to dictate` and
   `ls <data>/Models` shows no download started. The helper cannot relaunch
   the same data dir, so the "shows again at next launch" half of ONB-11 is
   out of reach.

## Gotchas

- Permissions show as granted: TCC grants belong to the real bundle id.
  The denied and never-asked paths cannot be produced without changing the
  user's grants; do not reset them (`tccutil`) without explicit permission.
- Picking English should select `parakeet-unified`. To verify the selection
  independently of the staged model, pick another language first, then
  English. Check `selectedModel` before continuing.
- The Hotkey step saves and re-registers immediately; picking a lone
  modifier changes which `verify-onda hotkey` gesture works.

## On Linux

Linux only shows Permissions when the platform requires a grant, such as
Wayland paste access. Otherwise Language leads directly to Hotkey.

Driving it:

1. `launch RUN_ID --fresh --show-window --model parakeet-unified`. Skip
   `wait-ready`. Confirm `wait-window RUN_ID main --gone` so a foreground
   first launch does not open the main window alongside setup.
2. `status RUN_ID` reads `Onda, finish setup to dictate` with the icon
   `dialog-warning-symbolic`, and `menu RUN_ID list` starts with
   `[Finish Setup to Dictate]`.
3. `wait-window RUN_ID onboarding`, then
   `screenshot RUN_ID onboarding-welcome --window onboarding`. Check for
   a border and a visible **Close** button. Use `click RUN_ID X Y` at its
   position. Confirm `wait-window RUN_ID onboarding --gone` and
   `wait-window RUN_ID main --gone`, then `ctl RUN_ID quit`,
   `relaunch RUN_ID --show-window` and `doctor RUN_ID`. Welcome should
   return without the main window because closing early leaves setup
   pending.
4. Click **Get Started**, select a language and click **Continue**. Check
   that **Close** stays visible as the step changes.
5. On Hotkey, focus the wizard using its current window ID with
   `exec RUN_ID -- xdotool windowfocus ID`. Click **Record Shortcut**,
   then `key RUN_ID Escape`. Only recording should stop. Record again and
   send `key RUN_ID ctrl+alt+g`. Verify the key in `settings.json`.
6. Continue to Ready, wait for `wait-ready RUN_ID`, and click the test
   field. Use `hotkey RUN_ID hold 14 ctrl+alt+g` with `say` as in
   [Dictation and hotkeys](dictation-hotkeys.md). Check the field and
   history. The registration log alone only proves the request was queued.
7. Click **Finish Setup** and verify `wait-window RUN_ID onboarding --gone`,
   `wait-window RUN_ID main`, and `onboardingCompleted` is true in
   `settings.json`.

Gotchas:

- The proxy blocks speech downloads. Link the recommended model with
  `--model` for a successful setup. With no model, verify the final step
  offers recovery and never claims dictation is ready.
- A language row and a hotkey preset are list rows, so they need `click`
  with a position read from a screenshot.
