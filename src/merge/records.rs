use super::{Output, Rect, resample};
use crate::{Error, Result, message};
use image::{DynamicImage, ImageFormat, ImageReader, RgbImage, metadata::Orientation};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{colorspace::ColorSpace, options::DecoderOptions},
};

const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
type Input = BufReader<File>;

enum Source<'a> {
    Png(Box<png::Reader<&'a mut Input>>),
    Jpeg(Box<JpegDecoder<JpegInput<'a>>>),
}

// JPEG's entropy decoder frequently rewinds four bytes. A regular BufReader
// seek drops the whole buffer each time and re-reads it from disk.
struct JpegInput<'a>(&'a mut Input);

impl Read for JpegInput<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl BufRead for JpegInput<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.0.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.0.consume(n)
    }
}

impl Seek for JpegInput<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Current(offset) = pos {
            self.0.seek_relative(offset)?;
            self.0.stream_position()
        } else {
            self.0.seek(pos)
        }
    }
}

fn jpeg_error(error: zune_jpeg::errors::DecodeErrors) -> Error {
    message(format!("无法读取 JPEG：{error}"))
}

fn png_error(error: png::DecodingError) -> Error {
    message(format!("无法读取 PNG：{error}"))
}

fn check_size((w, h): (u32, u32)) -> Result<()> {
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 || w > 65_535 || h > 65_535 || pixels > MAX_DECODE_BYTES / 4 {
        return Err(message("截图尺寸过大或无效，请缩小图片后再试"));
    }
    Ok(())
}

fn open(path: &Path) -> Result<Input> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        return Err(message("单张截图不能超过 128 MiB"));
    }
    Ok(BufReader::new(file))
}

fn decoder(file: &mut Input) -> Result<(Source<'_>, (u32, u32), Orientation)> {
    let reader = ImageReader::new(file).with_guessed_format()?;
    match reader.format() {
        Some(ImageFormat::Png) => {
            let mut options = png::DecodeOptions::default();
            options.set_ignore_checksums(false);
            options.set_skip_ancillary_crc_failures(false);
            options.set_ignore_text_chunk(true);
            options.set_ignore_iccp_chunk(true);
            let mut decoder = png::Decoder::new_with_options(reader.into_inner(), options);
            decoder.set_transformations(png::Transformations::EXPAND);
            let size = decoder.read_header_info().map_err(png_error)?.size();
            check_size(size)?;
            let reader = decoder.read_info().map_err(png_error)?;
            if reader
                .output_buffer_size()
                .is_none_or(|n| n as u64 > MAX_DECODE_BYTES)
            {
                return Err(message("截图尺寸过大，请缩小图片后再试"));
            }
            let orientation = reader
                .info()
                .exif_metadata
                .as_deref()
                .and_then(Orientation::from_exif_chunk)
                .unwrap_or(Orientation::NoTransforms);
            Ok((Source::Png(Box::new(reader)), size, orientation))
        }
        Some(ImageFormat::Jpeg) => {
            let options = DecoderOptions::default()
                .set_strict_mode(true)
                .set_max_width(65_535)
                .set_max_height(65_535)
                .jpeg_set_out_colorspace(ColorSpace::RGB);
            let mut reader = JpegDecoder::new_with_options(JpegInput(reader.into_inner()), options);
            reader.decode_headers().map_err(jpeg_error)?;
            let (w, h) = reader
                .dimensions()
                .ok_or_else(|| message("JPEG 图像尺寸无效"))?;
            let size = (w as u32, h as u32);
            check_size(size)?;
            let color = reader
                .input_colorspace()
                .ok_or_else(|| message("JPEG 颜色格式无效"))?;
            match color {
                ColorSpace::Luma => {
                    reader.set_options(options.jpeg_set_out_colorspace(ColorSpace::Luma))
                }
                ColorSpace::RGB | ColorSpace::YCbCr | ColorSpace::CMYK | ColorSpace::YCCK => {}
                _ => return Err(message("不支持此 JPEG 颜色格式")),
            }
            // Progressive JPEG also keeps 16-bit DCT coefficients between scans.
            if w * h * color.num_components() * 2 > MAX_DECODE_BYTES as usize
                && reader.info().is_some_and(|info| info.sof.is_progressive())
            {
                return Err(message("渐进式 JPEG 尺寸过大，请缩小图片后再试"));
            }
            let orientation = reader
                .exif()
                .and_then(|data| Orientation::from_exif_chunk(data))
                .unwrap_or(Orientation::NoTransforms);
            Ok((Source::Jpeg(Box::new(reader)), size, orientation))
        }
        _ => Err(message("截图须为 PNG 或 JPEG 图片")),
    }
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
    let (_, size, orientation) = decoder(&mut open(path)?)?;
    Ok(oriented_size(size, orientation))
}

fn flatten(row: &[u8], channels: usize, dst: &mut [u8]) {
    if channels == 3 {
        dst.copy_from_slice(row);
        return;
    }
    for (source, rgb) in row.chunks_exact(channels).zip(dst.as_chunks_mut::<3>().0) {
        let (color, alpha) = match *source {
            [r, g, b, a] => ([r, g, b], a),
            [v, a] => ([v; 3], a),
            [v] => ([v; 3], 255),
            _ => unreachable!(),
        };
        // Flatten on white before filtering so hidden RGB never bleeds into text.
        *rgb = color.map(|v| 255 - (((255 - u16::from(v)) * u16::from(alpha) + 127) / 255) as u8);
    }
}

