mod output;

use crate::{Result, message, pdf};
use image::{
    DynamicImage, Rgb, RgbImage,
    imageops::{self, FilterType},
};
use output::Output;
use pdfium_render::prelude::*;
use std::{io, path::Path};

const WIDTH: u32 = 2480;
const HEIGHT: u32 = 3508;
const MARGIN: u32 = 118;
const GAP: u32 = 35;
const CONTENT_WIDTH: u32 = WIDTH - 2 * MARGIN;
const HALF_HEIGHT: u32 = (HEIGHT - 2 * MARGIN) / 2;

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    fn fit(self, width: f64, height: f64) -> Self {
        let scale = (f64::from(self.width) / width).min(f64::from(self.height) / height);
        let width = ((width * scale).round() as u32).clamp(1, self.width);
        let height = ((height * scale).round() as u32).clamp(1, self.height);
        Self {
            x: self.x + (self.width - width) / 2,
            y: self.y + (self.height - height) / 2,
            width,
            height,
        }
    }
}

fn draw_invoice(output: &mut Output, page: &PdfPage, y: u32) -> Result<()> {
    let (mut w, mut h) = (page.width().value, page.height().value);
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(message("发票页面尺寸无效"));
    }
    // A portrait invoice always fills more of the landscape slot after rotation.
    let mut config = PdfRenderConfig::new()
        .set_reverse_byte_order(true)
        .limit_render_image_cache_size(true);
    if h > w {
        std::mem::swap(&mut w, &mut h);
        config = config.rotate(PdfPageRenderRotation::Degrees270, false);
    }
    let rect = Rect {
        x: MARGIN,
        y,
        width: CONTENT_WIDTH,
        height: HALF_HEIGHT - GAP,
    }
    .fit(f64::from(w), f64::from(h));

    // Render straight into the final RGB buffer at the A4 output resolution.
    // Never allocate from the source PDF's untrusted physical page dimensions.
    let (width, height) = (rect.width as i32, rect.height as i32);
    let format = PdfBitmapFormat::BGR;
    let mut rgb = vec![0; PdfBitmap::bytes_required_for_size_and_format(width, height, format)];
    {
        let mut bitmap = PdfBitmap::from_bytes(width, height, format, &mut rgb)?;
        page.render_into_bitmap_with_config(&mut bitmap, &config.set_fixed_size(width, height))?;
    }
    output.image(rect, &rgb)?;
    Ok(())
}

fn white_rgb(image: DynamicImage) -> RgbImage {
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = u32::from(p[3]);
        Rgb(std::array::from_fn(|i| {
            ((u32::from(p[i]) * a + 255 * (255 - a) + 127) / 255) as u8
        }))
    })
}

fn draw_record(output: &mut Output, path: &Path, area: Rect) -> Result<()> {
    let image = white_rgb(image::open(path)?);
    let rect = area.fit(f64::from(image.width()), f64::from(image.height()));
    let fitted = imageops::resize(&image, rect.width, rect.height, FilterType::Lanczos3);
    output.image(rect, &fitted)?;
    Ok(())
}

pub fn output_page_count(invoice_pages: usize) -> usize {
    invoice_pages / 2 + 1
}

