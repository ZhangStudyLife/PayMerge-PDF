//! Optional cross-check of one payment per screenshot. Never changes invoice data.
use super::{Money, PageText, Recognition, amount, lines, ocr::Engine};
use crate::{Result, merge::record_preview, message};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};

#[derive(Debug, Default, Serialize)]
pub struct RecordGroup {
    pub amounts: Vec<Recognition<Money>>,
    pub total: Option<Money>,
    pub duplicate: bool,
}

#[derive(Debug, Serialize)]
pub struct RecordCheck {
    pub purchases: RecordGroup,
    pub payments: RecordGroup,
}

fn paid_value(text: &str) -> Option<Money> {
    let text = text.trim_start_matches(':');
    // Windows Chinese OCR sometimes reads the isolated debit dash as 一.
    // Only the magnitude of a labelled, outgoing payment is used here.
    let text = text.strip_prefix(['一', '—']).unwrap_or(text);
    let (Money(cents), rest) = amount(text)?;
    if !matches!(rest, "" | "元" | "(含运费)" | "元(含运费)") {
        return None;
    }
    // A payment statement often displays the outgoing debit as a negative number.
    Some(Money(cents.checked_abs()?))
}

fn paid_amount(mut page: PageText) -> Recognition<Money> {
    const PAID: &[&str] = &[
        "实际支付金额",
        "实际付款金额",
        "实付金额",
        "实际付款",
        "实际支付",
        "实付款",
        "实付",
        "付款金额",
        "支付金额",
        "扣款金额",
    ];
    let rows = lines(&mut page);
    let mut values = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let text: String = row.glyphs.iter().map(|g| g.ch).collect();
        if [
            "退款成功",
            "已退款",
            "已全额退款",
            "已退回",
            "退款金额",
            "交易关闭",
            "支付失败",
            "付款失败",
            "未付款",
            "未支付",
            "已取消",
            "退款中",
            "已撤销",
            "待付款",
            "待支付",
        ]
        .iter()
        .any(|s| text.contains(s))
        {
            return Recognition::Missing;
        }
        let paid = PAID.iter().find_map(|label| text.strip_prefix(label));
        let success = matches!(text.as_str(), "支付成功" | "付款成功" | "扣款成功");
        if paid.is_none() && !success {
            continue;
        }
        let value = paid.unwrap_or("").trim_start_matches(':');
        let parsed = if value.is_empty() {
            rows.get(i + 1)
                .filter(|next| next.y - row.y <= row.height.max(next.height) * 3.5)
                .and_then(|next| {
                    let next: String = next.glyphs.iter().map(|g| g.ch).collect();
                    // A success banner alone is too weak a signal for an unlabelled price.
                    if success && !next.starts_with(['¥', '-', '一', '—']) {
                        return None;
                    }
                    paid_value(&next)
                })
        } else {
            paid_value(value)
        };
        if let Some(value) = parsed {
            values.push(value);
        }
    }
    Recognition::from_candidates(values)
}

impl RecordGroup {
    fn read<P: AsRef<Path>>(engine: &Engine, paths: &[P]) -> Result<Self> {
        let mut group = Self::default();
        let mut seen = HashSet::new();
        for path in paths {
            let path = path.as_ref();
            let side = engine.max_side();
            let rgb = record_preview(path, side, side).map_err(|err| {
                message(format!(
                    "{}：{err}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ))
            })?;
            let key = (rgb.dimensions(), Sha256::digest(rgb.as_raw()));
            if !seen.insert(key) {
                group.duplicate = true;
                group.amounts.push(Recognition::Missing);
                continue;
            }
            let gray = image::imageops::grayscale(&rgb);
            drop(rgb);
            group.amounts.push(paid_amount(engine.recognize(gray)?));
        }
        if !group.amounts.is_empty() {
            group.total = group.amounts.iter().try_fold(Money(0), |sum, field| {
                sum.0.checked_add(field.value()?.0).map(Money)
            });
        }
        Ok(group)
    }
}

/// Returns None when the on-device Simplified Chinese OCR engine is unavailable.
pub fn check_records<P: AsRef<Path>>(
    purchases: &[P],
    payments: &[P],
) -> Result<Option<RecordCheck>> {
    let Some(engine) = Engine::new() else {
        return Ok(None);
    };
    Ok(Some(RecordCheck {
        purchases: RecordGroup::read(&engine, purchases)?,
        payments: RecordGroup::read(&engine, payments)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Glyph;

    fn read(lines: &[&str]) -> Recognition<Money> {
        let mut glyphs = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            glyphs.extend(line.chars().enumerate().map(|(j, ch)| Glyph {
                ch,
                x: j as f32 * 10.0,
                y: i as f32 * 16.0,
                height: 10.0,
                width: 10.0,
            }));
        }
        paid_amount(PageText { glyphs })
    }

    #[test]
    fn prefers_labelled_payment_over_pricing_discounts_and_balances() {
        for rows in [
            ["订单金额：￥20.00", "实付款：￥１２．３０", "优惠：￥7.70"],
            ["付款金额", "-12.30", "账户余额：￥123.45"],
            ["支付成功", "￥12.30", "支付方式：余额"],
            ["支付成功", "一12.30", "支付方式：储蓄卡"],
        ] {
            assert_eq!(read(&rows), Recognition::Recognized(Money(1230)));
        }
        assert!(matches!(
            read(&["实付：2.00", "实付：3.00"]),
            Recognition::Conflict(_)
        ));
        for rows in [
            ["订单金额￥38.00", "优惠￥3.00"],
            ["实付：￥12.30", "已退款"],
            ["待支付", "付款金额：￥18.00"],
            ["未付款", "付款金额：￥18.00"],
            ["实付款：1230", "支付方式：银行卡"],
            ["支付成功", "12.30"],
            ["实付：12.30万", "￥0.10"],
        ] {
            assert_eq!(read(&rows), Recognition::Missing);
        }
    }
}
