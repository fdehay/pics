//! Rotate a still picture into a new PNG file without replacing the original.

use std::path::{Path, PathBuf};

/// Rotate `path` 90 degrees clockwise and save a new PNG beside it.
///
/// The source is decoded through the same pipeline as the slideshow, so HEIC
/// and HEIF pictures are supported too. Existing files are never overwritten.
pub fn rotate_image(path: &Path) -> Result<PathBuf, String> {
    if crate::library::is_video(path) {
        return Err("Rotation is only available for pictures.".into());
    }
    let pixels = crate::decode::decode(path)?;
    let source = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba)
        .ok_or_else(|| format!("Could not rotate {}: invalid pixel buffer", path.display()))?;
    let rotated = image::imageops::rotate90(&source);
    let output = available_output(path)?;
    if let Err(error) = rotated.save_with_format(&output, image::ImageFormat::Png) {
        let _ = std::fs::remove_file(&output);
        return Err(format!(
            "Could not save rotated picture {}: {error}",
            output.display()
        ));
    }
    Ok(output)
}

fn available_output(path: &Path) -> Result<PathBuf, String> {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| format!("Could not name rotated picture for {}", path.display()))?;
    for index in 1.. {
        let name = if index == 1 {
            format!("{stem}.rotated.png")
        } else {
            format!("{stem}.rotated-{index}.png")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    unreachable!("the rotated filename search is unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_image(path: &Path) {
        let image = image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        image.save(path).unwrap();
    }

    #[test]
    fn rotates_clockwise_into_a_new_png_and_preserves_original() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.png");
        write_test_image(&original);

        let rotated = rotate_image(&original).unwrap();
        assert_eq!(rotated, directory.path().join("picture.rotated.png"));
        assert!(original.exists());
        let pixels = crate::decode::decode(&rotated).unwrap();
        assert_eq!((pixels.width, pixels.height), (1, 2));
        assert_eq!(pixels.rgba, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn rotation_does_not_overwrite_an_existing_copy() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.png");
        write_test_image(&original);
        std::fs::write(directory.path().join("picture.rotated.png"), b"keep me").unwrap();

        let rotated = rotate_image(&original).unwrap();
        assert_eq!(rotated, directory.path().join("picture.rotated-2.png"));
        assert_eq!(
            std::fs::read(directory.path().join("picture.rotated.png")).unwrap(),
            b"keep me"
        );
    }

    #[test]
    fn videos_are_not_rotated() {
        let directory = tempfile::tempdir().unwrap();
        let video = directory.path().join("movie.mp4");
        std::fs::write(&video, b"not a picture").unwrap();
        assert!(rotate_image(&video).is_err());
        assert!(!directory.path().join("movie.rotated.png").exists());
    }
}
