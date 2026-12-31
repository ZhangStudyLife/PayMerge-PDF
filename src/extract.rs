use crate::{
    Result, message,
    model::{InvoiceData, Money, Recognition},
    pdf,
};
use chrono::NaiveDate;
use pdfium_render::prelude::PdfPage;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::LazyLock};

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
        let height = first.height.max(1.0);
        let count = 1 + remaining[1..]
            .iter()
            .take_while(|g| (y - g.y).abs() <= (height.min(g.height) * 0.6).max(3.0))
            .count();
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

    fn after(&self, index: usize, count: usize) -> String {
        self.glyphs[index + count..].iter().map(|g| g.ch).collect()
    }

    fn name_after(&self, index: usize, count: usize) -> String {
        let mut value = String::new();
        let mut previous = &self.glyphs[index + count - 1];
        for glyph in &self.glyphs[index + count..] {
            if glyph.x - previous.x - previous.width > previous.height.max(glyph.height) * 2.0 {
                break;
            }
            value.push(glyph.ch);
            previous = glyph;
        }
        value
    }
}

static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^0-9A-Za-z])([0-9]{8,20})(?:[^0-9A-Za-z]|$)").unwrap());
static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9]{4})[-年/.]([0-9]{1,2})[-月/.]([0-9]{1,2})日?").unwrap());
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^0-9A-Za-z])(-?[0-9][0-9,]*\.[0-9]{2})(?:[^0-9]|$)").unwrap()
});

fn numbers(text: &str) -> Vec<String> {
    NUMBER
        .captures_iter(text)
        .map(|m| m[1].to_owned())
        .collect()
}

fn dates(text: &str) -> Vec<String> {
    DATE.captures_iter(text)
        .filter_map(|m| {
            NaiveDate::from_ymd_opt(m[1].parse().ok()?, m[2].parse().ok()?, m[3].parse().ok()?)
                .map(|date| date.format("%Y-%m-%d").to_string())
        })
        .collect()
}

fn amounts(text: &str) -> Vec<Money> {
    AMOUNT
        .captures_iter(text)
        .filter_map(|m| Money::parse(&m[1]))
        .collect()
}

// Limit every candidate to the labelled row, or its immediately adjacent value row.
fn labelled<T>(rows: &[Line], labels: &[&str], parse: fn(&str) -> Vec<T>) -> Vec<T> {
    let mut values = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        for label in labels {
            for start in row.anchors(label) {
                let direct = parse(&row.after(start, label.chars().count()));
                if !direct.is_empty() {
                    values.extend(direct);
                    continue;
                }
                if let Some(next) = rows.get(row_index + 1)
                    && next.y - row.y <= row.height * 2.2
                {
                    let left = row.glyphs[start].x;
                    let text: String = next
                        .glyphs
                        .iter()
                        .filter(|g| g.x >= left - 2.0)
                        .map(|g| g.ch)
                        .collect();
                    values.extend(parse(&text));
                }
            }
        }
    }
    values
}

fn seller_name(text: &str) -> Option<String> {
    let mut value = text.trim_start_matches([':', '(', ')']).to_owned();
    for stop in [
        "统一社会",
        "纳税人",
        "识别号",
        "税号",
        "地址",
        "电话",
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
            .filter(|(row, i)| row.glyphs[*i].x >= x - 2.0)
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
    fn add(&mut self, mut page: PageText) {
        let rows = lines(&mut page);
        self.page_count += 1;
        self.has_text |= !rows.is_empty();
        self.number
            .extend(labelled(&rows, &["发票号码", "发票号"], numbers));
        self.date.extend(labelled(&rows, &["开票日期"], dates));
        let precise = labelled(&rows, &["小写"], amounts);
        self.amount.extend(if precise.is_empty() {
            labelled(
                &rows,
                &["价税合计", "总金额", "合计金额", "应付金额"],
                amounts,
            )
        } else {
            precise
        });
        self.seller.extend(sellers(&rows));
    }

    fn finish(self) -> InvoiceData {
        InvoiceData {
            page_count: self.page_count,
            has_text: self.has_text,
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

fn visit_pages(path: &Path, mut visit: impl FnMut(PageText)) -> Result<()> {
    let document = pdf::engine()?.load_pdf_from_file(path, None)?;
    if document.pages().is_empty() {
        return Err(message("PDF 没有页面"));
    }
    // PdfPages::iter() silently stops on a failed page load, hiding later conflicts.
    for index in document.pages().as_range() {
        visit(page_text(&document.pages().get(index)?)?);
    }
    Ok(())
}

pub fn read_pages(path: &Path) -> Result<Vec<PageText>> {
    let mut pages = Vec::new();
    visit_pages(path, |page| pages.push(page))?;
    Ok(pages)
}

pub fn extract_invoice(path: &Path) -> Result<InvoiceData> {
    let mut candidates = Candidates::default();
    visit_pages(path, |page| candidates.add(page))?;
    Ok(candidates.finish())
}
