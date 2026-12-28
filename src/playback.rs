//! Slideshow position, timer and settings logic, independent of any window.
//! `main.rs` wires these to the Slint window; tests exercise them directly.

use crate::config::{self, Config, MAX_INTERVAL, MIN_INTERVAL};
use crate::library;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Interval choices the `+` / `-` keys and the interval button cycle through.
pub const INTERVALS: &[u32] = &[30, 60, 120, 180, 300, 600];

struct DeletedMedia {
    path: PathBuf,
    relative: String,
    index: usize,
    favourite: bool,
    backup: tempfile::TempPath,
}

/// A running slideshow: the folder, the ordered pictures, and the position.
pub struct Slideshow {
    pub config_path: PathBuf,
    pub folder: PathBuf,
    pub slides: Vec<String>,
    pub index: usize,
    /// Seconds until the next automatic change are accumulated by `tick`.
    pub elapsed: Duration,
    pub playing: bool,
    /// Saved `Config` mirror: folder choice, interval, recursion, last slide.
    pub config: Config,
    /// The most recently deleted item, including its hidden backup file.
    last_deleted: Option<DeletedMedia>,
}

impl Slideshow {
    /// Resume from saved settings: same folder, same picture, same interval.
    pub fn load(config_path: PathBuf, overrides: Options) -> Self {
        let mut config = Config::load(&config_path);
        if let Some(folder) = overrides.folder {
            config.folder = Some(folder);
        }
        if let Some(interval) = overrides.interval {
            config.interval_secs = interval.clamp(MIN_INTERVAL, MAX_INTERVAL);
        }
        let folder = config.folder();
        let slides = visible_slides(&folder, &config, library::scan(&folder, config.recursive));
        let index = config
            .last
            .as_ref()
            .and_then(|last| slides.iter().position(|slide| slide == last))
            .unwrap_or(0);
        Self {
            config_path,
            folder,
            slides,
            index,
            elapsed: Duration::ZERO,
            playing: config.autoplay,
            config,
            last_deleted: None,
        }
    }

    /// Where `load` would start for this config, without touching the disk.
    pub fn starting_index(slides: &[String], last: Option<&str>) -> usize {
        last.and_then(|last| slides.iter().position(|slide| slide == last))
            .unwrap_or(0)
    }

    pub fn current(&self) -> Option<&str> {
        self.slides.get(self.index).map(String::as_str)
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.current().map(|relative| self.folder.join(relative))
    }

    pub fn current_is_favourite(&self) -> bool {
        self.current_path()
            .is_some_and(|path| self.is_favourite_path(&path))
    }

    fn is_favourite_path(&self, path: &Path) -> bool {
        self.config
            .favourites
            .iter()
            .any(|favourite| favourite == path)
    }

    /// Favourite or unfavourite the current photo or video. In favourites-only
    /// mode, removing the current favourite selects the next remaining one.
    pub fn toggle_favourite(&mut self) -> bool {
        let Some(relative) = self.current().map(str::to_string) else {
            return false;
        };
        let path = self.folder.join(&relative);
        if self.config.favourites.contains(&path) {
            self.config
                .favourites
                .retain(|favourite| favourite != &path);
        } else {
            self.config.favourites.push(path);
        }
        self.config.favourites.sort();
        self.rescan();
        self.elapsed = Duration::ZERO;
        true
    }

    /// Switch between all media and only the saved favourites.
    pub fn toggle_favourites_only(&mut self) {
        let current_was_favourite = self.current_is_favourite();
        self.config.favourites_only = !self.config.favourites_only;
        self.rescan();
        if self.config.favourites_only && !current_was_favourite {
            // Do not let the old slide's index choose an arbitrary favourite.
            self.index = 0;
        }
        self.elapsed = Duration::ZERO;
    }

