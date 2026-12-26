//! Decode a picture file into plain RGBA pixels that can cross threads.
//!
//! Slint's `Image` is not `Send`, so the UI thread owns it; this module turns
//! any supported file into a `Pixels` value on the worker thread, and the UI
//! thread wraps it with `Pixels::into_image`.

use std::fs;
use std::io::BufReader;
use std::path::Path;

/// Raw RGBA pixels plus dimensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    pub fn into_image(self) -> slint::Image {
        let mut buffer =
            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(self.width, self.height);
        buffer.make_mut_bytes().copy_from_slice(&self.rgba);
        slint::Image::from_rgba8(buffer)
    }
}

/// Decode the file at `path` (format guessed from content, then extension).
pub fn decode(path: &Path) -> Result<Pixels, String> {
    let file = fs::File::open(path)
        .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
    let reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    let decoded = reader
        .decode()
        .map_err(|error| format!("Could not display {}: {error}", path.display()))?;
    let rgba = decoded.to_rgba8();
    Ok(Pixels {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_png_to_rgba() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dot.png");
        // 2x1 PNG: left pixel red, right pixel transparent-blue.
        let image = image::RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        image.save(&path).unwrap();
        let pixels = decode(&path).unwrap();
        assert_eq!((pixels.width, pixels.height), (2, 1));
        assert_eq!(pixels.rgba, vec![255, 0, 0, 255, 0, 0, 255, 255]);
        let slint_image = pixels.into_image();
        assert_ne!(slint_image, slint::Image::default());
    }

    #[test]
    fn broken_file_reports_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broken.png");
        std::fs::write(&path, b"not an image").unwrap();
        let error = decode(&path).unwrap_err();
        assert!(error.contains("broken.png"), "{error}");
        assert!(decode(&directory.path().join("missing.png")).is_err());
    }
}
