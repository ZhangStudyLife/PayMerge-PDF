use crate::{
    Result, message,
    model::{InvoiceData, Money, Recognition},
    pdf,
};
use pdfium_render::prelude::PdfPage;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[cfg(windows)]
mod ocr;
#[cfg(windows)]
mod qr;
#[cfg(windows)]
mod receipts;
#[cfg(windows)]
pub use receipts::{RecordCheck, RecordGroup, check_records};
mod rmb;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Glyph {
    pub ch: char,
    pub x: f32,
    /// Baseline distance from the top of the page; punctuation has a much smaller ink box.
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageText {
    pub glyphs: Vec<Glyph>,
}

#[derive(Debug)]
struct Line<'a> {
    glyphs: &'a [Glyph],
    y: f32,
    height: f32,
}

fn normalized(c: char) -> char {
    match c {
        '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap(),
        '：' => ':',
        '（' => '(',
        '）' => ')',
        '￥' => '¥',
        '，' => ',',
        '．' => '.',
        '／' => '/',
        '－' | '−' | '﹣' => '-',
        '％' => '%',
        _ => c,
    }
}

fn lines(page: &mut PageText) -> Vec<Line<'_>> {
    page.glyphs.retain_mut(|glyph| {
        glyph.ch = normalized(glyph.ch);
        !glyph.ch.is_whitespace() && !glyph.ch.is_control()
    });
    page.glyphs.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
    let mut remaining = page.glyphs.as_mut_slice();
    let mut output = Vec::new();
    while let Some(first) = remaining.first() {
        let y = first.y;
        // Keep an entire baseline together. Using individual ink heights here
        // can split a name at its colon when a vertical heading sits nearby.
        let mut height = 0.0;
        let mut count = 0;
        for baseline in remaining.chunk_by(|a, b| a.y == b.y) {
            let tallest = baseline.iter().map(|g| g.height).fold(1.0, f32::max);
            if count == 0 {
                height = tallest;
            } else if (y - baseline[0].y).abs() > (height.min(tallest) * 0.6).max(3.0) {
                break;
            }
            count += baseline.len();
        }
        let (glyphs, rest) = remaining.split_at_mut(count);
        glyphs.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
        output.push(Line { glyphs, y, height });
        remaining = rest;
    }
    output
}

impl Line<'_> {
    fn anchors(&self, label: &str) -> impl Iterator<Item = usize> {
        self.glyphs
            .windows(label.chars().count())
            .enumerate()
            .filter_map(move |(i, part)| part.iter().map(|g| g.ch).eq(label.chars()).then_some(i))
    }

    fn is_reference(&self, index: usize, label: &str) -> bool {
        // A red invoice can mention the original blue invoice in its remarks.
        let before: String = self.glyphs[..index].iter().map(|g| g.ch).collect();
        if matches!(label, "大写" | "小写" | "总金额" | "合计金额" | "应付金额")
            && !before.contains("价税合计")
            && ["税额", "不含税", "未税", "税前"]
                .iter()
                .any(|s| before.contains(s))
        {
            return true;
        }
        ["原", "原始", "对应", "红冲"]
            .iter()
            .any(|s| before.ends_with(s))
            || ["备注", "蓝字", "原票", "原发票", "正数发票", "被冲红"]
                .iter()
                .any(|label| before.contains(label))
    }

    fn field(&self, start: usize, label: &str, next: Option<&Line<'_>>) -> Option<String> {
        let mut end = start + label.chars().count();
        let suffix = match label {
            "发票号" => "码",
            "小写" | "大写" => "金额",
            _ => "",
        };
        let length = suffix.chars().count();
        if self.glyphs[end..]
            .iter()
            .take(length)
            .map(|g| g.ch)
            .eq(suffix.chars())
        {
            end += length;
        }
        while self
            .glyphs
            .get(end)
            .is_some_and(|g| matches!(g.ch, ':' | ')'))
        {
            end += 1;
        }
        let height = self.glyphs[start].height.max(1.0);
        let direct = cell(&self.glyphs[end..], height, true)?;
        // Read below only for an empty cell or a row of column headings.
        if !matches!(
            direct.trim_end_matches(':'),
            "" | "开票日期" | "发票号码" | "发票代码" | "校验码" | "价税合计"
        ) {
            return Some(direct);
        }
        if let Some(next) = next
            && next.y - self.y <= height * 2.2
        {
            let left = self.glyphs[start].x - height * 0.5;
            let right = self.glyphs[end - 1].x + self.glyphs[end - 1].width;
            let index = next.glyphs.partition_point(|g| g.x < left);
            if let Some(first) = next.glyphs.get(index)
                && first.x <= right + height * 2.0
                && (index == 0
                    || first.x - next.glyphs[index - 1].x - next.glyphs[index - 1].width > height)
            {
                return cell(&next.glyphs[index..], height, false);
            }
        }
        None
    }

    fn name_after(&self, index: usize, count: usize) -> String {
        let mut value = String::new();
        let mut previous = &self.glyphs[index + count - 1];
        for glyph in &self.glyphs[index + count..] {
            // The seller label and value can be drawn in separate table cells.
            let gap_limit = if value.is_empty() || value == ":" {
                self.glyphs[index].height * 6.0
            } else {
                previous.height.max(glyph.height) * 2.0
            };
            if glyph.x - previous.x - previous.width > gap_limit {
                break;
            }
            value.push(glyph.ch);
            previous = glyph;
        }
        value
    }

    fn company_label(&self, index: usize) -> bool {
        // Standalone 名称 or part of the seller heading, never 项目名称 / 商品名称.
        let Some(previous) = self.glyphs[..index].last() else {
            return true;
        };
        let name = &self.glyphs[index];
        name.x - previous.x - previous.width > name.height * 0.5
            || matches!(previous.ch, '销' | '售' | '信' | '息' | ':')
            || (previous.ch == '方'
                && !(index >= 2 && matches!(self.glyphs[index - 2].ch, '购' | '买')))
    }
}

