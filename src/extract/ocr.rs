//! On-device scan fallback. No language downloads, temporary images or network clients.
use super::{Candidates, Glyph, PageText, visit_pages};
use crate::{
    Result, message,
    model::{InvoiceData, OcrStatus},
};
use image::GrayImage;
use pdfium_render::prelude::PdfPageRenderRotation as Rotation;
use pdfium_render::prelude::*;
use std::{cell::OnceCell, path::Path};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::h,
};

pub(super) fn extract(
    path: &Path,
    enable_ocr: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<InvoiceData> {
    let engine = OnceCell::new();
    let mut candidates = Candidates::default();
    let mut status = None;
    let mut invoice_qr = false;
    visit_pages(path, cancelled, |page, text| {
        let empty = text.glyphs.is_empty();
        candidates.add(text);
        // A full-page scan can have a stale, invisible OCR layer with entirely
        // plausible values. Reading that layer must never waive manual review.
        if !is_scan(page, empty) {
            return;
        }
        if !enable_ocr {
            status = Some(OcrStatus::Skipped);
            return;
        }
        let local = engine.get_or_init(Engine::new).as_ref();
        let current = match read_scan(page, local, &mut candidates, &mut invoice_qr) {
            Ok(status) => status,
            Err(_) => OcrStatus::Failed,
        };
        status = Some(match status {
            Some(previous) if previous != current => OcrStatus::Partial,
            _ => current,
        });
    })?;
    let mut data = candidates.finish();
    data.ocr = status;
    data.invoice_qr = invoice_qr;
    Ok(data)
}

// A scan can have a text watermark. Avoid OCR on a digital invoice that
// happens to contain only a small QR code or an electronic seal as an image.
fn is_scan(page: &PdfPage<'_>, empty: bool) -> bool {
    if empty {
        return !page.objects().is_empty();
    }
    let area = page.width().value * page.height().value;
    page.objects().iter().any(|object| {
        object
            .as_text_object()
            .is_some_and(|text| !text.is_visible())
            || object.as_image_object().is_some()
                && object
                    .bounds()
                    .is_ok_and(|bounds| bounds.width().value * bounds.height().value >= area * 0.5)
    })
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: created only after a successful RoInitialize on this worker.
        unsafe { RoUninitialize() };
    }
}

pub(super) struct Engine {
    engine: OcrEngine,
    max_side: i32,
    // Drop WinRT objects before uninitializing the thread.
    _apartment: Apartment,
}

impl Engine {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: this instance is local to one synchronous extraction. The guard
        // balances both S_OK and S_FALSE, including language lookup failures.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
        let apartment = Apartment;
        let language = Language::CreateLanguage(h!("zh-Hans-CN")).ok()?;
        let engine = OcrEngine::TryCreateFromLanguage(&language).ok()?;
        Some(Self {
            engine,
            max_side: OcrEngine::MaxImageDimension().ok()?.min(2480) as i32,
            _apartment: apartment,
        })
    }

    fn read(&self, page: &PdfPage<'_>, first: GrayImage) -> Result<Candidates> {
        let mut first = Some(first);
        let orientations = if page.width() < page.height() {
            [
                Rotation::None,
                Rotation::Degrees90,
                Rotation::Degrees270,
                Rotation::Degrees180,
            ]
        } else {
            [
                Rotation::None,
                Rotation::Degrees180,
                Rotation::Degrees90,
                Rotation::Degrees270,
            ]
        };
        for rotation in orientations {
            let image = match first.take() {
                Some(image) => image,
                None => render(page, rotation, self.max_side)?,
            };
            let text = self.recognize(image)?;
            let labels: String = text
                .glyphs
                .iter()
                .map(|g| g.ch)
                .filter(|c| !c.is_whitespace())
                .collect();
            if ![
                "发票号",
                "开票日期",
                "价税合计",
                "小写",
                "大写",
                "销售方",
                "总金额",
                "应付金额",
            ]
            .iter()
            .any(|label| labels.contains(label))
            {
                continue;
            }
            let mut fields = Candidates::default();
            fields.add_fields(text);
            // A scale change can separate joined digits. For faint print, a
            // final high-contrast read can recover a dot without guessing cents.
            fields.number.retain(|s| matches!(s.len(), 8 | 20));
            for (edge, monochrome) in [(self.max_side.min(1754), false), (self.max_side, true)] {
                if !fields.number.is_empty() && !fields.amount.is_empty() {
                    break;
                }
                let mut retry_image = render(page, rotation, edge)?;
                if monochrome {
                    for value in retry_image.iter_mut() {
                        *value = if *value < 128 { 0 } else { 255 };
                    }
                }
                let mut retry = Candidates::default();
                retry.add_fields(self.recognize(retry_image)?);
                fields.number.extend(
                    retry
                        .number
                        .into_iter()
                        .filter(|s| matches!(s.len(), 8 | 20)),
                );
                fields.amount.extend(retry.amount);
                if fields.date.is_empty() {
                    fields.date = retry.date;
                }
                if fields.seller.is_empty() {
                    fields.seller = retry.seller;
                }
            }
            return Ok(fields);
        }
        Ok(Candidates::default())
    }

    pub(super) fn max_side(&self) -> u32 {
        self.max_side as u32
    }

    pub(super) fn recognize(&self, pixels: GrayImage) -> Result<PageText> {
        self.words(pixels).map_err(|err| message(err.to_string()))
    }

    fn words(&self, pixels: GrayImage) -> windows::core::Result<PageText> {
        let (width, height) = (pixels.width() as i32, pixels.height() as i32);
        let image = {
            let writer = DataWriter::new()?;
            writer.WriteBytes(&pixels)?;
            drop(pixels);
            SoftwareBitmap::CreateCopyFromBuffer(
                &writer.DetachBuffer()?,
                BitmapPixelFormat::Gray8,
                width,
                height,
            )?
        };
        let result = self.engine.RecognizeAsync(&image)?.join()?;
        image.Close()?;
        let mut glyphs = Vec::new();
        for line in result.Lines()? {
            let first = glyphs.len();
            let mut baseline = 0_f32;
            for word in line.Words()? {
                let bounds = word.BoundingRect()?;
                let text = word.Text()?.to_string_lossy();
                let step = bounds.Width / text.chars().count().max(1) as f32;
                baseline = baseline.max(bounds.Y + bounds.Height);
                for (i, ch) in text.chars().enumerate() {
                    glyphs.push(Glyph {
                        ch,
                        x: bounds.X + i as f32 * step,
                        y: 0.0,
                        width: step,
                        height: bounds.Height,
                    });
                }
            }
            normalize_line(&mut glyphs[first..], baseline);
        }
        Ok(PageText { glyphs })
    }
}