    /// Delete the current picture from disk and remove it from the slideshow.
    /// The next picture takes its place, or the previous one when deleting the
    /// last picture. The file is moved to a hidden backup so the most recent
    /// deletion can be undone. Returns false when there is no current picture.
    pub fn delete_current(&mut self) -> Result<bool, String> {
        let Some(relative) = self.current().map(str::to_string) else {
            return Ok(false);
        };
        let path = self.folder.join(&relative);
        let index = self.index;
        let favourite = self.is_favourite_path(&path);
        let parent = path
            .parent()
            .ok_or_else(|| format!("Could not delete {}: no parent folder", path.display()))?;
        let backup = tempfile::Builder::new()
            .prefix(".pics-undo-")
            .tempfile_in(parent)
            .map_err(|error| format!("Could not delete {}: {error}", path.display()))?;
        let backup_path = backup.path().to_path_buf();
        std::fs::rename(&path, &backup_path)
            .map_err(|error| format!("Could not delete {}: {error}", path.display()))?;
        let backup = backup.into_temp_path();

        self.config
            .favourites
            .retain(|favourite| favourite != &path);
        self.slides.remove(index);
        if self.slides.is_empty() {
            self.index = 0;
        } else if self.index >= self.slides.len() {
            self.index = self.slides.len() - 1;
        }
        self.elapsed = Duration::ZERO;
        self.last_deleted = Some(DeletedMedia {
            path,
            relative,
            index,
            favourite,
            backup,
        });
        Ok(true)
    }

    /// Whether the most recent deletion can be restored.
    pub fn undo_available(&self) -> bool {
        self.last_deleted.is_some()
    }

    /// Restore the most recently deleted file and select it when it is visible.
    /// A second undo returns false; a newer deletion replaces the older entry.
    pub fn undo_delete(&mut self) -> Result<bool, String> {
        let Some(DeletedMedia {
            path,
            relative,
            index,
            favourite,
            backup,
        }) = self.last_deleted.take()
        else {
            return Ok(false);
        };

        if let Err(error) = backup.persist_noclobber(&path) {
            self.last_deleted = Some(DeletedMedia {
                path: path.clone(),
                relative,
                index,
                favourite,
                backup: error.path,
            });
            return Err(format!(
                "Could not restore {}: {}",
                path.display(),
                error.error
            ));
        }

        if favourite && !self.config.favourites.contains(&path) {
            self.config.favourites.push(path.clone());
            self.config.favourites.sort();
        }
        self.slides = visible_slides(
            &self.folder,
            &self.config,
            library::scan(&self.folder, self.config.recursive),
        );
        self.index = self
            .slides
            .iter()
            .position(|slide| slide == &relative)
            .unwrap_or_else(|| index.min(self.slides.len().saturating_sub(1)));
        self.elapsed = Duration::ZERO;
        Ok(true)
    }

    /// Rotate the current still picture, overwriting when possible and making the result active.
    pub fn rotate_current(&mut self) -> Result<PathBuf, String> {
        let path = self
            .current_path()
            .ok_or_else(|| "No picture to rotate.".to_string())?;
        if library::is_video(&path) {
            return Err("Rotation is only available for pictures.".into());
        }
        let was_favourite = self.is_favourite_path(&path);
        let rotated = crate::rotate::rotate_image(&path)?;
        if was_favourite && rotated != path {
            // A fallback copy is the rotated version of the favourite. Move the
            // flag to that copy rather than leaving two favourites behind.
            self.config
                .favourites
                .retain(|favourite| favourite != &path);
            if !self.config.favourites.contains(&rotated) {
                self.config.favourites.push(rotated.clone());
            }
        }
        let relative = rotated
            .strip_prefix(&self.folder)
            .map_err(|error| format!("Could not locate rotated picture: {error}"))?
            .to_string_lossy()
            .into_owned();
        self.slides = visible_slides(
            &self.folder,
            &self.config,
            library::scan(&self.folder, self.config.recursive),
        );
        self.index = self
            .slides
            .iter()
            .position(|slide| slide == &relative)
            .ok_or_else(|| format!("Rotated picture was not found: {}", rotated.display()))?;
        self.elapsed = Duration::ZERO;
        Ok(rotated)
    }

    /// Advance (positive) or go back (negative), wrapping around. Returns
    /// false when there is nothing to move to.
    pub fn step(&mut self, direction: i32) -> bool {
        let count = self.slides.len();
        if count < 2 {
            return false;
        }
        if direction < 0 {
            self.index = if self.index == 0 {
                count - 1
            } else {
                self.index - 1
            };
        } else {
            self.index = (self.index + 1) % count;
        }
        self.elapsed = Duration::ZERO;
        true
    }

