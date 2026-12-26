use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn from_hex(value: &str) -> Option<Self> {
        let hex = value.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |range| u8::from_str_radix(&hex[range], 16).ok();
        Some(Self(channel(0..2)?, channel(2..4)?, channel(4..6)?))
    }

    pub fn to_slint(self) -> slint::Color {
        slint::Color::from_rgb_u8(self.0, self.1, self.2)
    }

    fn luminance(self) -> f32 {
        fn linear(channel: u8) -> f32 {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(self.0) + 0.7152 * linear(self.1) + 0.0722 * linear(self.2)
    }

    fn readable_on(self) -> Self {
        if self.luminance() > 0.179 {
            Self(0, 0, 0)
        } else {
            Self(255, 255, 255)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub accent: Rgb,
    pub accent_foreground: Rgb,
    pub background: Rgb,
    pub foreground: Rgb,
    pub selection: Rgb,
    pub muted: Rgb,
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub blue: Rgb,
    pub magenta: Rgb,
    pub cyan: Rgb,
    pub lighter_background: Rgb,
    pub dark_foreground: Rgb,
    pub bright_foreground: Rgb,
    pub light: bool,
}

impl Default for Palette {
    fn default() -> Self {
        let accent = Rgb::from_hex("#FFD60A").unwrap();
        Self {
            accent,
            accent_foreground: accent.readable_on(),
            background: Rgb::from_hex("#0e0e10").unwrap(),
            foreground: Rgb::from_hex("#e6e6e9").unwrap(),
            selection: Rgb::from_hex("#3a3a40").unwrap(),
            muted: Rgb::from_hex("#5c5c66").unwrap(),
            red: Rgb::from_hex("#f7768e").unwrap(),
            green: Rgb::from_hex("#9ece6a").unwrap(),
            yellow: Rgb::from_hex("#e0af68").unwrap(),
            blue: Rgb::from_hex("#7aa2f7").unwrap(),
            magenta: Rgb::from_hex("#ad8ee6").unwrap(),
            cyan: Rgb::from_hex("#449dab").unwrap(),
            lighter_background: Rgb::from_hex("#24283b").unwrap(),
            dark_foreground: Rgb::from_hex("#565f89").unwrap(),
            bright_foreground: Rgb::from_hex("#c0caf5").unwrap(),
            light: false,
        }
    }
}

impl Palette {
    pub fn load(path: &Path) -> Self {
        let Ok(source) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut palette = Self::from_toml(&source);
        if !source.contains("mode")
            && !source.contains("theme_type")
            && path
                .parent()
                .is_some_and(|parent| parent.join("light.mode").exists())
        {
            palette.light = true;
        }
        palette
    }

    pub fn from_toml(source: &str) -> Self {
        let mut palette = Self::default();
        // Omarchy's colors.toml is a flat file, and also permits bare hex
        // values even though strict TOML would treat them as comments.
        let mut entries = HashMap::<String, String>::new();
        for line in source.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let value =
                if let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'') {
                    value[1..]
                        .find(quote)
                        .map(|end| value[1..1 + end].to_string())
                        .unwrap_or_default()
                } else if value.starts_with('#') {
                    value.chars().take(7).collect()
                } else {
                    value
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_string()
                };
            entries.insert(key.trim().to_string(), value);
        }

        let aliases: &[(&str, &[&str])] = &[
            ("background", &["bg", "color0"]),
            ("foreground", &["fg", "color7"]),
            ("red", &["color1"]),
            ("green", &["color2"]),
            ("yellow", &["color3"]),
            ("blue", &["color4"]),
            ("magenta", &["color5", "purple"]),
            ("cyan", &["color6"]),
            ("muted", &["color8", "dark_foreground"]),
            (
                "selection",
                &["selection_background", "color8", "background"],
            ),
            ("orange", &["yellow"]),
        ];
        let mut colors = HashMap::<String, Rgb>::new();
        for (key, value) in &entries {
            if let Some(color) = Rgb::from_hex(value) {
                colors.insert(key.clone(), color);
            }
        }
        for (key, names) in aliases {
            if !colors.contains_key(*key)
                && let Some(color) = names.iter().find_map(|name| colors.get(*name).copied())
            {
                colors.insert((*key).into(), color);
            }
        }

        macro_rules! color {
            ($field:ident, $key:literal, $fallback:literal) => {
                palette.$field = colors
                    .get($key)
                    .copied()
                    .or_else(|| Rgb::from_hex($fallback))
                    .unwrap_or(palette.$field);
            };
        }
        color!(accent, "accent", "#FFD60A");
        color!(background, "background", "#0e0e10");
        color!(foreground, "foreground", "#e6e6e9");
        color!(selection, "selection", "#3a3a40");
        color!(muted, "muted", "#5c5c66");
        color!(red, "red", "#f7768e");
        color!(green, "green", "#9ece6a");
        color!(yellow, "yellow", "#e0af68");
        color!(blue, "blue", "#7aa2f7");
        color!(magenta, "magenta", "#ad8ee6");
        color!(cyan, "cyan", "#449dab");
        color!(lighter_background, "lighter_background", "#24283b");
        color!(dark_foreground, "dark_foreground", "#565f89");
        color!(bright_foreground, "bright_foreground", "#c0caf5");

        palette.light = match entries
            .get("mode")
            .or_else(|| entries.get("theme_type"))
            .map(String::as_str)
        {
            Some("light") => true,
            Some("dark") => false,
            _ => {
                palette.background.0 as u16
                    + palette.background.1 as u16
                    + palette.background.2 as u16
                    > 382
            }
        };
        palette.accent_foreground = palette.accent.readable_on();
        palette
    }

    pub fn group_colors(&self) -> [Rgb; 6] {
        [
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
        ]
    }
}