fn cell(glyphs: &[Glyph], height: f32, inline: bool) -> Option<String> {
    let mut value = String::new();
    for (i, glyph) in glyphs.iter().enumerate() {
        if i > 0 {
            let previous = &glyphs[i - 1];
            let digits = previous.ch.is_ascii_digit() && glyph.ch.is_ascii_digit();
            // Interleaving two overprinted 8-digit numbers by x can produce
            // a plausible 16-digit number that was never printed.
            if digits && glyph.x - previous.x < previous.width * 0.5 {
                return None;
            }
            if glyph.x - previous.x - previous.width > height * 1.5
                && !matches!(value.as_str(), "¥" | "-" | "¥-" | "-¥" | "人民币")
            {
                if inline && digits {
                    return None;
                }
                break;
            }
        }
        value.push(glyph.ch);
    }
    Some(value)
}

fn digits(text: &str) -> (&str, &str) {
    text.split_at(text.bytes().take_while(u8::is_ascii_digit).count())
}

fn numeric_suffix(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '.' | '-' | '%' | '¥' | '_' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
}

fn number(text: &str) -> Option<(String, &str)> {
    let text = ["№", "No.", "NO."]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text);
    let (number, rest) = digits(text);
    ((8..=20).contains(&number.len()) && !rest.starts_with(numeric_suffix))
        .then(|| (number.to_owned(), rest))
}

// PDF glyph filtering also removes the space before an optional HH:MM[:SS].
fn before_clock(text: &str) -> Option<&str> {
    let (head, rest) = text.split_once(':')?;
    let (date, hour) = head.split_at_checked(head.len().checked_sub(2)?)?;
    let (minute, second) = rest.split_once(':').unwrap_or((rest, "00"));
    let valid = |part: &str, limit: u8| {
        part.len() == 2
            && part.bytes().all(|b| b.is_ascii_digit())
            && part.parse::<u8>().is_ok_and(|n| n < limit)
    };
    (valid(hour, 24) && valid(minute, 60) && valid(second, 60)).then_some(date)
}

fn date(text: &str) -> Option<(String, &str)> {
    let text = before_clock(text).unwrap_or(text);
    let (first, rest) = digits(text);
    let (year, month, day, rest) = match first.len() {
        8 => (&first[..4], &first[4..6], &first[6..], rest),
        4 => {
            let separator = rest.chars().next()?;
            let second = match separator {
                '年' => '月',
                '-' | '/' | '.' => separator,
                _ => return None,
            };
            let (month, rest) = digits(rest.strip_prefix(separator)?);
            let (day, rest) = digits(rest.strip_prefix(second)?);
            if month.len() > 2 || day.len() > 2 {
                return None;
            }
            (first, month, day, rest.strip_prefix('日').unwrap_or(rest))
        }
        _ => return None,
    };
    if year == "0000" || rest.starts_with(numeric_suffix) || rest.starts_with(['年', '月', '日'])
    {
        return None;
    }
    let date = time::Date::from_calendar_date(
        year.parse().ok()?,
        month.parse::<u8>().ok()?.try_into().ok()?,
        day.parse().ok()?,
    )
    .ok()?;
    Some((date.to_string(), rest))
}

