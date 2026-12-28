use std::path::Path;

/// Extensions shown by the slideshow, matched case-insensitively.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "ico", "tif", "tiff", "tga", "qoi", "avif", "exr",
    "hdr", "pnm", "ff",
];

/// Apple and other HEIF still-image containers.
pub const HEIC_EXTENSIONS: &[&str] = &["heic", "heif"];

/// Common phone and desktop video containers. mpv/FFmpeg handle the codecs.
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v", "webm", "mkv", "3gp", "mpg", "mpeg"];

/// Keep phone recordings from consuming unbounded disk space for frame output.
pub const MAX_VIDEO_BYTES: u64 = 100_000_000;

pub fn is_image(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS) || is_heic(path)
}

pub fn is_heic(path: &Path) -> bool {
    has_extension(path, HEIC_EXTENSIONS)
}

pub fn is_video(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub fn is_media(path: &Path) -> bool {
    is_image(path) || is_video(path)
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(extension))
        })
}

/// Sorted relative paths of supported media under `folder`.
///
/// Hidden entries (names starting with a dot) and unsupported files are skipped.
/// Results are relative so they can be stored in the config and are sorted
/// naturally (case-insensitively) for a predictable slideshow order.
pub fn scan(folder: &Path, recursive: bool) -> Vec<String> {
    let mut found = Vec::new();
    collect(folder, Path::new(""), recursive, &mut found);
    found.sort_by_key(|value| natural_key(value));
    found
}

fn collect(root: &Path, relative: &Path, recursive: bool, output: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(root.join(relative)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let relative_path = relative.join(&name);
        if kind.is_dir() {
            if recursive {
                collect(root, &relative_path, true, output);
            }
        } else if (kind.is_file() || kind.is_symlink()) && is_media(Path::new(&name)) {
            if kind.is_symlink() && entry.metadata().is_ok_and(|metadata| metadata.is_dir()) {
                continue;
            }
            if is_video(Path::new(&name))
                && !entry
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() <= MAX_VIDEO_BYTES)
            {
                // In particular, don't try to render frames for a multi-GB phone
                // recording. Images remain unaffected by this limit.
                continue;
            }
            if let Some(text) = relative_path.to_str() {
                output.push(text.to_string());
            }
        }
    }
}

/// Lowercased name with digit runs compared numerically, so `img2` sorts
/// before `img10`.
fn natural_key(value: &str) -> Vec<NatPart> {
    let mut parts = Vec::new();
    let mut digits = String::new();
    for character in value.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
        } else {
            if !digits.is_empty() {
                parts.push(NatPart::Number(digits.parse::<u128>().unwrap_or(u128::MAX)));
                digits.clear();
            }
            parts.push(NatPart::Text(character.to_ascii_lowercase()));
        }
    }
    if !digits.is_empty() {
        parts.push(NatPart::Number(digits.parse::<u128>().unwrap_or(u128::MAX)));
    }
    parts
}

/// Compare file or folder names using the same natural ordering as scans.
pub fn compare_names(a: &str, b: &str) -> std::cmp::Ordering {
    natural_key(a).cmp(&natural_key(b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum NatPart {
    Text(char),
    Number(u128),
}

impl Ord for NatPart {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (NatPart::Text(a), NatPart::Text(b)) => a.cmp(b),
            (NatPart::Number(a), NatPart::Number(b)) => a.cmp(b),
            (NatPart::Text(_), NatPart::Number(_)) => std::cmp::Ordering::Greater,
            (NatPart::Number(_), NatPart::Text(_)) => std::cmp::Ordering::Less,
        }
    }
}

impl PartialOrd for NatPart {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_top_level_only_unless_recursive() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        std::fs::write(root.join("b10.jpg"), b"").unwrap();
        std::fs::write(root.join("b2.JPG"), b"").unwrap();
        std::fs::write(root.join("a.png"), b"").unwrap();
        std::fs::write(root.join("phone.heic"), b"").unwrap();
        std::fs::write(root.join("notes.txt"), b"").unwrap();
        std::fs::write(root.join(".hidden.png"), b"").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/c.webp"), b"").unwrap();
        std::fs::write(root.join("sub/readme.md"), b"").unwrap();

        assert_eq!(
            scan(root, false),
            vec!["a.png", "b2.JPG", "b10.jpg", "phone.heic"]
        );
        assert_eq!(
            scan(root, true),
            vec!["a.png", "b2.JPG", "b10.jpg", "phone.heic", "sub/c.webp"]
        );
    }

    #[test]
    fn scans_phone_videos_and_skips_oversized_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for name in [
            "phone.MP4",
            "clip.mov",
            "clip.m4v",
            "clip.webm",
            "clip.mkv",
            "old.mpg",
            "old.mpeg",
        ] {
            std::fs::write(root.join(name), b"video").unwrap();
        }
        let oversized = std::fs::File::create(root.join("too-big.mp4")).unwrap();
        oversized.set_len(MAX_VIDEO_BYTES + 1).unwrap();
        std::fs::write(root.join("notes.txt"), b"not media").unwrap();

        let found = scan(root, false);
        assert_eq!(found.len(), 7);
        for name in [
            "phone.MP4",
            "clip.mov",
            "clip.m4v",
            "clip.webm",
            "clip.mkv",
            "old.mpg",
            "old.mpeg",
        ] {
            assert!(
                found.iter().any(|candidate| candidate == name),
                "missing {name}"
            );
        }
        assert!(!found.iter().any(|candidate| candidate == "too-big.mp4"));
        assert!(is_video(std::path::Path::new("phone.MP4")));
        assert!(!is_video(std::path::Path::new("photo.jpg")));
    }

    #[test]
    fn missing_folder_is_empty() {
        assert!(scan(Path::new("/definitely/not/here"), true).is_empty());
    }
}
