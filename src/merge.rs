use crate::{Result, message, pdf};
use image::{
    DynamicImage, Rgb, RgbImage,
    imageops::{self, FilterType},
};
use pdfium_render::prelude::*;
use std::{io, path::Path};

const WIDTH: u32 = 2480;
const HEIGHT: u32 = 3508;
const MARGIN: u32 = 118;
const GAP: u32 = 35;
const CONTENT_WIDTH: u32 = WIDTH - 2 * MARGIN;
const HALF_HEIGHT: u32 = (HEIGHT - 2 * MARGIN) / 2;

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

fn fit(image: &RgbImage, width: u32, height: u32) -> RgbImage {
    let scale = (width as f64 / image.width() as f64).min(height as f64 / image.height() as f64);
    imageops::resize(
        image,
        ((image.width() as f64 * scale) as u32).max(1),
        ((image.height() as f64 * scale) as u32).max(1),
        FilterType::Lanczos3,
    )
}

fn centered(canvas: &mut RgbImage, image: &RgbImage, x: u32, y: u32, width: u32, height: u32) {
    let fitted = fit(image, width, height);
    imageops::replace(
        canvas,
        &fitted,
        i64::from(x + (width - fitted.width()) / 2),
        i64::from(y + (height - fitted.height()) / 2),
    );
}

fn orient(image: RgbImage) -> RgbImage {
    let w = image.width() as f64;
    let h = image.height() as f64;
    let target_w = CONTENT_WIDTH as f64;
    let target_h = (HALF_HEIGHT - GAP) as f64;
    let normal = (target_w / w).min(target_h / h);
    let rotated = (target_w / h).min(target_h / w);
    if rotated > normal {
        imageops::rotate270(&image)
    } else {
        image
    }
}

pub fn output_page_count(invoice_pages: usize) -> usize {
    invoice_pages / 2 + 1
}

fn draw_records(canvas: &mut RgbImage, paths: &[&Path]) -> Result<()> {
    let top = MARGIN + HALF_HEIGHT;
    let height = HALF_HEIGHT - GAP;
    if let [buy, pay] = paths {
        let quarter = CONTENT_WIDTH / 2;
        for (path, x) in [(buy, MARGIN), (pay, MARGIN + quarter + GAP / 2)] {
            centered(
                canvas,
                &white_rgb(image::open(path)?),
                x,
                top,
                quarter - GAP / 2,
                height,
            );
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
            centered(canvas, &white_rgb(image::open(paths[i])?), x, y, w, low);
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
    let count = count as usize;
    let mut document = engine.create_new_pdf()?;
    let mut index = 0;
    let mut created = 0;
    while index < count {
        let final_sheet = index == count - 1;
        let mut canvas = RgbImage::from_pixel(WIDTH, HEIGHT, Rgb([255, 255, 255]));
        let render = |page_index: usize| -> Result<RgbImage> {
            let page = source.pages().get(page_index as PdfPageIndex)?;
            let width = (page.width().value * 300.0 / 72.0).round() as i32;
            let bitmap =
                page.render_with_config(&PdfRenderConfig::new().set_target_width(width))?;
            Ok(orient(white_rgb(bitmap.as_image()?)))
        };
        centered(
            &mut canvas,
            &render(index)?,
            MARGIN,
            MARGIN,
            CONTENT_WIDTH,
            HALF_HEIGHT - GAP,
        );
        index += 1;
        if final_sheet {
            draw_records(&mut canvas, &records)?;
        } else if index < count - 1 {
            centered(
                &mut canvas,
                &render(index)?,
                MARGIN,
                MARGIN + HALF_HEIGHT,
                CONTENT_WIDTH,
                HALF_HEIGHT - GAP,
            );
            index += 1;
        }
        let image = PdfPageImageObject::new_with_size(
            &document,
            &DynamicImage::ImageRgb8(canvas),
            PdfPoints::from_mm(210.0),
            PdfPoints::from_mm(297.0),
        )?;
        let mut page = document
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())?;
        page.objects_mut().add_image_object(image)?;
        created += 1;
    }
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    document.save_to_file(temp.path())?;
    if overwrite {
        temp.persist(output).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(output).map_err(|e| e.error)?;
    }
    Ok(created)
}