fn draw_records(output: &mut Output, paths: &[&Path]) -> Result<()> {
    let top = MARGIN + HALF_HEIGHT;
    let height = HALF_HEIGHT - GAP;
    if let [buy, pay] = paths {
        let quarter = CONTENT_WIDTH / 2;
        for (path, x) in [(buy, MARGIN), (pay, MARGIN + quarter + GAP / 2)] {
            draw_record(
                output,
                path,
                Rect {
                    x,
                    y: top,
                    width: quarter - GAP / 2,
                    height,
                },
            )?;
        }
        return Ok(());
    }

    let sizes = paths
        .iter()
        .map(image::image_dimensions)
        .collect::<image::ImageResult<Vec<_>>>()?;
    let width_at = |(w, h): (u32, u32), row_height: u32| {
        (u64::from(w) * u64::from(row_height) / u64::from(h.max(1)))
            .clamp(1, u64::from(CONTENT_WIDTH)) as u32
    };
    // Greedy wrapping preserves input order. Taller rows can only need more space.
    let pack = |row_height: u32| {
        let mut rows = Vec::new();
        let mut first = 0;
        let mut width = 0;
        for (i, size) in sizes.iter().enumerate() {
            let next = width_at(*size, row_height);
            if width > 0 && width + GAP + next > CONTENT_WIDTH {
                rows.push((first..i, width));
                first = i;
                width = 0;
            }
            if width > 0 {
                width += GAP;
            }
            width += next;
        }
        rows.push((first..sizes.len(), width));
        rows
    };
    let mut low = 0;
    let mut high = height;
    while low < high {
        let mid = (low + high).div_ceil(2);
        if pack(mid).len() <= ((height + GAP) / (mid + GAP)) as usize {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == 0 {
        return Err(message("截图过多，无法排入 A4 下半页"));
    }
    let rows = pack(low);
    let total = rows.len() as u32 * (low + GAP) - GAP;
    let mut y = top + (height - total) / 2;
    for (indices, width) in rows {
        let mut x = MARGIN + (CONTENT_WIDTH - width) / 2;
        for i in indices {
            let w = width_at(sizes[i], low);
            draw_record(
                output,
                paths[i],
                Rect {
                    x,
                    y,
                    width: w,
                    height: low,
                },
            )?;
            x += w + GAP;
        }
        y += low + GAP;
    }
    Ok(())
}

pub fn merge_invoice(
    invoice: &Path,
    purchase: &Path,
    payment: &Path,
    output: &Path,
    overwrite: bool,
) -> Result<usize> {
    merge_records(invoice, &[purchase], &[payment], output, overwrite)
}

pub fn merge_records<P: AsRef<Path>>(
    invoice: &Path,
    purchases: &[P],
    payments: &[P],
    output: &Path,
    overwrite: bool,
) -> Result<usize> {
    if purchases.is_empty() || payments.is_empty() {
        return Err(message("购买记录和支付记录各至少需要一张图片"));
    }
    let records: Vec<_> = purchases
        .iter()
        .chain(payments)
        .map(AsRef::as_ref)
        .collect();
    let output = std::path::absolute(output)?;
    let parent = output.parent().ok_or_else(|| message("输出文件路径无效"))?;
    if !parent.is_dir() {
        return Err(message("输出目录不存在"));
    }
    if output.try_exists()? {
        if !overwrite {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "输出文件已存在").into());
        }
        let destination = output.canonicalize()?;
        for input in std::iter::once(invoice).chain(records.iter().copied()) {
            if input.canonicalize()? == destination {
                return Err(message("输出文件与输入文件相同，请选择其他输出目录"));
            }
        }
    }
    let engine = pdf::engine()?;
    let source = engine.load_pdf_from_file(invoice, None)?;
    let count = source.pages().len();
    if count <= 0 {
        return Err(message("PDF 没有页面"));
    }

    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut document = Output::new(temp.as_file_mut())?;
    let last = count - 1;
    for i in (0..last).step_by(2) {
        draw_invoice(&mut document, &source.pages().get(i)?, MARGIN)?;
        if i + 1 < last {
            draw_invoice(
                &mut document,
                &source.pages().get(i + 1)?,
                MARGIN + HALF_HEIGHT,
            )?;
        }
        document.end_page()?;
    }
    draw_invoice(&mut document, &source.pages().get(last)?, MARGIN)?;
    draw_records(&mut document, &records)?;
    document.end_page()?;
    let created = document.finish()?;
    temp.as_file().sync_data()?;
    if overwrite {
        temp.persist(output).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(output).map_err(|e| e.error)?;
    }
    Ok(created)
}
