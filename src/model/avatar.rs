use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{
    DynamicImage, ExtendedColorType, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat,
    ImageReader, Limits,
};
use std::fmt;
use std::io::Cursor;
use std::sync::Arc;
use thiserror::Error;

pub const MAX_AVATAR_FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_AVATAR_SOURCE_SIDE: u32 = 8192;
pub const MAX_AVATAR_DECODE_BYTES: u64 = 256 * 1024 * 1024;
pub const AVATAR_IMAGE_SIDE: u32 = 256;

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum AvatarImageError {
    #[error("Image file is larger than 20 MB.")]
    TooLarge,
    #[error("Only PNG and JPEG images are supported.")]
    UnsupportedFormat,
    #[error("Image is {width}×{height}. The limit is 8192 pixels per side.")]
    BadDimensions { width: u32, height: u32 },
    #[error("The image could not be read. It may be damaged.")]
    Decode(String),
    #[error("The image could not be converted.")]
    Encode(String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct AvatarImage {
    pub png: Arc<[u8]>,
    pub key: u64,
}

impl fmt::Debug for AvatarImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AvatarImage")
            .field("bytes", &self.png.len())
            .field("key", &self.key)
            .finish()
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

impl AvatarImage {
    pub fn from_png(bytes: Vec<u8>) -> Self {
        let key = hash_bytes(&bytes);
        Self {
            png: Arc::from(bytes),
            key,
        }
    }

    pub fn import(bytes: &[u8]) -> Result<Self, AvatarImageError> {
        if bytes.len() as u64 > MAX_AVATAR_FILE_BYTES {
            return Err(AvatarImageError::TooLarge);
        }

        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| AvatarImageError::Decode(e.to_string()))?;

        match reader.format() {
            Some(ImageFormat::Png | ImageFormat::Jpeg) => {}
            _ => return Err(AvatarImageError::UnsupportedFormat),
        }

        let mut header_limits = Limits::default();
        header_limits.max_image_width = None;
        header_limits.max_image_height = None;
        header_limits.max_alloc = Some(MAX_AVATAR_DECODE_BYTES);
        reader.limits(header_limits);

        let mut decoder = reader
            .into_decoder()
            .map_err(|e| AvatarImageError::Decode(e.to_string()))?;

        let (width, height) = decoder.dimensions();
        if width == 0
            || height == 0
            || width > MAX_AVATAR_SOURCE_SIDE
            || height > MAX_AVATAR_SOURCE_SIDE
            || decoder.total_bytes() > MAX_AVATAR_DECODE_BYTES
        {
            return Err(AvatarImageError::BadDimensions { width, height });
        }

        let mut decode_limits = Limits::default();
        decode_limits.max_image_width = Some(MAX_AVATAR_SOURCE_SIDE);
        decode_limits.max_image_height = Some(MAX_AVATAR_SOURCE_SIDE);
        decode_limits.max_alloc = Some(MAX_AVATAR_DECODE_BYTES);
        decoder
            .set_limits(decode_limits)
            .map_err(|e| AvatarImageError::Decode(e.to_string()))?;

        let orientation = match decoder.orientation() {
            Ok(o) => o,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Failed to read avatar image orientation; using default orientation"
                );
                Orientation::NoTransforms
            }
        };
        let mut img = DynamicImage::from_decoder(decoder)
            .map_err(|e| AvatarImageError::Decode(e.to_string()))?;
        img.apply_orientation(orientation);

        let (w, h) = img.dimensions();
        let side = w.min(h);
        let x = (w - side) / 2;
        let y = (h - side) / 2;
        let cropped = img.crop_imm(x, y, side, side);
        let resized =
            cropped.resize_exact(AVATAR_IMAGE_SIDE, AVATAR_IMAGE_SIDE, FilterType::Lanczos3);
        let rgba = resized.to_rgba8();

        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(
                rgba.as_raw(),
                AVATAR_IMAGE_SIDE,
                AVATAR_IMAGE_SIDE,
                ExtendedColorType::Rgba8,
            )
            .map_err(|e| AvatarImageError::Encode(e.to_string()))?;

        Ok(Self::from_png(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ImageBuffer, Rgba, RgbaImage};

    fn encode_png(img: &RgbaImage) -> Vec<u8> {
        let mut buf = Vec::new();
        PngEncoder::new(&mut buf)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        buf
    }

    fn encode_jpeg(img: &image::RgbImage) -> Vec<u8> {
        let mut buf = Vec::new();
        JpegEncoder::new(&mut buf)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        buf
    }

    fn inject_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]);
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());

        let mut payload = Vec::new();
        payload.extend_from_slice(b"Exif\0\0");
        payload.extend_from_slice(&tiff);

        let seg_len = (payload.len() + 2) as u16;
        let mut out = Vec::with_capacity(jpeg.len() + payload.len() + 4);
        out.extend_from_slice(&jpeg[0..2]);
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn wide_and_tall_inputs_center_crop_to_256_square() {
        let wide = ImageBuffer::from_fn(40, 20, |x, _| {
            if (10..30).contains(&x) {
                Rgba([20, 200, 40, 255])
            } else {
                Rgba([220, 20, 20, 255])
            }
        });
        let imported_wide = AvatarImage::import(&encode_png(&wide)).unwrap();
        let decoded_wide = image::load_from_memory(&imported_wide.png)
            .unwrap()
            .to_rgba8();
        assert_eq!(
            decoded_wide.dimensions(),
            (AVATAR_IMAGE_SIDE, AVATAR_IMAGE_SIDE)
        );
        let center_px = decoded_wide.get_pixel(128, 128);
        assert!(center_px[1] > 150 && center_px[0] < 60);
        let corner_px = decoded_wide.get_pixel(4, 4);
        assert!(corner_px[1] > 150 && corner_px[0] < 60);

        let tall = ImageBuffer::from_fn(20, 40, |_, y| {
            if (10..30).contains(&y) {
                Rgba([30, 60, 220, 255])
            } else {
                Rgba([220, 200, 20, 255])
            }
        });
        let imported_tall = AvatarImage::import(&encode_png(&tall)).unwrap();
        let decoded_tall = image::load_from_memory(&imported_tall.png)
            .unwrap()
            .to_rgba8();
        assert_eq!(
            decoded_tall.dimensions(),
            (AVATAR_IMAGE_SIDE, AVATAR_IMAGE_SIDE)
        );
        let px = decoded_tall.get_pixel(128, 128);
        assert!(px[2] > 150 && px[0] < 80);
    }

    #[test]
    fn png_transparency_and_jpeg_are_accepted() {
        let mut png_img = RgbaImage::from_pixel(16, 16, Rgba([0, 0, 0, 0]));
        png_img.put_pixel(8, 8, Rgba([100, 150, 200, 128]));
        let imported_png = AvatarImage::import(&encode_png(&png_img)).unwrap();
        let decoded_png = image::load_from_memory(&imported_png.png)
            .unwrap()
            .to_rgba8();
        assert_eq!(
            decoded_png.dimensions(),
            (AVATAR_IMAGE_SIDE, AVATAR_IMAGE_SIDE)
        );
        assert_eq!(decoded_png.get_pixel(0, 0)[3], 0);
        assert!(decoded_png.get_pixel(128, 128)[3] > 0);

        let rgb = image::RgbImage::from_pixel(32, 32, image::Rgb([180, 90, 40]));
        let imported_jpg = AvatarImage::import(&encode_jpeg(&rgb)).unwrap();
        let decoded_jpg = image::load_from_memory(&imported_jpg.png)
            .unwrap()
            .to_rgba8();
        assert_eq!(
            decoded_jpg.dimensions(),
            (AVATAR_IMAGE_SIDE, AVATAR_IMAGE_SIDE)
        );
    }

    #[test]
    fn jpeg_exif_orientation_is_applied() {
        let rgb = image::RgbImage::from_fn(32, 32, |_, y| {
            if y < 16 {
                image::Rgb([240, 20, 20])
            } else {
                image::Rgb([20, 20, 240])
            }
        });
        let rotated_jpeg = inject_exif_orientation(&encode_jpeg(&rgb), 6);
        let imported = AvatarImage::import(&rotated_jpeg).unwrap();
        let decoded = image::load_from_memory(&imported.png).unwrap().to_rgba8();
        let right_mid = decoded.get_pixel(220, 128);
        let left_mid = decoded.get_pixel(36, 128);
        assert!(right_mid[0] > 180 && right_mid[2] < 80);
        assert!(left_mid[2] > 180 && left_mid[0] < 80);
    }

    #[test]
    fn unsupported_formats_and_random_bytes_are_rejected() {
        assert_eq!(
            AvatarImage::import(b"GIF89a\x01\x00\x01\x00"),
            Err(AvatarImageError::UnsupportedFormat)
        );
        assert_eq!(
            AvatarImage::import(b"BM\x36\x00\x00\x00\x00\x00\x00\x00"),
            Err(AvatarImageError::UnsupportedFormat)
        );
        assert_eq!(
            AvatarImage::import(b"not an image at all"),
            Err(AvatarImageError::UnsupportedFormat)
        );
    }

    #[test]
    fn truncated_png_returns_decode_error() {
        let img = RgbaImage::from_pixel(16, 16, Rgba([10, 20, 30, 255]));
        let mut png = encode_png(&img);
        png.truncate(png.len() / 2);
        assert!(matches!(
            AvatarImage::import(&png),
            Err(AvatarImageError::Decode(_))
        ));
    }

    #[test]
    fn oversized_dimensions_return_bad_dimensions() {
        let wide = RgbaImage::from_pixel(MAX_AVATAR_SOURCE_SIDE + 1, 1, Rgba([0, 0, 0, 255]));
        let png = encode_png(&wide);
        assert_eq!(
            AvatarImage::import(&png),
            Err(AvatarImageError::BadDimensions {
                width: MAX_AVATAR_SOURCE_SIDE + 1,
                height: 1,
            })
        );
    }

    #[test]
    fn oversized_file_returns_too_large() {
        let big = vec![0u8; (MAX_AVATAR_FILE_BYTES as usize) + 1];
        assert_eq!(AvatarImage::import(&big), Err(AvatarImageError::TooLarge));
    }

    #[test]
    fn debug_output_stays_short() {
        let img = RgbaImage::from_pixel(32, 32, Rgba([10, 20, 30, 255]));
        let avatar = AvatarImage::import(&encode_png(&img)).unwrap();
        let dbg = format!("{avatar:?}");
        assert!(dbg.len() < 120, "debug output too long: {dbg}");
        assert!(dbg.contains("AvatarImage"));
        assert!(dbg.contains("bytes"));
        assert!(dbg.contains("key"));
    }
}