fn png_resize(mut reader: Box<png::Reader<&mut Input>>, target: (u32, u32)) -> Result<RgbImage> {
    let (width, height) = reader.info().size();
    let (color, depth) = reader.output_color_type();
    let channels = color.samples();
    let stride = reader
        .output_line_size(width)
        .ok_or_else(|| message("PNG 图像尺寸无效"))?;
    // Adam7 passes revisit earlier scanlines, so only interlaced PNGs need a full frame.
    let frame = if reader.info().interlaced {
        let mut bytes = vec![0; stride * height as usize];
        let info = reader.next_frame(&mut bytes).map_err(png_error)?;
        if (info.width, info.height) != (width, height) {
            return Err(message("PNG 图像尺寸不一致"));
        }
        Some(bytes)
    } else {
        None
    };
    let mut rows = frame.as_deref().map(|frame| frame.chunks_exact(stride));
    let mut reduced = Vec::new();
    let image = resample::resize((width, height), target, &mut |rgb| {
        let row = if let Some(rows) = &mut rows {
            rows.next().ok_or_else(|| message("PNG 图像数据不完整"))?
        } else {
            reader
                .next_row()
                .map_err(png_error)?
                .ok_or_else(|| message("PNG 图像数据不完整"))?
                .data()
        };
        if row.len() != stride {
            return Err(message("PNG 图像尺寸不一致"));
        }
        let row = if depth == png::BitDepth::Sixteen {
            reduced.resize(channels * width as usize, 0);
            for (value, pair) in reduced.iter_mut().zip(row.as_chunks::<2>().0) {
                *value = ((u32::from(u16::from_be_bytes(*pair)) + 128) / 257) as u8;
            }
            reduced.as_slice()
        } else {
            row
        };
        flatten(row, channels, rgb);
        Ok(())
    })?;
    // Check the remaining chunks (including IEND) before committing the PDF.
    reader.finish().map_err(png_error)?;
    Ok(image)
}

fn fitted(path: &Path, mut area: Rect, upscale: bool) -> Result<(Rect, RgbImage)> {
    let mut input = open(path)?;
    let (source, size, orientation) = decoder(&mut input)?;
    let (width, height) = oriented_size(size, orientation);
    if !upscale {
        area.width = area.width.min(width);
        area.height = area.height.min(height);
    }
    let rect = area.fit(f64::from(width), f64::from(height));
    let target = oriented_size((rect.width, rect.height), orientation);
    let image = match source {
        Source::Png(reader) => png_resize(reader, target)?,
        Source::Jpeg(mut decoder) => {
            let channels = decoder.output_colorspace().unwrap().num_components();
            let image = decoder.decode().map_err(jpeg_error)?;
            // The decoder can produce the last row even when EOI is missing.
            // Check where this image ended, allowing optional trailing metadata.
            drop(decoder);
            input.seek_relative(-2)?;
            let mut eoi = [0; 2];
            input.read_exact(&mut eoi)?;
            if eoi != [0xff, 0xd9] {
                return Err(message("JPEG 图像数据不完整"));
            }
            let mut rows = image.chunks_exact(size.0 as usize * channels);
            resample::resize(size, target, &mut |dst| {
                let row = rows.next().ok_or_else(|| message("JPEG 图像数据不完整"))?;
                flatten(row, channels, dst);
                Ok(())
            })?
        }
    };
    // Rotating after the fit bounds any temporary buffer by the output slot size.
    let mut fitted = DynamicImage::ImageRgb8(image);
    fitted.apply_orientation(orientation);
    Ok((rect, fitted.into_rgb8()))
}

pub(super) fn draw(output: &mut Output, path: &Path, area: Rect) -> Result<()> {
    let (rect, image) = fitted(path, area, true)?;
    output.image(rect, &image)?;
    Ok(())
}

/// Decode a white-backed, orientation-correct preview without enlarging small inputs.
#[cfg(any(windows, test))]
pub fn record_preview(path: &Path, max_width: u32, max_height: u32) -> Result<RgbImage> {
    if !(1..=4096).contains(&max_width) || !(1..=4096).contains(&max_height) {
        return Err(message("预览尺寸须在 1 至 4096 像素之间"));
    }
    let bounds = Rect {
        x: 0,
        y: 0,
        width: max_width,
        height: max_height,
    };
    fitted(path, bounds, false).map(|(_, image)| image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_aspect_ratio_and_never_upscales_or_exposes_hidden_rgb() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("收据.png");
        image::RgbaImage::from_pixel(25, 100, image::Rgba([255, 0, 0, 0]))
            .save(&path)
            .unwrap();
        let full = record_preview(&path, 200, 200).unwrap();
        assert_eq!(full.dimensions(), (25, 100));
        assert!(full.iter().all(|&c| c == 255));
        assert_eq!(
            record_preview(&path, 12, 80).unwrap().dimensions(),
            (12, 48)
        );
        assert!(record_preview(&path, 0, 100).is_err());
        assert!(record_preview(&path, 4096, 4097).is_err());
    }
}