    /// Move to the previous/next folder containing media, wrapping at the ends.
    /// The first picture in the destination folder becomes active. Moving to a
    /// folder automatically enables recursive scanning for this and later launches.
    pub fn step_folder(&mut self, direction: i32) -> bool {
        let Some(current) = self.current().map(str::to_string) else {
            return false;
        };
        let recursive_slides = visible_slides(
            &self.folder,
            &self.config,
            library::scan(&self.folder, true),
        );
        let mut folders: Vec<String> = recursive_slides
            .iter()
            .map(|slide| folder_key(slide))
            .collect();
        folders.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        folders.dedup();
        if folders.len() < 2 {
            return false;
        }
        let current_folder = folder_key(&current);
        let Some(index) = folders.iter().position(|folder| folder == &current_folder) else {
            return false;
        };
        let next_index = if direction < 0 {
            if index == 0 {
                folders.len() - 1
            } else {
                index - 1
            }
        } else {
            (index + 1) % folders.len()
        };
        let target = folders[next_index].clone();
        let Some(next_slide) = recursive_slides
            .iter()
            .position(|slide| folder_key(slide).as_str() == target.as_str())
        else {
            return false;
        };
        self.config.recursive = true;
        self.slides = recursive_slides;
        self.index = next_slide;
        self.elapsed = Duration::ZERO;
        true
    }

    /// Pause/resume; saved so the next launch remembers it.
    pub fn toggle_play(&mut self) {
        self.playing = !self.playing;
        self.config.autoplay = self.playing;
        self.elapsed = Duration::ZERO;
    }

    /// Include or exclude subfolders and rescan immediately.
    pub fn toggle_recursive(&mut self) {
        self.config.recursive = !self.config.recursive;
        self.rescan();
        self.elapsed = Duration::ZERO;
    }

    /// Next interval choice after the current one, wrapping to the shortest.
    pub fn cycle_interval(&mut self) {
        let current = self.config.interval_secs;
        self.config.interval_secs = INTERVALS
            .iter()
            .copied()
            .find(|candidate| *candidate > current)
            .unwrap_or(INTERVALS[0]);
        self.elapsed = Duration::ZERO;
    }

    /// Previous interval choice before the current one, wrapping to the longest.
    pub fn shorten_interval(&mut self) {
        let current = self.config.interval_secs;
        self.config.interval_secs = INTERVALS
            .iter()
            .copied()
            .rev()
            .find(|candidate| *candidate < current)
            .unwrap_or(*INTERVALS.last().unwrap());
        self.elapsed = Duration::ZERO;
    }

    /// Progress of the current interval, 0..=1 (0 while paused).
    pub fn progress(&self) -> f32 {
        if !self.playing {
            return 0.0;
        }
        let total = self.config.interval_secs.max(1) as f32;
        (self.elapsed.as_secs_f32() / total).clamp(0.0, 1.0)
    }

    /// Advance the timer by one tick. When the interval is up the slide
    /// changes (returns true). Paused or single-picture slideshows stay put.
    pub fn tick(&mut self, delta: Duration) -> bool {
        if !self.playing {
            return false;
        }
        let due = Duration::from_secs(u64::from(self.config.interval_secs.max(1)));
        if self.elapsed < due {
            self.elapsed += delta;
        }
        if self.elapsed >= due {
            if self.step(1) {
                true
            } else {
                self.elapsed = due;
                false
            }
        } else {
            false
        }
    }

    /// Re-scan the folder after it changed on disk, staying on the current
    /// picture when it still exists. Returns true when the current picture
    /// changed (so the caller should redraw and re-decode it).
    pub fn rescan(&mut self) -> bool {
        let before = self.current().map(str::to_string);
        self.slides = visible_slides(
            &self.folder,
            &self.config,
            library::scan(&self.folder, self.config.recursive),
        );
        self.index = match before
            .as_ref()
            .and_then(|name| self.slides.iter().position(|slide| slide == name))
        {
            Some(index) => index,
            None => self.index.min(self.slides.len().saturating_sub(1)),
        };
        self.current().map(str::to_string) != before
    }

    /// Settings worth writing to disk: `last` follows the shown picture.
    pub fn save(&mut self) -> Result<(), String> {
        self.config.last = self.current().map(str::to_string);
        self.config
            .save(&self.config_path)
            .map_err(|error| format!("Could not save settings: {error}"))
    }

