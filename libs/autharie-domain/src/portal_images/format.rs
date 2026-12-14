use crate::images::ImageFormat;

const SVG_CONTENT_TYPE: &str = "image/svg+xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalImageFormat {
    Raster(ImageFormat),
    Svg,
}

impl PortalImageFormat {
    pub fn content_type(&self) -> &'static str {
        match self {
            Self::Raster(format) => format.content_type(),
            Self::Svg => SVG_CONTENT_TYPE,
        }
    }

    pub fn from_content_type(content_type: &str) -> Option<Self> {
        if content_type == SVG_CONTENT_TYPE {
            return Some(Self::Svg);
        }

        ImageFormat::from_content_type(content_type).map(Self::Raster)
    }
}

impl From<ImageFormat> for PortalImageFormat {
    fn from(format: ImageFormat) -> Self {
        Self::Raster(format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portal_image_is_one_of_the_three_rasters_or_an_svg() {
        let all = [
            PortalImageFormat::Raster(ImageFormat::Png),
            PortalImageFormat::Raster(ImageFormat::Jpeg),
            PortalImageFormat::Raster(ImageFormat::Webp),
            PortalImageFormat::Svg,
        ];

        for format in all {
            assert_eq!(
                PortalImageFormat::from_content_type(format.content_type()),
                Some(format)
            );
        }
        assert_eq!(PortalImageFormat::Svg.content_type(), "image/svg+xml");
        for refused in ["text/html", "image/gif", "image/svg", "IMAGE/SVG+XML", ""] {
            assert_eq!(
                PortalImageFormat::from_content_type(refused),
                None,
                "{refused}"
            );
        }
    }
}
