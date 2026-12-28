# pics

<p align="center">
  <img src="share/pics.svg" width="72" alt="pics icon" />
</p>

**A tiny, keyboard-first picture and video slideshow for Omarchy.**

`pics` shows one or more local folders in one lightweight [Slint](https://slint.dev/) window.
Images advance on a configurable timer; videos play with their original sound and
advance when they finish. Everything stays on your machine—no uploads, accounts,
or cloud services.

## Features

- **Pictures and videos** in natural order, with optional subfolder scanning.
- **Multiple folders**: **O** opens an in-window folder browser; mark folders
  with **Space** and press **Enter** to combine them into one slideshow.
- **Keyboard and mouse control**: arrows, mouse wheel, play/pause, fit/cover,
  interval controls, and a distraction-free chrome toggle.
- **Image rotation**: **R** rotates 90° and overwrites when possible, otherwise saves a PNG copy.
- **Favourites**: **F** flags the current photo or video; its filename gets a yellow star. **Shift+F** toggles a favourites-only slideshow.
- **Video with sound** through mpv and FFmpeg, with a speaker button and **M**
  mute shortcut.
- **Immediate deletion with Undo**: **Delete/SUPPR** or **Enter** removes the
  current media; the **Undo** button or **U** restores the most recently deleted item.
- **Omarchy theme support**: follows the active palette and updates live.
- **Saved settings**: folders, interval, play state, recursive scanning, favourites,
  favourites-only mode, and the last shown item are restored on launch.
- **Protections**: hidden files and unsupported files are skipped, videos over
  **100 MB** are excluded, and a second instance is refused while one is running.

## Quick start

Requirements: Rust 1.95 or newer. Video playback also requires `mpv`,
`ffprobe`, and `ffmpeg` on `PATH`.

```sh
./bin/build
./target/release/pics ~/Pictures
```

Or run directly with Cargo:

```sh
cargo run --release -- ~/Pictures
```

Useful options:

```sh
pics                      # saved folders, or ~/Pictures initially
pics ~/Pictures/wallpapers
pics --interval 180       # three minutes between pictures
```

## Controls

| Input | Action |
| --- | --- |
| **Left / Right** or **P / N** | Previous / next picture or video |
| **Up / Down** | Previous / next folder alphabetically; show its first picture |
| **Mouse wheel over media** | Wheel up: previous; wheel down: next |
| **Space / Esc** | Play or pause the timer or current video |
| **M** | Mute / unmute the current video |
| **S** | Include / exclude subfolders and rescan |
| **R** | Rotate the current picture +90° (overwrite when possible) |
| **F** | Favourite / unfavourite the current photo or video |
| **Shift+F** | Favourites-only slideshow on / off |
| **I** | Fit (letterbox) ↔ cover (crop) |
| **O** | Open the in-window folder browser |
| **Delete / SUPPR / Enter** | Delete the current photo or video immediately |
| **U** or **Undo (U)** button | Restore the most recently deleted item |
| **+ / =** | Longer picture interval |
| **- / _** | Shorter picture interval |
| **F1** | Show the caption strip and edge arrows |
| **H** | Hide / show the window chrome |
| **q**, **Ctrl+Q**, or **Ctrl+W** | Quit |

Folder navigation wraps at the ends and enables **Subfolders** when needed. It
shows the first picture in each destination folder; a separate remembered image
per folder is not saved yet.

Press **O** to browse folders without leaving the pics window. **Right** or
**Enter** enters the highlighted folder, **Left/Backspace** goes up, and **Esc**
cancels. **Space** marks or unmarks a folder and advances the cursor; marks stay
active while browsing to other folders. **Enter** (or **Add**) combines all
marked folders with the current slideshow and saves the selection. With no
marks, **Enter** simply opens the highlighted folder. Overlapping roots do not
duplicate media.

Favourites are saved as paths in the settings file, so they stay associated with
the correct folder when another folder is opened. A favourite filename is shown
with a yellow `★`; **Shift+F** shows only favourites, and pressing it again
restores all media. If there are no favourites in the current folder, the
favourites-only view explains how to return to all media.

Deletion is immediate. After deleting an item, the bottom strip offers **Undo (U)**;
undo restores the file and its favourite flag and selects it when visible. Only the
most recent deletion can be undone, and undo lasts for the current app session.
Rotation replaces the original atomically when its format can be re-encoded. If
that is not possible, it creates `name.rotated.png` (or `name.rotated-2.png`,
etc.) beside the original and makes the copy active. A failed overwrite does not
destroy the original. Videos cannot be rotated. The current filename is shown
centered in the top header line.

## Supported media

- **Images:** PNG, JPEG, HEIC/HEIF, GIF, BMP, TIFF, WebP, ICO, QOI, PNM, TGA,
  and other formats supported by the Rust `image` crate.
- **Videos:** MP4, MOV, M4V, WebM, MKV, 3GP, MPG, and MPEG through mpv/FFmpeg.
- Videos larger than **100 MB** are skipped during scanning. Video frames are
  bounded to 1280×720 to keep temporary storage reasonable.

## Configuration

Settings are stored in `~/.config/pics/config.json` (override with `PICS_CONFIG`):

```json
{
  "folder": "/home/you/Pictures",
  "folders": ["/home/you/Pictures", "/home/you/Pictures/Travel"],
  "interval_secs": 150,
  "autoplay": true,
  "recursive": false,
  "last": "Screenshot.png",
  "favourites": ["/home/you/Pictures/Screenshot.png"],
  "favourites_only": false
}
```

- `interval_secs` defaults to **150 seconds** and is clamped to 5–3600 seconds.
- `recursive` can also be toggled with the **Subfolders** button or **S**.
- `folders` contains every combined root. Older settings without it continue to
  use `folder`; `folder` remains the primary root for compatibility.
- `last` is relative to the primary folder for a single-root slideshow and an
  absolute media path when multiple roots are combined.
- `favourites` contains absolute media paths; `favourites_only` remembers whether
  the filtered slideshow is active. Both default to empty/false for older settings.
- When upgrading from the old app name, an existing `~/.config/pic/config.json`
  is copied to the new location once; the old file is left untouched.
- `PICS_MPV_AO=null` can be used for headless video testing without an audio
  device; normal launches use the system audio output. The old `PIC_*` variable
  names remain supported as fallbacks.

## Install on Omarchy

From this directory:

```sh
./bin/install
```

This installs the release binary, desktop entry, and icon under `~/.local`, so
`pics` appears in the app launcher under **Graphics / Photography**.

To start it at login as well:

```sh
./bin/install --autostart
```

The autostart edit is guarded: it creates a backup and restores the previous
configuration if Hyprland validation fails.

## Development

```sh
./bin/check    # formatting, Clippy, and tests
./bin/build    # optimized release binary
```

The test suite covers settings and legacy migration, natural-order and recursive
scanning, playback timing, image decoding, video metadata and frame selection,
immediate deletion and single-step undo, combined folder roots, folder-browser
navigation and marking, keyboard shortcuts, and the real Slint window using a
headless testing backend.

More details are in [docs/DESIGN.md](docs/DESIGN.md),
[docs/OMARCHY.md](docs/OMARCHY.md), and [docs/TESTING.md](docs/TESTING.md).

## License

MIT — see [LICENSE](LICENSE).
