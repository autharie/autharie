pub mod format;
pub mod ports;
pub mod service;
mod svg;

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    deployments::DeploymentId,
    images::{ImageFormat, MAX_IMAGE_BYTES},
};

pub use format::PortalImageFormat;
use svg::SvgRefusal;

pub const MAX_PORTAL_IMAGES_PER_DEPLOYMENT: usize = 50;

const KEY_LENGTH: usize = 32;
const OBJECT_PREFIX: &str = "portal/";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PortalImageError {
    #[error("image: must weigh at most {max} bytes")]
    TooLarge { max: usize },

    #[error("image: must be a PNG, a JPEG, a WebP or an SVG")]
    Unsupported,

    #[error(
        "image: the SVG holds active content (a script, a foreignObject, an event handler or a javascript: link)"
    )]
    ActiveContent,

    #[error("no such image")]
    NotFound,

    #[error(
        "this deployment already holds {max} images, the most it may: delete one before uploading another"
    )]
    LimitReached { max: usize },

    #[error("this installation stores no portal images")]
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PortalImageId(pub Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PortalImageKey(String);

impl PortalImageKey {
    pub fn generate() -> Self {
        Self(format!("{:032x}", rand::random::<u128>()))
    }

    pub fn from_stored(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn object_key(&self) -> String {
        format!("{OBJECT_PREFIX}{}", self.0)
    }

    pub fn path(&self) -> String {
        format!("/portal-images/{}", self.0)
    }
}

impl fmt::Display for PortalImageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for PortalImageKey {
    type Err = PortalImageError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let well_formed = value.len() == KEY_LENGTH
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));

        if !well_formed {
            return Err(PortalImageError::NotFound);
        }

        Ok(Self(value.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalImageBytes {
    format: PortalImageFormat,
    bytes: Vec<u8>,
}

impl PortalImageBytes {
    pub fn format(&self) -> PortalImageFormat {
        self.format
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
}

impl TryFrom<Vec<u8>> for PortalImageBytes {
    type Error = PortalImageError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(PortalImageError::TooLarge {
                max: MAX_IMAGE_BYTES,
            });
        }

        if let Some(format) = ImageFormat::sniff(&bytes) {
            return Ok(Self {
                format: format.into(),
                bytes,
            });
        }

        match svg::check(&bytes) {
            Ok(()) => Ok(Self {
                format: PortalImageFormat::Svg,
                bytes,
            }),
            Err(SvgRefusal::NotSvg) => Err(PortalImageError::Unsupported),
            Err(SvgRefusal::ActiveContent) => Err(PortalImageError::ActiveContent),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalImage {
    pub id: PortalImageId,
    pub deployment_id: DeploymentId,
    pub key: PortalImageKey,
    pub format: PortalImageFormat,
    pub size_bytes: usize,
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod service_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn png(length: usize) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.resize(length.max(bytes.len()), 0);
        bytes
    }

    #[test]
    fn what_is_not_a_png_a_jpeg_a_webp_or_an_svg_is_refused() {
        let refused: [&[u8]; 5] = [
            b"",
            b"just some text",
            b"<?xml version=\"1.0\"?><html></html>",
            b"GIF89a\x01\x00\x01\x00",
            b"RIFF\x24\x00\x00\x00WAVEfmt ",
        ];

        for bytes in refused {
            assert_eq!(
                PortalImageBytes::try_from(bytes.to_vec()),
                Err(PortalImageError::Unsupported),
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn the_type_is_the_one_the_bytes_say() {
        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ".to_vec();

        assert_eq!(
            PortalImageBytes::try_from(png(64)).unwrap().format(),
            PortalImageFormat::Raster(ImageFormat::Png)
        );
        assert_eq!(
            PortalImageBytes::try_from(vec![0xFF, 0xD8, 0xFF, 0xE0])
                .unwrap()
                .format(),
            PortalImageFormat::Raster(ImageFormat::Jpeg)
        );
        assert_eq!(
            PortalImageBytes::try_from(webp).unwrap().format(),
            PortalImageFormat::Raster(ImageFormat::Webp)
        );
        assert_eq!(
            PortalImageBytes::try_from(
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec()
            )
            .unwrap()
            .format(),
            PortalImageFormat::Svg
        );
    }

    #[test]
    fn an_svg_with_active_content_is_refused_as_such_and_an_svg_weighs_at_most_two_megabytes() {
        let scripted = b"<svg><script>alert(1)</script></svg>".to_vec();
        let mut heavy = b"<svg>".to_vec();
        heavy.resize(MAX_IMAGE_BYTES, b' ');
        heavy.extend(b"</svg>");

        assert_eq!(
            PortalImageBytes::try_from(scripted),
            Err(PortalImageError::ActiveContent)
        );
        assert_eq!(
            PortalImageBytes::try_from(heavy),
            Err(PortalImageError::TooLarge {
                max: MAX_IMAGE_BYTES
            })
        );
        assert!(
            PortalImageError::ActiveContent
                .to_string()
                .contains("active content")
        );
    }

    #[test]
    fn an_image_weighs_at_most_two_megabytes() {
        let largest = PortalImageBytes::try_from(png(MAX_IMAGE_BYTES)).unwrap();

        assert_eq!(largest.as_slice().len(), MAX_IMAGE_BYTES);
        assert_eq!(
            PortalImageBytes::try_from(png(MAX_IMAGE_BYTES + 1)),
            Err(PortalImageError::TooLarge {
                max: MAX_IMAGE_BYTES
            })
        );
    }

    #[test]
    fn a_deployment_holds_fifty_images() {
        assert_eq!(MAX_PORTAL_IMAGES_PER_DEPLOYMENT, 50);
    }

    #[test]
    fn a_key_is_32_lowercase_hex_characters_and_never_the_same_twice() {
        let key = PortalImageKey::generate();

        assert_eq!(PortalImageKey::from_str(key.as_str()), Ok(key.clone()));
        assert_ne!(key, PortalImageKey::generate());
        assert_eq!(key.path(), format!("/portal-images/{key}"));
        assert_eq!(key.object_key(), format!("portal/{key}"));

        for refused in [
            "",
            "abc",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef0",
            "../../etc/passwd/0123456789abcdef",
        ] {
            assert_eq!(
                PortalImageKey::from_str(refused),
                Err(PortalImageError::NotFound),
                "{refused}"
            );
        }
    }
}
