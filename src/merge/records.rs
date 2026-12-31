use super::{Output, Rect};
use crate::{Result, message};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage,
    imageops::{self, FilterType},
    metadata::Orientation,
};
use std::{fs::File, io::BufReader, path::Path};

const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;

fn decoder(path: &Path) -> Result<(impl ImageDecoder, Orientation)> {
    let file = File::open(path)?;
    // The JPEG decoder reads the whole encoded file before exposing dimensions.
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(message("单张截图不能超过 128 MiB"));
    }
    let mut reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err(message("截图须为 PNG 或 JPEG 图片"));
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits.max_image_width = Some(65_535);
    limits.max_image_height = Some(65_535);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    // Check both native storage (possible 16-bit PNG) and expansion to RGBA8.
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_DECODE_BYTES / 4 || decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(message("截图尺寸过大或无效，请缩小图片后再试"));
    }
    let orientation = decoder.orientation()?;
    Ok((decoder, orientation))
}

fn oriented_size((width, height): (u32, u32), orientation: Orientation) -> (u32, u32) {
    if matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        (height, width)
    } else {
        (width, height)
    }
}

pub(super) fn dimensions(path: &Path) -> Result<(u32, u32)> {
    let (decoder, orientation) = decoder(path)?;
    Ok(oriented_size(decoder.dimensions(), orientation))
}

fn white_rgb(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    // Flatten before resampling to prevent transparent RGB values bleeding into text.
    // RGB is shorter than RGBA, so the same allocation can hold the result.
    let (width, height) = (image.width(), image.height());
    let mut bytes = image.into_rgba8().into_raw();
    let pixels = bytes.len() / 4;
    for i in 0..pixels {
        let alpha = u16::from(bytes[4 * i + 3]);
        for channel in 0..3 {
            let value = u16::from(bytes[4 * i + channel]);
            bytes[3 * i + channel] = 255 - (((255 - value) * alpha + 127) / 255) as u8;
        }
    }
    bytes.truncate(pixels * 3);
    RgbImage::from_raw(width, height, bytes).unwrap()
}

pub(super) fn draw(output: &mut Output, path: &Path, area: Rect) -> Result<()> {
    let (decoder, orientation) = decoder(path)?;
    let (width, height) = oriented_size(decoder.dimensions(), orientation);
    let rect = area.fit(f64::from(width), f64::from(height));
    let (width, height) = oriented_size((rect.width, rect.height), orientation);
    let image = white_rgb(DynamicImage::from_decoder(decoder)?);
    // Rotating after the fit bounds any temporary buffer by the output slot size.
    let mut fitted = DynamicImage::ImageRgb8(imageops::resize(
        &image,
        width,
        height,
        FilterType::Lanczos3,
    ));
    fitted.apply_orientation(orientation);
    output.image(rect, fitted.as_bytes())?;
    Ok(())
}
