# Omarchy notes

`pics` is built the same way as `~/src/todos`:

- **Window**: an ordinary Hyprland-tiled window (not pinned above others),
  `preferred-width: 760px`, `preferred-height: 560px`, `min-*` 360×280. The
  compositor's tiling and rounding rules apply as they do to any other app.
  `slint::set_xdg_app_id("pics")` and `StartupWMClass=pics` give it the `pics`
  class.
- **Theme**: `~/.local/state/omarchy/current/theme/colors.toml` (override with
  `$PICS_THEME_FILE` for testing). The palette aliases follow Omarchy's
  naming (`background`, `foreground`, `accent`, `accent_fg`/`accent_foreground`,
  `selection`, `muted`, `background-lighter`…), the same code as `todos`.
  Switching theme or editing `colors.toml` repaints the window live.
- **Launch**: `~/.local/share/applications/pics.desktop` (`Graphics`,
  `Photography`, keywords pictures/photos/slideshow) so it appears in the app
  launcher next to `todos`; the icon is `share/pics.svg`.
- **Autostart** (optional): `./bin/install --autostart` appends
  `o.launch_on_start("$HOME/.local/bin/pics")` to `~/.config/hypr/autostart.lua`
  after a timestamped backup, mirroring `todos`' `--autostart`.

## Paths

| What | Where |
| --- | --- |
| binary | `~/.local/bin/pics` |
| desktop entry | `~/.local/share/applications/pics.desktop` |
| icon | `~/.local/share/icons/hicolor/scalable/apps/pics.svg` |
| settings | `${XDG_CONFIG_HOME:-$HOME/.config}/pics/config.json` (`$PICS_CONFIG` overrides) |
| lock | `${XDG_DATA_HOME:-$HOME/.local/share}/pics/instance.lock` |
| theme | `~/.local/state/omarchy/current/theme/colors.toml` (`$PICS_THEME_FILE` overrides) |

The old `PIC_CONFIG`, `PIC_THEME_FILE`, and `PIC_MPV_AO` environment variables
remain supported as fallbacks. A legacy `~/.config/pic/config.json` is copied
to the new settings path once, without deleting the old file.

## Verified on this machine (Hyprland / Wayland)

- Window opens with the `pics` class, paints the header, picture stage, footer
  bar and, after `F1`, the caption strip and edge arrows. The palette comes
  from the live Omarchy theme (accent `#7aa2f7`, background `#1a1b26`,
  lighter bar `#24283b`).
- `Right` / `Left` step and wrap; `Space` pauses and persists
  `autoplay: false`; `Right` still steps while paused; `+`/`=` cycles
  5m → 10m → 30s (longer) and `-` back.
- `F` switches to cover (the picture spans the full window width versus the
  letterboxed contain width); `F1` shows the caption strip and arrows;
  `H` hides the chrome; `q` quits and `Esc` toggles playback.
- The 5 s test interval advanced on its own and persisted `last`.
- A second launch while one is running prints `pics: pics is already running`.
- The folder watcher triggered a rescan when a file was added to the folder.
- A generated MP4 with an audio track played through mpv, produced frames in
  the window, responded to **M** mute, and advanced to the next image at EOF.
- **Esc** toggled mpv pause off/on without closing the window; **S** enabled
  recursive scanning and saved `recursive: true`.