// Allow the minus sign on either side of a single currency prefix.
fn signed<'a>(text: &'a str, currency: &str) -> (bool, &'a str) {
    let without_currency = text.strip_prefix(currency);
    let body = without_currency.unwrap_or(text);
    for sign in ["(负数)", "负数", "负", "-"] {
        if let Some(rest) = body.strip_prefix(sign) {
            let value = if without_currency.is_some() {
                rest
            } else {
                rest.strip_prefix(currency).unwrap_or(rest)
            };
            return (true, value);
        }
    }
    (false, body)
}

fn amount(text: &str) -> Option<(Money, &str)> {
    let text = text.strip_prefix("人民币").unwrap_or(text);
    let (negative, text) = signed(text, "¥");
    let (whole, fraction) = text.split_once('.')?;
    let mut groups = whole.split(',');
    let first = groups.next()?;
    if first.is_empty()
        || (whole.contains(',') && first.len() > 3)
        || groups.any(|group| group.len() != 3)
        || !whole.bytes().all(|b| b.is_ascii_digit() || b == b',')
    {
        return None;
    }
    let (fraction, rest) = digits(fraction);
    if fraction.len() != 2
        || rest.starts_with(numeric_suffix)
        || rest.starts_with(['角', '分', '万', '亿', '萬', '億'])
    {
        return None;
    }
    let value = Money::parse(&text[..text.len() - rest.len()])?;
    Some((if negative { Money(-value.0) } else { value }, rest))
}

// Only parse the beginning of a labelled value. Skipping over unrelated text
// could silently turn an order number, tax identifier or item price into a total.
fn labelled<T>(
    rows: &[Line],
    labels: &[&str],
    parse: fn(&str) -> Option<(T, &str)>,
    values: &mut Vec<T>,
) -> bool {
    let mut found = false;
    for (row_index, row) in rows.iter().enumerate() {
        for label in labels {
            for start in row.anchors(label) {
                if row.is_reference(start, label) {
                    continue;
                }
                found = true;
                let Some(field) = row.field(start, label, rows.get(row_index + 1)) else {
                    continue;
                };
                let initial = values.len();
                let mut text = field.as_str();
                loop {
                    let Some((value, rest)) = parse(text) else {
                        // Reject a truncated list such as "12345678/123".
                        if text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '¥'))
                        {
                            values.truncate(initial);
                        }
                        break;
                    };
                    values.push(value);
                    let Some(next) = rest.strip_prefix([',', '、', '/', '|', ';', '；']) else {
                        break;
                    };
                    text = next;
                }
            }
        }
    }
    found
}

fn seller_name(text: &str) -> Option<String> {
    let mut value = text.trim_start_matches(':').to_owned();
    for stop in [
        "统一社会信用代码",
        "纳税人识别号",
        "识别号:",
        "税号:",
        "地址、电话:",
        "地址:",
        "电话:",
        "开户行及账号:",
        "名称:",
    ] {
        if let Some(index) = value.find(stop) {
            value.truncate(index);
        }
    }
    (value.chars().count() >= 4
        && value
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
    .then_some(value)
}

fn sellers(rows: &[Line]) -> Vec<String> {
    let mut output = Vec::new();
    for row in rows {
        for index in row.anchors("销售方名称") {
            if let Some(value) = seller_name(&row.name_after(index, 5)) {
                output.push(value);
            }
        }
    }
    if !output.is_empty() {
        return output;
    }
    let mut anchors = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        for start in row.anchors("销售方") {
            anchors.push((row.glyphs[start].x, row.y));
        }
        // Vertical “销售方信息” labels in current electronic invoice templates.
        for glyph in row.glyphs.iter().filter(|g| g.ch == '销') {
            if rows[index + 1..]
                .iter()
                .take_while(|r| r.y - row.y < glyph.height * 3.5)
                .any(|r| {
                    r.glyphs
                        .iter()
                        .any(|g| g.ch == '售' && (g.x - glyph.x).abs() < glyph.height)
                })
            {
                anchors.push((glyph.x, row.y));
            }
        }
    }
    for (x, y) in anchors {
        let nearest = rows
            .iter()
            .filter(|row| (row.y - y).abs() < row.height * 8.0)
            .flat_map(|row| row.anchors("名称").map(move |i| (row, i)))
            .filter(|(row, i)| row.glyphs[*i].x >= x - 2.0 && row.company_label(*i))
            .min_by(|(a, ia), (b, ib)| {
                ((a.y - y).abs() + (a.glyphs[*ia].x - x).abs() * 0.1)
                    .total_cmp(&((b.y - y).abs() + (b.glyphs[*ib].x - x).abs() * 0.1))
            });
        if let Some((row, index)) = nearest
            && let Some(value) = seller_name(&row.name_after(index, 2))
        {
            output.push(value);
        }
    }
    output
}