    pub fn caption(&self) -> String {
        match self.current() {
            Some(name) => name.to_string(),
            None if self.config.favourites_only => {
                "No favourites in this folder. Press Shift+F to show all media.".into()
            }
            None => format!("No pictures or videos in {}", self.folder.display()),
        }
    }

    pub fn folder_text(&self) -> String {
        let shown = self
            .folder
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.folder.display().to_string());
        if self.slides.is_empty() {
            if self.config.favourites_only {
                format!("{shown} · no favourites")
            } else {
                format!("{shown} · empty")
            }
        } else {
            shown
        }
    }

    pub fn position_text(&self) -> String {
        if self.slides.is_empty() {
            "0 / 0".into()
        } else {
            format!("{} / {}", self.index + 1, self.slides.len())
        }
    }
}

/// Command-line folder/interval overrides for `Slideshow::load`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub folder: Option<PathBuf>,
    pub interval: Option<u32>,
}

fn visible_slides(folder: &Path, config: &Config, slides: Vec<String>) -> Vec<String> {
    if !config.favourites_only {
        return slides;
    }
    slides
        .into_iter()
        .filter(|slide| config.favourites.contains(&folder.join(slide.as_str())))
        .collect()
}

fn folder_key(relative: &str) -> String {
    Path::new(relative)
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `150` → `"2:30"` for the interval button.
pub fn mmss(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub const HELP: &str = "\
pics — a slideshow for an Omarchy desktop

Usage: pics [FOLDER] [--interval SECONDS]

Shows pictures and videos from FOLDER (default ~/Pictures, or the saved folder).
FOLDER is saved for next time, as is --interval. 2 to 3 minutes is the
default interval for pictures. Videos up to 100 MB play with sound; larger
videos are skipped.

Shortcuts:
  Left / Right    previous / next picture or video (also P / N)
  Up / Down       previous / next folder alphabetically
  Delete/SUPPR/Enter  delete current media immediately
  U               undo the most recent deletion
  Space / Esc     play / pause the timer or current video
  M               mute / unmute the current video
  S               include / exclude subfolders
  R               rotate current picture +90 (overwrite when possible)
  F               favourite / unfavourite the current photo or video
  Shift+F         favourites-only slideshow on / off
  I               fit (letterbox) or cover (crop) the window
  + / =           longer interval (30s, 1m, 2m, 3m, 5m, 10m)
  - / _           shorter interval
  F1              caption strip with edge arrows
  H               hide or show all controls
  q               quit
  Ctrl+Q/Ctrl+W   quit

Settings: ~/.config/pics/config.json (override with $PICS_CONFIG)
";

/// `None` means `--help` was asked for and no window should open.
pub fn parse_args<I: IntoIterator<Item = String>>(arguments: I) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--help" | "-h" => {
                print!("{HELP}");
                return Ok(None);
            }
            "--interval" | "-i" => {
                let Some(value) = arguments.next() else {
                    return Err("--interval needs a number of seconds".into());
                };
                options.interval = Some(parse_interval(&value)?);
            }
            other if other.starts_with('-') => return Err(format!("Unknown option: {other}")),
            other if options.folder.is_none() => options.folder = Some(PathBuf::from(other)),
            other => return Err(format!("Only one folder can be given: {other}")),
        }
    }
    Ok(Some(options))
}

pub fn parse_interval(value: &str) -> Result<u32, String> {
    let seconds: u32 = value
        .parse()
        .map_err(|_| format!("Not a number of seconds: {value}"))?;
    if !(MIN_INTERVAL..=MAX_INTERVAL).contains(&seconds) {
        return Err(format!(
            "Interval must be {MIN_INTERVAL}..={MAX_INTERVAL} seconds"
        ));
    }
    Ok(seconds)
}

