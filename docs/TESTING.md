# Testing and verification

## Automated tests

Run:

```sh
./bin/test
```

or `./bin/check`, which also runs `cargo fmt --check` and
`cargo clippy --all-targets -D warnings`.

The suite currently covers:

- Config defaults (150 s, 2½ minutes, autoplay on, not recursive), JSON round
  trips, clamping of out-of-range intervals, malformed JSON, the override
  path, and one-time migration of legacy settings without overwriting newer
  settings.
- Natural-order folder scanning, hidden-file and non-media skipping, HEIC/HEIF
  inclusion, phone video formats, the 100 MB video limit, top-level-only unless recursive,
  nested-media rescanning through the Subfolders toggle, and missing folders.
- Omarchy palette parsing, quoted/bare/commented values, light/dark
  detection and fallbacks (same tests as `todos`).
- Stepping forward/back and wrapping, single-picture no-ops.
- The timer: 150 s until the first change, progress reset, pause holding the
  picture and zeroing the progress, single picture not looping.
- Interval cycling in both directions (`+`/`-`) and `mmss` formatting.
- Saving and resuming the same picture and interval; rescan staying on the
  current picture or clamping when it is deleted.
- Combined folder roots, overlapping-root deduplication, absolute resume paths,
  favourites across roots, and browser navigation/marking/cancellation through
  the real Slint window.
- Immediate Delete/SUPPR/Enter deletion, the Undo button and **U** shortcut,
  single-step/no-clobber restoration, favourite-flag restoration, and undo after navigation.
  Deletion and rotation keep the last good frame while the next one decodes;
  loading does not display a second filename, and deleting the final item shows
  the empty state.
- Empty folders: `0 / 0`, "No pictures or videos in …" caption, `· empty`
  folder text.
- CLI parsing: folder, `--interval`/`-i`, `--help`, bounds, unknown options.
- PNG decoding to RGBA and error messages that name the broken file.
- The real Slint window (headless testing backend): button callbacks move
  between pictures and save the config; play, interval cycling, fit, hints and
  veil callbacks; keyboard shortcuts (`Right`, `Left`, `Space`, `F1`) after
  startup focus; **Up/Down** change folders alphabetically and show the first
  picture; **S** toggles subfolders; **R** rotates a real PNG, overwrites it
  atomically when possible, falls back to a copy otherwise, and saves `last`; the top
  filename follows navigation; Escape toggles playback without quitting; both
  Super keys ignored without quitting; Ctrl+Q/Ctrl+W quit
  with letter and control-character event forms; mouse-wheel navigation in both
  directions; the empty-folder caption; and the video mute callback.
- ffprobe stream parsing and newest-frame selection, including ignoring
  non-frame files and waiting for a complete JPEG end marker.
- Favourites for photos and videos, persistence, filtering, empty favourites
  mode, unfavouriting, deletion cleanup, and the **F**/**Shift+F**/**I** shortcuts
  through the real Slint window-event path.

## Combined-folder manual checks

Use two temporary folders with different images. Start `pics` in the first,
press **O**, mark a folder in the second with **Space**, and press **Enter**.
The position count should include both roots, the current image should remain
active, and `config.json` should contain both absolute roots. Restart and check
that the same folders and `last` image resume. Reopen **O**, mark a folder, and
press **Escape**; the roots and current image must remain unchanged.

This flow was verified in an isolated live window on 2026-12-28: adding a
second root saved both absolute paths, a new image in that root appeared as
slide **2 / 2**, and cancelling a later marked browser session changed nothing.

## HEIC manual checks

Run `pics` against a folder containing an iPhone HEIC photo. It should appear in
the folder count and decode without requiring `libheif`; malformed HEIC files
should report the path instead of opening a window with a broken image.

## Video manual checks

Generate a small phone-like MP4 with an audio track, then run `pics` against a
folder containing it and an image. The video should show frames, play sound by
default, and advance to the image when it ends. The speaker button and **M**
toggle mpv's `mute` property; **Space** or **Esc** toggles `pause`. A file larger than
100 MB is absent from the folder scan.

For a headless audio-device test, set `PICS_MPV_AO=null`; this disables mpv's
audio output without changing the video path. The live verification on this
machine confirmed MP4 frame output, mute state changes, default audio startup,
and advancement from `a.mp4` to `b.png`.

## Manual checks in the live session

With `WAYLAND_DISPLAY=wayland-1` and the session active:

```sh
PICS_CONFIG=/tmp/opencode/pics-test/config.json ./target/release/pics --interval 300 ~/Pictures &
hyprctl clients -j          # shows class "pics"
grim -g "<x,y w x h>" shot.png
wtype -k Right              # next; config.json "last" changes
wtype -k space              # pause; "autoplay": false
wtype -k Escape             # pauses/resumes (q quits; also Ctrl+Q/Ctrl+W)
wtype -k s                  # toggle subfolders
wtype -k r                  # rotate current picture (use a temp folder)
wtype -k f                  # favourite / unfavourite current media
wtype -M shift -k f         # favourites-only (physical Shift+F is more reliable)
wtype -k i                  # fit / cover
wtype -k o                  # open folder browser
wtype -k Down               # move browser cursor
wtype -k space              # mark highlighted folder
wtype -k Return             # add marked folders, or open when none are marked
wtype -k Escape             # cancel browser (playback toggle when closed)
```

Notes from the live run:

- Keys go through `wtype`'s virtual keyboard. Plain and named keys (`Right`,
  `Left`, `Space`, `F1`, `f`, `h`, `+`, `=`, `q`, `Escape`) worked. With a held
  modifier (`wtype -M ctrl -k w`) the letter arrived with all modifier flags
  false. That ambiguous form cannot safely implement Ctrl+W because Slint uses
  the same `\u{17}` code for Super; use a physical keyboard to test Ctrl+W, or
  quit with `q`. Headless tests cover Ctrl+Q/Ctrl+W with explicit Ctrl
  modifier state and verify that Super alone does not quit. Escape is covered by
  the headless playback test and does not quit. **Shift+F** is covered by the
  headless test with an explicit Shift modifier; virtual-keyboard modifier
  reporting can be unreliable live.
- The window is tiled by Hyprland; at a narrow width (558 px) the header,
  picture and footer still fit.
- `grim` writes at the compositor's scale (1.25 here); screenshots were
  checked by sampling pixels (background, bar, accent, caption strip, edge
  arrows) rather than by eye.
