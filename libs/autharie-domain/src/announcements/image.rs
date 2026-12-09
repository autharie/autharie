use std::fmt;

use crate::announcements::AnnouncementError;

pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

const KEY_LENGTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageKey(String);

impl ImageKey {
    pub fn generate() -> Self {
        Self(format!("{:032x}", rand::random::<u128>()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn path(&self) -> String {
        format!("/announcement-images/{}", self.0)
    }
}

impl fmt::Display for ImageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for ImageKey {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let well_formed = value.len() == KEY_LENGTH
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));

        if !well_formed {
            return Err(AnnouncementError::ImageNotFound);
        }

        Ok(Self(value.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF];

        if bytes.starts_with(PNG) {
            return Some(Self::Png);
        }
        if bytes.starts_with(JPEG) {
            return Some(Self::Jpeg);
        }
        if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Some(Self::Webp);
        }

        None
    }

    pub fn content_type(&self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBytes {
    format: ImageFormat,
    bytes: Vec<u8>,
}

impl ImageBytes {
    pub fn format(&self) -> ImageFormat {
        self.format
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
}

impl TryFrom<Vec<u8>> for ImageBytes {
    type Error = AnnouncementError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(AnnouncementError::ImageTooLarge {
                max: MAX_IMAGE_BYTES,
            });
        }

        match ImageFormat::sniff(&bytes) {
            Some(format) => Ok(Self { format, bytes }),
            None => Err(AnnouncementError::UnsupportedImage),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(length: usize) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.resize(length.max(bytes.len()), 0);
        bytes
    }

    #[test]
    fn the_format_is_read_from_the_first_bytes() {
        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ".to_vec();

        assert_eq!(ImageFormat::sniff(&png(64)), Some(ImageFormat::Png));
        assert_eq!(
            ImageFormat::sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(ImageFormat::sniff(&webp), Some(ImageFormat::Webp));
        assert_eq!(ImageFormat::Png.content_type(), "image/png");
        assert_eq!(ImageFormat::Jpeg.content_type(), "image/jpeg");
        assert_eq!(ImageFormat::Webp.content_type(), "image/webp");
    }

    #[test]
    fn what_is_not_a_png_a_jpeg_or_a_webp_is_refused() {
        let refused: [&[u8]; 6] = [
            b"",
            b"just some text",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
            b"<?xml version=\"1.0\"?><svg></svg>",
            b"GIF89a\x01\x00\x01\x00",
            b"RIFF\x24\x00\x00\x00WAVEfmt ",
        ];

        for bytes in refused {
            assert_eq!(
                ImageBytes::try_from(bytes.to_vec()),
                Err(AnnouncementError::UnsupportedImage),
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn an_image_weighs_at_most_two_megabytes() {
        let largest = ImageBytes::try_from(png(MAX_IMAGE_BYTES)).unwrap();

        assert_eq!(largest.format(), ImageFormat::Png);
        assert_eq!(largest.as_slice().len(), MAX_IMAGE_BYTES);
        assert_eq!(
            ImageBytes::try_from(png(MAX_IMAGE_BYTES + 1)),
            Err(AnnouncementError::ImageTooLarge {
                max: MAX_IMAGE_BYTES
            })
        );
    }

    #[test]
    fn a_key_is_32_lowercase_hex_characters_and_never_the_same_twice() {
        let key = ImageKey::generate();

        assert_eq!(ImageKey::try_from(key.as_str()), Ok(key.clone()));
        assert_ne!(key, ImageKey::generate());
        assert_eq!(key.path(), format!("/announcement-images/{key}"));

        for refused in [
            "",
            "abc",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef0",
            "../../etc/passwd/0123456789abcdef",
        ] {
            assert_eq!(
                ImageKey::try_from(refused),
                Err(AnnouncementError::ImageNotFound),
                "{refused}"
            );
        }
    }
}
