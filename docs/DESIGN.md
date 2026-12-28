# Design notes

## Shape of the app

`pics` is a Slint 1.19 window with Rust doing everything behind it. The window
(`src/ui.slint`) has only properties and callbacks; the state lives in
`src/playback.rs` (`Slideshow`), which has no Slint or window dependency, so
it is easy to test. `src/browser.rs` similarly keeps folder navigation and marks
independent of Slint; the window overlay only renders and forwards its state.

```
library::scan(folder…) ─► Slideshow { slides, items, index, elapsed, config }
                               │            ▲
              timer tick ──► step / tick     │ callbacks & keys
                               │            │
decode worker ── Pixels ──►  render(window, slideshow, view)
```

### The window

- **Header**: the `pics` label in the theme accent, the folder name (muted,
  elided) and `3 / 12` at the right. Videos also show a subtle `M Mute`
  legend next to the position.
- **Stage**: `Image` with `ImageFit.contain` (fit) or `ImageFit.cover` (cover),
  smooth rendering. With no picture it shows the empty-folder or decode-error
  message, or stays quiet while the first decode is in flight.
- **Footer bar**: play/pause, previous, next, the interval (`2:30`, click to
  cycle), the progress bar for the current interval or video, a speaker/mute
  button for videos, the fit toggle, Subfolders toggle and the caption-strip
  toggle. The bar uses the palette's lighter background.
- **Caption strip**: shown with `F1` (or the `⌄` button). It carries the
  picture name in place of the transient status line and, on the stage, the
  two edge arrows.
- **Hidden chrome**: `H` drops the header, footer and arrows for a bare
  picture; pressing `H` or `F1` brings things back.

The footer and header are separate `if root.show-chrome` blocks instead of
being removed from the tree, so the focus scope never moves under the
keyboard while the chrome is hidden. A picture-area `TouchArea` handles mouse
wheel navigation (up = previous, down = next) without covering the edge arrows.

### Keyboard focus

`keys := FocusScope` covers the whole window (`focus-on-click: true`) and owns
`key-pressed`. It is also given focus at startup from Rust (`focus_keys`):
it walks the item tree for the accessible label `pics-keys` and calls
`WindowInner::set_focus_item` with `FocusReason::Programmatic`, the same way
`todos` focuses its task rows. Without that, the first keypress after launch
would be swallowed until the window was clicked.

The handler covers `Left`/`Right` and `P`/`N`, `Up`/`Down` for alphabetical
folder navigation, `Delete`/`SUPPR`/`Enter` for immediate deletion, `U` for undo,
`Space`/`Esc` for playback, `M` for video mute, `S` for subfolders, `R` for
rotation, `F` for favourites, `Shift+F` for favourites-only, `I` for fit, `F1`,
`H`, `O` for folders, `+`/`=` and `-`/`_`, and quit on `q`/`Q` and
`Ctrl+Q`/`Ctrl+W`. While the folder overlay is open, arrows/`hjkl` navigate it,
**Space** toggles a mark, **Enter** adds marked folders or opens one when no
marks exist, and **Escape**/`O`/`q` cancels. Outside the overlay, Escape toggles
playback and never closes the window. Control characters `\u{11}` and
`\u{17}` are accepted for those combos only when Ctrl is detected; `\u{17}` alone
is Slint's Super key and is deliberately ignored. Quit hides the window and calls
`slint::quit_event_loop`; `run()` returns and main exits.

### Folder navigation

`Up` selects the alphabetically previous folder containing media and `Down`
selects the next one, wrapping at the ends. The first picture in the destination
folder becomes active, and recursive scanning is enabled so the destination is
included. Only one saved `last` image is kept; per-folder resume is not implemented.

### Combined folders and browser

`Slideshow` keeps the original primary `folder` for settings compatibility and a
`folders` list for all roots. Each slide also retains its absolute path and root,
so favourites, rotation, deletion, undo, and resume do not confuse same-named
files in different roots. Scans are deduplicated by absolute path when roots
overlap. Adding roots preserves the current item when possible.

