# pic

A small Omarchy-themed picture and video slideshow: one window, one folder, a new
picture or film every couple of minutes, and a couple of keys to nudge it along.

## What it does

- Shows pictures and videos from a local folder, one at a time, letterboxed
  (fit) or filling the window (cover). Videos play with their original sound;
  the speaker button (or **M**) mutes and unmutes them.
- Changes picture every 2½ minutes by default (`--interval` or `+`/`-` changes
  it: 30s, 1m, 2m, 3m, 5m, 10m; any 5–3600 s value is accepted on the command
  line and in the config file).
- **‹** / **›** in the footer, and the edge arrows with **F1**, step through
  the folder; the slideshow wraps around at both ends. Scroll the mouse wheel
  over the picture to go previous (up) or next (down).
- **Space** or **Esc** pauses or resumes the timer or the current video;
  stepping by hand still works while paused.
- **Subfolders** in the footer, or **R**, includes or excludes nested folders
  and rescans immediately. The choice is saved in the config.
- **Delete (SUPPR)** or **Enter** opens a centered confirmation dialog before
  deleting the current picture or video; press either key again or click
  **Delete** to confirm.
  **Cancel**, clicking outside, Escape, navigation, or a five-second timeout
  dismisses the dialog.
- **F** toggles fit/cover, **H** hides every bit of chrome for a bare picture,
  **q** quits.
- Remembers the folder, interval, play state and the last picture shown, and
  resumes there next time.
- Follows the active Omarchy palette live (it watches the same theme files as
  `todos`), and picks up added or removed pictures without a restart.
- Works on PNG, JPEG, GIF, BMP, TIFF, WebP, ICO, QOI, PNM and TGA files
  (whatever the `image` crate was built with), plus MP4, MOV, M4V, WebM, MKV,
  3GP, MPG and MPEG videos through mpv/FFmpeg. Videos larger than 100 MB are skipped.

Media are scanned in natural order (`pic1.png`, `pic2.png`, …, `pic10.png`),
skipping hidden files, unsupported file types, and videos over 100 MB. Settings
live in `~/.config/pic/config.json` (override with `$PIC_CONFIG`). A second
instance refuses to start while one is running.

## Build and test

Rust 1.95 or newer is required.

```sh
./bin/build
./bin/test
```

Or run directly (the `--offline` flag is only needed when there is no network
for cargo):

```sh
cargo run --release --offline -- ~/Pictures
```

The test suite covers settings round trips and clamping, natural-order
scanning, stepping/wrapping, the timer and pause, interval cycling, rescanning
after folder changes, photo decoding, argument parsing, and the real Slint
window callbacks and keyboard shortcuts using the headless testing backend.

## Install on Omarchy

From this directory on the Omarchy machine:

```sh
./bin/install
```

This installs the release binary, desktop entry and icon under `~/.local`;
`pic` then shows up in the app launcher (`Graphics`/`Photography`).

To also start `pic` at login:

```sh
./bin/install --autostart
```

Same guarded edit as `todos`: the hybrid autostart file is backed up, one
`o.launch_on_start` line is added if it is not already there, and the file is
restored if Hyprland validation fails.

## Usage

```sh
pic                      # saved folder, or ~/Pictures the first time
pic ~/Pictures/wallpapers
pic --interval 180       # 3 minutes
```

## Shortcuts

| Key | Action |
| --- | --- |
| Left / Right (P / N) | previous / next picture or video |
| Mouse wheel over picture | wheel up: previous; wheel down: next |
| Delete / SUPPR / Enter, twice | open/confirm deletion in the centered dialog |
| Space / Esc | play / pause the timer or current video |
| R | include / exclude subfolders |
| M (video only) | mute / unmute video sound |
| F | fit (letterbox) ↔ cover (crop) |
| + / = | longer interval (cycles 30s → 1m → 2m → 3m → 5m → 10m) |
| - / _ | shorter interval (cycles back) |
| F1 | caption strip at the bottom, with the edge arrows |
| H | hide / show the header, footer and edge arrows |
| q (also Ctrl+Q / Ctrl+W) | quit |

## Layout

- `src/ui.slint` — the window: header (name, folder, position), media stage,
  footer bar (play, prev, next, mute for videos, interval, progress,
  subfolders, fit, caption strip toggle) and the keyboard surface.
- `src/main.rs` — the Slint window, callbacks, theme and folder watchers, the
  decode worker and the 50 ms timer.
- `src/playback.rs` — slideshow position/timer/settings logic and CLI parsing.
- `src/decode.rs` — decode a picture file into plain RGBA pixels off the UI
  thread.
- `src/library.rs` — folder scanning, media formats, size filtering and natural ordering.
- `src/video.rs` — ffprobe inspection and synchronized mpv frame/audio playback.
- `src/config.rs` — config file model, defaults and atomic writes.
- `src/theme.rs` — Omarchy `colors.toml` palette loader (shared with `todos`).

More notes in `docs/DESIGN.md`, `docs/OMARCHY.md` and `docs/TESTING.md`.