/// Where the default pictures folder lives.
pub fn default_folder() -> PathBuf {
    config::default_pictures_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn slideshow_in(folder: &Path) -> Slideshow {
        let config_path = folder.join("config.json");
        Slideshow::load(
            config_path,
            Options {
                folder: Some(folder.to_path_buf()),
                interval: Some(150),
            },
        )
    }

    #[test]
    fn steps_forward_and_back_with_wraparound() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        assert_eq!(show.slides, vec!["a.png", "b.png", "c.png"]);
        assert_eq!(show.current(), Some("a.png"));
        assert_eq!(show.position_text(), "1 / 3");

        assert!(show.step(1));
        assert_eq!(show.current(), Some("b.png"));
        assert!(show.step(1));
        assert_eq!(show.current(), Some("c.png"));
        assert!(show.step(1));
        assert_eq!(show.current(), Some("a.png"));
        assert!(show.step(-1));
        assert_eq!(show.current(), Some("c.png"));
        assert_eq!(show.progress(), 0.0);
    }

    #[test]
    fn timer_advances_and_pause_holds() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["1.png", "2.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        assert!(show.playing);
        assert!(!show.tick(Duration::from_secs(149)));
        assert_eq!(show.current(), Some("1.png"));
        assert!(show.tick(Duration::from_secs(1)));
        assert_eq!(show.current(), Some("2.png"));
        assert_eq!(show.progress(), 0.0);

        show.toggle_play();
        assert!(!show.playing);
        assert!(!show.tick(Duration::from_secs(200)));
        assert_eq!(show.current(), Some("2.png"));
        assert_eq!(show.progress(), 0.0);
    }

    #[test]
    fn single_picture_does_not_loop_or_overflow() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("only.png"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        assert!(!show.step(1));
        assert!(!show.step(-1));
        assert!(!show.tick(Duration::from_secs(200)));
        assert_eq!(show.progress(), 1.0);
    }

    #[test]
    fn interval_cycles_both_directions() {
        let directory = tempfile::tempdir().unwrap();
        let mut show = slideshow_in(directory.path());
        assert_eq!(show.config.interval_secs, 150);
        show.cycle_interval();
        assert_eq!(show.config.interval_secs, 180);
        show.cycle_interval();
        assert_eq!(show.config.interval_secs, 300);
        show.shorten_interval();
        assert_eq!(show.config.interval_secs, 180);
        assert_eq!(mmss(180), "3:00");
        assert_eq!(mmss(150), "2:30");
        assert_eq!(mmss(600), "10:00");
    }

    #[test]
    fn resume_keeps_picture_and_settings() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.step(1);
        show.cycle_interval();
        show.save().unwrap();

        let resumed = Slideshow::load(directory.path().join("config.json"), Options::default());
        assert_eq!(resumed.current(), Some("b.png"));
        assert_eq!(resumed.config.interval_secs, 180);
        assert_eq!(resumed.folder, directory.path());
    }

    #[test]
    fn rescan_keeps_current_or_clamps_when_deleted() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.step(1);
        assert_eq!(show.current(), Some("b.png"));

        fs::remove_file(directory.path().join("b.png")).unwrap();
        assert!(show.rescan());
        assert_eq!(show.current(), Some("a.png"));

        fs::write(directory.path().join("aa.png"), b"").unwrap();
        assert!(!show.rescan());
        assert_eq!(show.slides, vec!["a.png", "aa.png"]);
        assert_eq!(show.current(), Some("a.png"));
    }

    #[test]
    fn recursive_toggle_rescans_nested_media() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("a.png"), b"").unwrap();
        fs::create_dir(directory.path().join("sub")).unwrap();
        fs::write(directory.path().join("sub/nested.mp4"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        assert_eq!(show.slides, vec!["a.png"]);

        show.toggle_recursive();
        assert!(show.config.recursive);
        assert!(show.slides.iter().any(|slide| slide == "sub/nested.mp4"));

        show.toggle_recursive();
        assert!(!show.config.recursive);
        assert_eq!(show.slides, vec!["a.png"]);
    }

    #[test]
    fn favourites_include_videos_filter_and_persist() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.mp4", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());

        assert!(show.toggle_favourite());
        assert!(show.current_is_favourite());
        assert!(show.step(1));
        assert_eq!(show.current(), Some("b.mp4"));
        assert!(show.toggle_favourite());
        show.toggle_favourites_only();
        assert_eq!(show.slides, vec!["a.png", "b.mp4"]);
        assert_eq!(show.current(), Some("b.mp4"));
        show.save().unwrap();

        let resumed = Slideshow::load(directory.path().join("config.json"), Options::default());
        assert!(resumed.config.favourites_only);
        assert_eq!(resumed.slides, vec!["a.png", "b.mp4"]);
        assert!(
            resumed
                .config
                .favourites
                .contains(&directory.path().join("a.png"))
        );
        assert!(
            resumed
                .config
                .favourites
                .contains(&directory.path().join("b.mp4"))
        );
    }

    #[test]
    fn unfavouriting_in_favourites_mode_selects_a_remaining_item() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.toggle_favourite();
        show.step(1);
        show.toggle_favourite();
        show.toggle_favourites_only();
        assert_eq!(show.current(), Some("b.png"));

        show.toggle_favourite();
        assert_eq!(show.slides, vec!["a.png"]);
        assert_eq!(show.current(), Some("a.png"));
        assert!(show.current_is_favourite());
        assert!(
            !show
                .config
                .favourites
                .contains(&directory.path().join("b.png"))
        );
        show.toggle_favourites_only();
        assert_eq!(show.slides, vec!["a.png", "b.png", "c.png"]);
    }

    #[test]
    fn entering_favourites_mode_starts_at_the_first_favourite() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.toggle_favourite();
        show.step(1);
        show.step(1);
        show.toggle_favourite();
        show.step(-1);
        assert_eq!(show.current(), Some("b.png"));

        show.toggle_favourites_only();
        assert_eq!(show.slides, vec!["a.png", "c.png"]);
        assert_eq!(show.current(), Some("a.png"));
    }

    #[test]
    fn favourites_only_can_show_an_empty_state() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("a.png"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        show.toggle_favourites_only();
        assert!(show.slides.is_empty());
        assert!(show.current().is_none());
        assert!(show.caption().contains("No favourites"));
        assert!(show.folder_text().contains("no favourites"));
        show.toggle_favourites_only();
        assert_eq!(show.slides, vec!["a.png"]);
    }

    #[test]
    fn deleting_media_removes_its_favourite_flag() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("a.png"), b"").unwrap();
        fs::write(directory.path().join("b.mp4"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        show.step(1);
        show.toggle_favourite();
        assert!(show.delete_current().unwrap());
        assert!(show.config.favourites.is_empty());
    }

    #[test]
    fn undo_restores_the_deleted_file_and_its_favourite_flag() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.png");
        fs::write(&path, b"original").unwrap();
        fs::write(directory.path().join("b.png"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        show.toggle_favourite();

        assert!(show.delete_current().unwrap());
        assert!(!path.exists());
        assert!(show.config.favourites.is_empty());
        assert!(show.undo_available());

        assert!(show.undo_delete().unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(show.current(), Some("a.png"));
        assert!(show.config.favourites.contains(&path));
        assert!(!show.undo_available());
        assert!(!show.undo_delete().unwrap());
    }

    #[test]
    fn undo_is_single_step_and_does_not_restore_older_deletions() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());

        assert!(show.delete_current().unwrap());
        assert!(show.delete_current().unwrap());
        assert!(!directory.path().join("a.png").exists());
        assert!(!directory.path().join("b.png").exists());

        assert!(show.undo_delete().unwrap());
        assert!(!directory.path().join("a.png").exists());
        assert!(directory.path().join("b.png").exists());
        assert_eq!(show.current(), Some("b.png"));
        assert!(!show.undo_delete().unwrap());
    }

    #[test]
    fn undo_does_not_overwrite_a_recreated_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.png");
        fs::write(&path, b"original").unwrap();
        fs::write(directory.path().join("b.png"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        assert!(show.delete_current().unwrap());

        fs::write(&path, b"replacement").unwrap();
        assert!(show.undo_delete().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert!(show.undo_available());

        fs::remove_file(&path).unwrap();
        assert!(show.undo_delete().unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn favourite_rotation_follows_fallback_copy() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.hdr");
        let pixels = image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        // HDR decoding can guess PNG content, while its encoder rejects RGBA.
        // That makes this a deterministic fallback-copy test.
        pixels
            .save_with_format(&original, image::ImageFormat::Png)
            .unwrap();
        let mut show = slideshow_in(directory.path());
        assert!(show.toggle_favourite());
        show.toggle_favourites_only();

        let rotated = show.rotate_current().unwrap();
        assert_eq!(rotated, directory.path().join("picture.rotated.png"));
        assert_eq!(show.current(), Some("picture.rotated.png"));
        assert!(show.current_is_favourite());
        assert!(!show.config.favourites.contains(&original));
        assert!(show.config.favourites.contains(&rotated));
        assert_eq!(show.slides, vec!["picture.rotated.png"]);
    }

    #[test]
    fn favourites_only_folder_navigation_skips_nonfavourite_folders() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("root.png"), b"").unwrap();
        for folder in ["alpha", "beta"] {
            fs::create_dir(directory.path().join(folder)).unwrap();
            fs::write(directory.path().join(folder).join("one.png"), b"").unwrap();
            fs::write(directory.path().join(folder).join("two.png"), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.toggle_recursive();

        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("alpha/one.png"));
        assert!(show.toggle_favourite());
        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("beta/one.png"));
        assert!(show.toggle_favourite());
        show.toggle_favourites_only();
        assert_eq!(show.slides, vec!["alpha/one.png", "beta/one.png"]);

        assert!(show.step_folder(-1));
        assert_eq!(show.current(), Some("alpha/one.png"));
        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("beta/one.png"));
    }

    #[test]
    fn folder_navigation_uses_alphabetical_folders_and_first_picture() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("root.png"), b"").unwrap();
        for folder in ["alpha", "beta"] {
            fs::create_dir(directory.path().join(folder)).unwrap();
            fs::write(directory.path().join(folder).join("one.png"), b"").unwrap();
            fs::write(directory.path().join(folder).join("two.png"), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        assert_eq!(show.current(), Some("root.png"));
        assert!(!show.config.recursive);

        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("alpha/one.png"));
        assert!(show.config.recursive);
        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("beta/one.png"));
        assert!(show.step_folder(1));
        assert_eq!(show.current(), Some("root.png"));
        assert!(show.step_folder(-1));
        assert_eq!(show.current(), Some("beta/one.png"));
    }

    #[test]
    fn folder_navigation_is_a_noop_for_one_folder() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("only.png"), b"").unwrap();
        let mut show = slideshow_in(directory.path());
        assert!(!show.step_folder(1));
        assert!(!show.step_folder(-1));
        assert!(!show.config.recursive);
    }

    #[test]
    fn delete_current_removes_file_and_selects_a_neighbor() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png", "c.png"] {
            fs::write(directory.path().join(name), b"").unwrap();
        }
        let mut show = slideshow_in(directory.path());
        show.step(1);
        assert_eq!(show.current(), Some("b.png"));

        assert!(show.delete_current().unwrap());
        assert!(!directory.path().join("b.png").exists());
        assert_eq!(show.slides, vec!["a.png", "c.png"]);
        assert_eq!(show.current(), Some("c.png"));
        assert_eq!(show.position_text(), "2 / 2");

        assert!(show.delete_current().unwrap());
        assert_eq!(show.current(), Some("a.png"));
        assert!(show.delete_current().unwrap());
        assert!(show.current().is_none());
        assert_eq!(show.position_text(), "0 / 0");
        assert!(!show.delete_current().unwrap());
    }

    #[test]
    fn empty_folder_says_so() {
        let directory = tempfile::tempdir().unwrap();
        let mut show = slideshow_in(directory.path());
        assert!(show.current().is_none());
        assert_eq!(show.position_text(), "0 / 0");
        assert!(show.folder_text().contains("empty"));
        assert!(show.caption().contains("No pictures or videos in"));
        assert!(!show.step(1));
    }

    #[test]
    fn parse_args_and_interval() {
        assert_eq!(parse_args(Vec::new()).unwrap(), Some(Options::default()));
        assert_eq!(parse_args(["--help".to_string()]).unwrap(), None);
        let options = parse_args([
            "/tmp/x".to_string(),
            "--interval".to_string(),
            "180".to_string(),
        ])
        .unwrap();
        assert_eq!(
            options,
            Some(Options {
                folder: Some(PathBuf::from("/tmp/x")),
                interval: Some(180)
            })
        );
        assert_eq!(
            parse_args(["-i".to_string(), "120".to_string()])
                .unwrap()
                .unwrap()
                .interval,
            Some(120)
        );
        assert!(parse_args(["--bogus".to_string()]).is_err());
        assert!(parse_args(["--interval".to_string()]).is_err());
        assert!(parse_args(["--interval".to_string(), "1".to_string()]).is_err());
        assert!(parse_interval("5").is_ok());
        assert!(parse_interval("3600").is_ok());
        assert!(parse_interval("3601").is_err());
        assert!(parse_interval("abc").is_err());
    }
}