The **O** overlay is a Cliamp-style folder browser: a parent row followed by
visible directories in natural order. Marks are kept while changing folders;
nested marks are collapsed when an ancestor is also marked. **Enter** applies
the marked additions, while **Right** always enters a folder and **Esc** cancels
without changing the slideshow. The applied roots are saved and all are watched
recursively for changes.

### Deletion and undo

Delete/SUPPR/Enter immediately moves the current file to a hidden `.pics-undo-`
backup in the same folder, then removes it from the visible slideshow. The backup
preserves the original inode and metadata without loading a large video into
memory. Only the most recent deletion is retained in memory; another deletion
replaces it, and restarting the app clears it.

The bottom strip shows **Undo (U)** while an undo is available. Undo moves the
backup back with a no-clobber operation, restores the favourite flag, rescans,
and selects the restored item when visible. If the destination already exists or
restoration fails, the original file is left alone and the undo entry is retained
for a retry.

### Favourites

`F` toggles the current photo or video in `Config::favourites`. Paths are stored
as absolute paths so a favourite cannot accidentally match a same-named file in
a different folder. The header prefixes a favourite filename with `★` and uses
the Omarchy yellow palette color. `Shift+F` toggles `favourites_only`; every scan,
rescan, folder navigation, rotation, and deletion applies the same filter. With
no favourites in the current folder, the empty state tells the user to press
`Shift+F` to return to all media.

## Settings

`~/.config/pics/config.json` (or `$PICS_CONFIG`):

```json
{
  "folder": "/home/you/Pictures",
  "folders": ["/home/you/Pictures", "/home/you/Pictures/Travel"],
  "interval_secs": 150,
  "autoplay": true,
  "recursive": false,
  "last": "Screenshot_2026-05-17_16-30-32.png",
  "favourites": ["/home/you/Pictures/Screenshot_2026-05-17_16-30-32.png"],
  "favourites_only": false
}
```

- `folder: null` means the default pictures folder (`~/Pictures` or the XDG
  pictures dir). A folder given on the command line is canonicalized so the
  setting does not depend on the directory the next launch happens in.
- `folders` defaults to empty for older settings, meaning use `folder` alone.
  Roots are deduplicated; command-line and newly added roots are canonicalized
  without rewriting existing saved paths (which preserves symlink favourites).
- `interval_secs` is clamped to 5–3600 on load and on the command line; the
  default is 150 (two and a half minutes, "a couple of minutes").
- `recursive` includes nested folders when enabled. The footer **Subfolders**
  button and **S** toggle it, rescan immediately, and save the choice.
- `last` is a file name relative to the primary folder for a single root, or an
  absolute media path for combined roots. Resume picks that item, or the first
  slide if it has disappeared.
- `favourites` stores absolute media paths and `favourites_only` stores the
  filtered-mode choice. Older settings files default both to empty/false.
- Saves go to `config.json.tmp` then rename, so a crash never leaves a
  half-written file.

An instance lock in `$XDG_DATA_HOME/pics/instance.lock` (flock) stops a second
`pics` from opening a second window and fighting over `last`.

On the first launch after renaming the app, an existing legacy
`~/.config/pic/config.json` is copied to the new settings path if no new file
exists. The legacy file is preserved, and an explicit `PICS_CONFIG` (or the
legacy `PIC_CONFIG`) override prevents migration.

## Pictures and decoding

- `library::scan` keeps supported image and video extensions, skips hidden
  entries and oversized videos, and sorts case-insensitively with digit runs
  compared as numbers.
- Slint's `Image` is not `Send`, so the worker thread produces plain
  `Pixels { width, height, rgba: Vec<u8> }` (`src/decode.rs`); the UI thread
  copies that into a `SharedPixelBuffer<Rgba8Pixel>` and makes the `Image`.
- HEIC/HEIF still images use the pure-Rust `heic-decoder` crate and are converted
  to RGBA8; no system `libheif` installation is required.
- Only the newest request matters: the worker drains its queue to the latest
  path before decoding, and stale results are dropped on the UI thread.
