use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Seconds between automatic picture changes.
pub const MIN_INTERVAL: u32 = 5;
pub const MAX_INTERVAL: u32 = 3600;
pub const DEFAULT_INTERVAL: u32 = 150;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Primary folder that is displayed. `None` uses the default pictures folder.
    pub folder: Option<PathBuf>,
    /// All folders combined into the slideshow. Empty means use `folder` only.
    pub folders: Vec<PathBuf>,
    /// Seconds between automatic changes.
    pub interval_secs: u32,
    /// Whether the timer advances the picture.
    pub autoplay: bool,
    /// Whether sub-folders are scanned too.
    pub recursive: bool,
    /// Last picture shown, relative to the primary folder for one root or an
    /// absolute path when multiple roots are combined.
    pub last: Option<String>,
    /// Favourite media paths. Absolute paths keep favourites associated with
    /// the right folder when another folder is opened.
    pub favourites: Vec<PathBuf>,
    /// Show only favourite media in the combined slideshow.
    pub favourites_only: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            folder: None,
            folders: Vec::new(),
            interval_secs: DEFAULT_INTERVAL,
            autoplay: true,
            recursive: false,
            last: None,
            favourites: Vec::new(),
            favourites_only: false,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let Ok(source) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut config: Self = serde_json::from_str(&source).unwrap_or_default();
        config.interval_secs = config.interval_secs.clamp(MIN_INTERVAL, MAX_INTERVAL);
        config
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        std::fs::write(&temporary, body)?;
        std::fs::rename(&temporary, path)
    }

    pub fn folder(&self) -> PathBuf {
        self.folder
            .clone()
            .or_else(|| self.folders.first().cloned())
            .unwrap_or_else(default_pictures_dir)
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        PathBuf::from(value)
    } else {
        home_dir().join(".local/share")
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        PathBuf::from(value)
    } else {
        home_dir().join(".config")
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Where pictures and videos come from unless a folder is chosen and remembered.
pub fn default_pictures_dir() -> PathBuf {
    home_dir().join("Pictures")
}

pub fn config_path() -> PathBuf {
    if let Some(value) = std::env::var_os("PICS_CONFIG")
        .or_else(|| std::env::var_os("PIC_CONFIG"))
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(value);
    }
    config_dir().join("pics/config.json")
}

/// Copy settings from the old app name once, leaving the legacy file untouched.
pub fn migrate_legacy_config() -> std::io::Result<()> {
    if std::env::var_os("PICS_CONFIG")
        .or_else(|| std::env::var_os("PIC_CONFIG"))
        .filter(|value| !value.is_empty())
        .is_some()
    {
        return Ok(());
    }
    migrate_legacy_config_in(&config_dir())
}

fn migrate_legacy_config_in(base: &Path) -> std::io::Result<()> {
    let legacy = base.join("pic/config.json");
    let current = base.join("pics/config.json");
    if current.exists() || !legacy.is_file() {
        return Ok(());
    }
    if let Some(parent) = current.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(legacy, current)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_sleep_two_and_a_half_minutes() {
        let config = Config::default();
        assert_eq!(config.interval_secs, 150);
        assert!(config.autoplay);
        assert!(!config.recursive);
        assert!(config.last.is_none());
        assert!(config.folders.is_empty());
        assert!(config.favourites.is_empty());
        assert!(!config.favourites_only);
    }

    #[test]
    fn migrates_legacy_config_without_overwriting_new_settings() {
        let directory = tempfile::tempdir().unwrap();
        let legacy = directory.path().join("pic/config.json");
        let current = directory.path().join("pics/config.json");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, r#"{"interval_secs": 180, "recursive": true}"#).unwrap();

        migrate_legacy_config_in(directory.path()).unwrap();
        assert_eq!(Config::load(&current).interval_secs, 180);
        assert!(Config::load(&current).recursive);
        assert!(legacy.exists(), "the legacy settings file is preserved");

        std::fs::write(&current, r#"{"interval_secs": 60}"#).unwrap();
        migrate_legacy_config_in(directory.path()).unwrap();
        assert_eq!(Config::load(&current).interval_secs, 60);
    }

    #[test]
    fn loads_with_clamping_and_roundtrip() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/config.json");
        let config = Config {
            folder: Some("/tmp/pics".into()),
            folders: vec![PathBuf::from("/tmp/pics"), PathBuf::from("/tmp/other")],
            interval_secs: 180,
            autoplay: false,
            recursive: true,
            last: Some("a.jpg".into()),
            favourites: vec![PathBuf::from("/tmp/pics/a.jpg")],
            favourites_only: true,
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);

        std::fs::write(&path, r#"{"interval_secs": 1}"#).unwrap();
        let clamped = Config::load(&path);
        assert_eq!(clamped.interval_secs, MIN_INTERVAL);
        assert!(clamped.folder.is_none());

        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        assert_eq!(
            Config::load(&directory.path().join("missing.json")),
            Config::default()
        );
    }
}
