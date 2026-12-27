//! Rotate still pictures, overwriting when possible and using a PNG copy otherwise.

use std::path::{Path, PathBuf};

/// Rotate `path` 90 degrees clockwise.
///
/// Formats supported by the image encoder are replaced atomically. HEIC/HEIF
/// and other formats without a safe in-place encoder get a new PNG beside the
/// original. Existing copy files are never overwritten.
pub fn rotate_image(path: &Path) -> Result<PathBuf, String> {
    if crate::library::is_video(path) {
        return Err("Rotation is only available for pictures.".into());
    }
    let pixels = crate::decode::decode(path)?;
    let source = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba)
        .ok_or_else(|| format!("Could not rotate {}: invalid pixel buffer", path.display()))?;
    let rotated = image::imageops::rotate90(&source);

    if let Ok(format) = image::ImageFormat::from_path(path)
        && overwrite_in_place(path, &rotated, format).is_ok()
    {
        return Ok(path.to_path_buf());
    }
    write_rotated_copy(path, &rotated)
}

/// Write beside the original without touching it, then atomically replace it.
fn overwrite_in_place(
    path: &Path,
    rotated: &image::RgbaImage,
    format: image::ImageFormat,
) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let temporary = tempfile::Builder::new()
        .prefix(".pics-rotate-")
        .tempfile_in(parent)
        .map_err(|error| format!("Could not create a temporary picture: {error}"))?;
    if let Ok(permissions) = std::fs::metadata(path).map(|metadata| metadata.permissions()) {
        let _ = std::fs::set_permissions(temporary.path(), permissions);
    }
    // DynamicImage performs the color conversion required by encoders such as
    // JPEG, which does not accept the RGBA buffer directly.
    image::DynamicImage::ImageRgba8(rotated.clone())
        .save_with_format(temporary.path(), format)
        .map_err(|error| format!("Could not encode {}: {error}", path.display()))?;
    std::fs::rename(temporary.path(), path)
        .map_err(|error| format!("Could not replace {}: {error}", path.display()))?;
    Ok(())
}

fn write_rotated_copy(path: &Path, rotated: &image::RgbaImage) -> Result<PathBuf, String> {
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

    fn test_image() -> image::RgbaImage {
        image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        })
    }

    fn write_test_image(path: &Path) {
        test_image().save(path).unwrap();
    }

    #[test]
    fn rotates_clockwise_and_overwrites_when_possible() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.png");
        write_test_image(&original);

        let rotated = rotate_image(&original).unwrap();
        assert_eq!(rotated, original);
        assert!(!directory.path().join("picture.rotated.png").exists());
        let pixels = crate::decode::decode(&original).unwrap();
        assert_eq!((pixels.width, pixels.height), (1, 2));
        assert_eq!(pixels.rgba, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn jpeg_rotation_overwrites_the_original() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.jpg");
        image::DynamicImage::ImageRgba8(test_image())
            .save_with_format(&original, image::ImageFormat::Jpeg)
            .unwrap();

        let rotated = rotate_image(&original).unwrap();
        assert_eq!(rotated, original);
        assert!(!directory.path().join("picture.rotated.png").exists());
        let pixels = crate::decode::decode(&original).unwrap();
        assert_eq!((pixels.width, pixels.height), (1, 2));
    }

    #[test]
    fn unsupported_encoder_falls_back_to_a_png_copy() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.pcx");
        // PCX is recognized as an image format but cannot be written by the
        // image crate. PNG content lets this test exercise the fallback.
        test_image()
            .save_with_format(&original, image::ImageFormat::Png)
            .unwrap();
        let before = std::fs::read(&original).unwrap();

        let rotated = rotate_image(&original).unwrap();
        assert_eq!(rotated, directory.path().join("picture.rotated.png"));
        assert_eq!(std::fs::read(&original).unwrap(), before);
        let pixels = crate::decode::decode(&rotated).unwrap();
        assert_eq!((pixels.width, pixels.height), (1, 2));
    }

    #[test]
    fn copy_names_do_not_overwrite_existing_files() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("picture.png");
        write_test_image(&original);
        std::fs::write(directory.path().join("picture.rotated.png"), b"keep me").unwrap();

        assert_eq!(
            available_output(&original).unwrap(),
            directory.path().join("picture.rotated-2.png")
        );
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