// Confine OCR punctuation corrections to one line. Never insert a missing
// digit or decimal separator, or reinterpret the PDF's own text layer.
fn normalize_line(glyphs: &mut [Glyph], baseline: f32) {
    for g in glyphs.iter_mut() {
        g.y = baseline;
        g.ch = super::normalized(g.ch);
    }
    for i in 0..glyphs.len() {
        let previous = i.checked_sub(1).map(|j| glyphs[j].ch);
        let after = &glyphs[i + 1..];
        let next = after.first().map(|g| g.ch);
        let ch = glyphs[i].ch;
        if matches!(ch, '·' | '.' | ',' | '、')
            && matches!(
                previous,
                Some('称' | '码' | '号' | '期' | '写' | '额' | ')')
            )
        {
            glyphs[i].ch = ':';
        } else if matches!(ch, '一' | '—' | '–')
            && glyphs[i].width > glyphs[i].height
            && (previous == Some('¥') || next == Some('¥'))
        {
            glyphs[i].ch = '-';
        } else if matches!(ch, 'Y' | 'Ｙ')
            && next.is_some_and(|c| c.is_ascii_digit())
            && matches!(previous, None | Some(':' | ')' | '-'))
        {
            glyphs[i].ch = '¥';
        } else if matches!(ch, '·' | ',' | '、')
            && previous.is_some_and(|c| c.is_ascii_digit())
            && after.len() >= 2
            && after[..2].iter().all(|g| g.ch.is_ascii_digit())
            && after
                .get(2)
                .is_none_or(|g| matches!(g.ch, '元' | '(' | ')'))
        {
            glyphs[i].ch = '.';
        }
    }
}

fn read_scan(
    page: &PdfPage<'_>,
    engine: Option<&Engine>,
    values: &mut Candidates,
    invoice_qr: &mut bool,
) -> Result<OcrStatus> {
    let image = render(page, Rotation::None, engine.map_or(2480, |e| e.max_side))?;
    *invoice_qr |= super::qr::read(&image, values);
    let Some(engine) = engine else {
        return Ok(OcrStatus::Unavailable);
    };
    let fields = engine.read(page, image)?;
    values.number.extend(fields.number);
    values.amount.extend(fields.amount);
    values.date.extend(fields.date);
    values.seller.extend(fields.seller);
    Ok(OcrStatus::Used)
}

fn render(page: &PdfPage<'_>, rotation: Rotation, long_side: i32) -> Result<GrayImage> {
    let (mut w, mut h) = (page.width().value, page.height().value);
    if matches!(rotation, Rotation::Degrees90 | Rotation::Degrees270) {
        std::mem::swap(&mut w, &mut h);
    }
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err(message("扫描页尺寸无效"));
    }
    // Align the gray row to four bytes so WinRT and PDFium agree on stride.
    let edge = long_side as f32;
    let width = (w / w.max(h) * edge).round() as i32 & !3;
    let height = (h / w.max(h) * edge).round() as i32;
    if width < 4 || height < 1 {
        return Err(message("扫描页比例无效"));
    }
    let mut pixels = GrayImage::new(width as u32, height as u32);
    {
        let mut bitmap = PdfBitmap::from_bytes(width, height, PdfBitmapFormat::Gray, &mut pixels)?;
        page.render_into_bitmap_with_config(
            &mut bitmap,
            &PdfRenderConfig::new()
                .set_fixed_size(width, height)
                .rotate(rotation, false)
                // PDFium leaves Gray8 bitmaps white with the default RGB swap.
                .set_reverse_byte_order(false)
                .use_grayscale_rendering(true)
                .limit_render_image_cache_size(true),
        )?;
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_repairs_only_local_punctuation_without_inventing_missing_cents() {
        for (original, expected) in [
            ("发票号码．００００１２３４", "发票号码:00001234"),
            ("开票日期，2026年01月01日", "开票日期:2026年01月01日"),
            ("销售方名称、测试公司", "销售方名称:测试公司"),
            ("￥１，２３４，５０", "¥1,234.50"),
            ("一￥12·34", "-¥12.34"),
            ("Y71.81", "¥71.81"),
            ("￥1234", "¥1234"),
            ("￥1,23.45", "¥1,23.45"),
            ("￥7，16生45", "¥7,16生45"),
        ] {
            let mut glyphs = original
                .chars()
                .map(|ch| Glyph {
                    ch,
                    x: 0.0,
                    y: 0.0,
                    width: 8.0,
                    height: if ch == '一' { 2.0 } else { 9.0 },
                })
                .collect::<Vec<_>>();
            normalize_line(&mut glyphs, 12.0);
            assert_eq!(glyphs.iter().map(|g| g.ch).collect::<String>(), expected);
        }
    }
}
