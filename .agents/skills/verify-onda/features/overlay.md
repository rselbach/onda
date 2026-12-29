# Recording and download overlays

The recording pill grows inside a transparent 420x106 window at the bottom
center of the screen with the pointer. Downloads use the same window.

## Sub-features

- `ovl-waveform`: five coral bars, clock and cancel button (OVL-6..8).
- `ovl-preview`: two lines roll upward beside the waveform (OVL-9).
- `ovl-processing`: the recording pill closes on release (OVL-10).
- `ovl-silent-mic`: "No sound from <device>" warning.
- `ovl-notice`: 4 s red-triangle notice, e.g. "Still Transcribing" (OVL-12..14).
- `ovl-no-focus-steal`: the target app stays frontmost (OVL-3).
- `ovl-download`: progress line and bar, Hide button (OVL-16..19).

## How to get to it (user POV)

Start a dictation; the overlay appears once the provisional 300 ms passes.
The download overlay appears while a model downloads or loads outside a
session (for example right after launch with a fresh binary).

## Driving it with verify-onda

- Recording and preview: launch with `--model parakeet-unified` and use the
  hold recipe from [dictation-hotkeys.md](./dictation-hotkeys.md). Allow
  enough time to speak several sentences about Greendale. Take
  `screenshot RUN_ID overlay-recording --window overlay` before speech and
  twice as the text wraps. Check that the newest words are visible without
  ellipses, the preceding line dims and the bottom edge stays put.
- Processing: check `windows RUN_ID` immediately after release and during
  on-device cleanup. The pill should disappear while the tray still shows
  transcription in progress. Confirm delivery with `textedit RUN_ID read`.
  A notice can still appear, and a manual retry shows its own progress.
- Cancel button: during a Toggle session, `verify-onda windows RUN_ID`
  lists the overlay (layer 3) with its global `x`/`y` in points. The circled
  X is at `x+258, y+84` before speech, `x+394, y+84` with one line and
  `x+394, y+73` with two. Check the current state before using
  `verify-onda click RUN_ID X Y`. Expect no text or history entry.
- Focus: after the dictation, `textedit RUN_ID read` proves the text reached
  TextEdit, so the overlay did not take focus.
- Download overlay: launch with a fresh build (`launch` without `--reuse`
  after a code change) and screenshot `--window overlay` during the load, or
  see [models-downloads.md](./models-downloads.md).

## Gotchas

- The overlay is on screen only during a session or load; `screenshot`
  retries for 3 s and then lists the PID's windows on stderr.
- It follows the pointer's screen. Leave the pointer on the main display.
- Only Parakeet Unified provides live previews. CPU inference needs at
  least four CPUs for preview. Other models keep the compact pill.

## On Linux

In a run the overlay is the X11 window `Onda Dictation`.

Driving it:

- Use `wait-window RUN_ID overlay` and `screenshot RUN_ID NAME --window overlay`
  during recording. After stop, check `wait-window RUN_ID overlay --gone`.
  Wait for `wait-ready RUN_ID` separately before checking delivery.
- Preview: `launch RUN_ID --model parakeet-unified`, `ctl RUN_ID start`,
  `say RUN_ID &`, and a screenshot 7 s into the recording. The overlay
  shows the words so far beside the waveform, and `log RUN_ID` has
  `preview decode` lines with `chars=` above zero.
- Cancel button: use `windows RUN_ID` and the same offsets as on macOS.
  Verify that `click RUN_ID X Y` ends the session without text or history.
- Focus: `target RUN_ID read` after a dictation proves the text reached the
  target, so the overlay took no focus.
- Download overlay: open Speech with a sidebar `click` and click
  `Download & Use` from the screenshot. The
  overlay and the tray show `preparing speech model, 0 percent` while Onda
  retries, `requests.log` gains `CONNECT huggingface.co:443`, and nothing
  is written under `<data>/Models`. That is as far as a run goes.

Gotchas:

- Blood keeps AT-SPI disabled on Linux (`UI_LINUX_A11Y_ENABLED = 0`), so
  `ui tree` sees nothing of the overlay. Proof is the screenshot, the window
  list, and the log.
- On Wayland the overlay is a layer-shell surface. A run cannot prove it.