pub fn default_theme_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/state/omarchy/current/theme/colors.toml")
}

pub fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    let mut ancestor = path.to_path_buf();
    while !ancestor.exists() && ancestor.parent().is_some() {
        ancestor = ancestor.parent().unwrap().to_path_buf();
    }
    ancestor
}

pub fn hyprland_radius() -> i32 {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return 0;
    }
    let Ok(output) = Command::new("hyprctl")
        .args(["getoption", "decoration:rounding", "-j"])
        .output()
    else {
        return 0;
    };
    if !output.status.success() {
        return 0;
    }
    serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .ok()
        .and_then(|value| value.get("int").and_then(serde_json::Value::as_i64))
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(0)
        .max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_is_dark_and_readable() {
        let palette = Palette::default();
        assert_eq!(palette.accent, Rgb(255, 214, 10));
        assert_eq!(palette.accent_foreground, Rgb(0, 0, 0));
        assert!(!palette.light);
    }

    #[test]
    fn reads_quoted_bare_and_commented_colors() {
        let palette = Palette::from_toml(
            r##"mode = "light"
               accent = "#112233"
               bg = #fafafa # paper
               foreground = '#202020'
               color1 = "#aa0000"
               blue = "#010203"
               magenta = "#040506"
               cyan = "#070809"
            "##,
        );
        assert_eq!(palette.accent, Rgb(0x11, 0x22, 0x33));
        assert_eq!(palette.background, Rgb(0xfa, 0xfa, 0xfa));
        assert_eq!(palette.foreground, Rgb(0x20, 0x20, 0x20));
        assert_eq!(palette.red, Rgb(0xaa, 0, 0));
        assert_eq!(palette.group_colors()[0], Rgb(0xaa, 0, 0));
        assert_eq!(palette.group_colors()[3], Rgb(1, 2, 3));
        assert_eq!(palette.group_colors()[4], Rgb(4, 5, 6));
        assert_eq!(palette.group_colors()[5], Rgb(7, 8, 9));
        assert!(palette.light);
    }

    #[test]
    fn light_background_is_detected_without_mode() {
        let palette = Palette::from_toml("background = \"#ffffff\"\naccent = \"#000000\"");
        assert!(palette.light);
        assert_eq!(palette.accent_foreground, Rgb(255, 255, 255));
    }

    #[test]
    fn malformed_toml_keeps_fallbacks() {
        assert_eq!(Palette::from_toml("not = [valid"), Palette::default());
    }
}