- Navigation, deletion, and rotation keep the last good frame visible while the
  next picture or video frame is prepared. A loading filename is not shown in
  the stage; text is reserved for decode errors and genuinely empty slideshows.
- The folder watchers (recursive `notify`, matching `todos`' theme watcher
  style) only raise an `AtomicBool`; the 50 ms timer turns events into a
  rescan once the folders have been quiet for 400 ms. Adding a root replaces
  the watcher set so every combined folder is covered. `rescan` stays on the
  current picture if it still exists.

## Rotation and filename

- **R** rotates the current still picture 90 degrees clockwise. Supported image
  formats are written to a temporary file and atomically renamed over the
  original. HEIC/HEIF and other formats without a safe encoder get a new PNG
  beside it (`name.rotated.png`, then `name.rotated-2.png`, and so on).
- Rotation uses the normal decoder, including HEIC/HEIF, and refuses videos. A
  failed overwrite leaves the original untouched; the resulting image becomes
  the active slide.
- The current filename is centered in the top header line; no separate bottom
  filename bar is used.

## Video playback

- `library::scan` includes MP4, MOV, M4V, WebM, MKV, 3GP, MPG and MPEG in
  addition to images. `MAX_VIDEO_BYTES` is 100 MB; larger videos are omitted
  during the scan, so they never reach the player.
- `video::Player` uses ffprobe to inspect the streams, then starts one mpv
  process with `--vo=image`. mpv writes bounded 1280×720 JPEG frames into a
  temporary directory while playing the original audio stream. This keeps
  audio and video in the same playback clock.
- The UI polls the newest complete frame and decodes it through the existing
  pixel pipeline. mpv writes directly to the final JPEG filename, so frame
  selection waits for the JPEG `FF D9` end marker; the Rust JPEG decoder accepts
  truncated files and would otherwise show grey areas. mpv's IPC socket handles
  pause and mute; dropping the player kills mpv and removes its temporary files.
  Natural video completion advances the slideshow instead of using the picture
  interval timer.
- `PICS_MPV_AO` can override mpv's audio output for headless testing (for
  example, `PICS_MPV_AO=null`). Normal launches use the system default. The old
  `PIC_MPV_AO` name remains a fallback; `PICS_THEME_FILE` and `PICS_CONFIG` are
  the corresponding new names for theme and settings overrides.

## Theme

`theme.rs` is the same Omarchy palette loader as `todos`: it reads
`~/.local/state/omarchy/current/theme/colors.toml` (with `light.mode` to
pick the dark or light fallbacks), and `watch_theme` watches the three
directories that change on a theme switch. The palette is applied to the
`theme-*` properties once at startup and again whenever a relevant file
changes, using `as_weak().upgrade_in_event_loop` (the watcher thread cannot
touch Slint directly).

## Things that did not work / gotchas

- `horizontal-stretch: 1` + `overflow: elide` on a bare `Text` inside the
  header collapsed the folder name to zero width. Wrapping it in a
  `horizontal-stretch: 1; min-width: 1px` `Rectangle` with a full-size `Text`
  fixed it.
- `accessible-label` needs an `accessible-role`; a `FocusScope` uses
  `button` (the value names are `button`, `list-item`, …, not `listitem`).
- Slint's `KeyboardModifiers` are `control`, `meta`, `shift`, `alt`. On Wayland
  Super arrives as `meta` and Ctrl as `control`. Under a virtual keyboard
  such as wtype's, modifier bits were not reported to Slint (the letter came
  through with every modifier false). Ctrl+W sent without modifier bits is
  indistinguishable from the Super key itself (`\u{17}`), so the app no longer
  treats that ambiguous sequence as quit; plain `q` still quits and `Esc`
  toggles playback.
- `window.set_interval_secs` does not exist: Slint only generates setters for
  properties declared in the `.slint` file, so the formatted `interval-text`
  lives in the UI file instead of an integer property.
- `Image::load_from_path` / `ImageRendering` only accepts `smooth` among the
  renderings we tried (`high-quality` is not a valid value).