#[derive(Default)]
struct Candidates {
    page_count: usize,
    has_text: bool,
    number: Vec<String>,
    date: Vec<String>,
    amount: Vec<Money>,
    seller: Vec<String>,
}

impl Candidates {
    fn add(&mut self, page: PageText) {
        self.page_count += 1;
        self.has_text |= page
            .glyphs
            .iter()
            .any(|g| !g.ch.is_whitespace() && !g.ch.is_control());
        self.add_fields(page);
    }

    fn add_fields(&mut self, mut page: PageText) {
        let rows = lines(&mut page);
        labelled(&rows, &["发票号"], number, &mut self.number);
        labelled(&rows, &["开票日期"], date, &mut self.date);
        // Keep both printed totals. Even a one-cent mismatch needs review.
        let decimal = labelled(&rows, &["价税合计", "小写"], amount, &mut self.amount);
        let uppercase = labelled(
            &rows,
            &["价税合计", "大写"],
            rmb::uppercase,
            &mut self.amount,
        );
        // A missing tax-inclusive total must not fall through to a net subtotal.
        if !decimal && !uppercase && !rows.iter().any(|row| row.anchors("税额").next().is_some())
        {
            labelled(
                &rows,
                &["总金额", "合计金额", "应付金额"],
                amount,
                &mut self.amount,
            );
        }
        self.seller.extend(sellers(&rows));
    }

    fn finish(self) -> InvoiceData {
        InvoiceData {
            page_count: self.page_count,
            has_text: self.has_text,
            ocr: None,
            invoice_qr: false,
            number: Recognition::from_candidates(self.number),
            date: Recognition::from_candidates(self.date),
            amount: Recognition::from_candidates(self.amount),
            seller: Recognition::from_candidates(self.seller),
        }
    }
}

pub fn from_pages(pages: &[PageText]) -> InvoiceData {
    let mut candidates = Candidates::default();
    for page in pages {
        candidates.add(page.clone());
    }
    candidates.finish()
}

pub(crate) fn page_text(page: &PdfPage<'_>) -> Result<PageText> {
    let height = page.height().value;
    let text = page.text()?;
    let chars = text.chars();
    let mut glyphs = Vec::with_capacity(chars.len());
    for character in chars.iter() {
        if let Some(ch) = character.unicode_char()
            && !ch.is_whitespace()
            && !ch.is_control()
        {
            let bounds = character.tight_bounds()?;
            glyphs.push(Glyph {
                ch,
                x: bounds.left().value,
                y: height - character.origin_y()?.value,
                width: bounds.width().value,
                height: bounds.height().value,
            });
        }
    }
    Ok(PageText { glyphs })
}

fn visit_pages(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
    mut visit: impl FnMut(&PdfPage<'_>, PageText),
) -> Result<()> {
    let document = pdf::engine()?.load_pdf_from_file(path, None)?;
    if document.pages().is_empty() {
        return Err(message("PDF 没有页面"));
    }
    // PdfPages::iter() silently stops on a failed page load, hiding later conflicts.
    for index in document.pages().as_range() {
        if cancelled() {
            return Err(message("已取消识别"));
        }
        let page = document.pages().get(index)?;
        visit(&page, page_text(&page)?);
    }
    Ok(())
}

pub fn read_pages(path: &Path) -> Result<Vec<PageText>> {
    let mut pages = Vec::new();
    visit_pages(path, &|| false, |_, text| pages.push(text))?;
    Ok(pages)
}

pub fn extract_invoice(path: &Path) -> Result<InvoiceData> {
    extract_with_ocr(path, true, &|| false)
}

pub fn extract_with_ocr(
    path: &Path,
    enable_ocr: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<InvoiceData> {
    #[cfg(windows)]
    {
        ocr::extract(path, enable_ocr, cancelled)
    }
    #[cfg(not(windows))]
    {
        let _ = enable_ocr;
        let mut candidates = Candidates::default();
        visit_pages(path, cancelled, |_, text| candidates.add(text))?;
        Ok(candidates.finish())
    }
}
