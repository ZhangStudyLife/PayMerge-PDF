use crate::{Result, message};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Money(pub i64);

impl Money {
    pub fn parse(input: &str) -> Option<Self> {
        let mut text = input.trim();
        let sign = ['-', '－', '−'];
        let currency = ['¥', '￥'];
        let negative = if let Some(rest) = text.strip_prefix(sign) {
            let rest = rest.trim_start();
            text = rest.strip_prefix(currency).unwrap_or(rest).trim_start();
            true
        } else {
            text = text.strip_prefix(currency).unwrap_or(text).trim_start();
            if let Some(rest) = text.strip_prefix(sign) {
                text = rest.trim_start();
                true
            } else {
                false
            }
        };
        // Validate each thousands group before removing separators. Never join two amounts.
        let mut value = 0_i64;
        let mut grouped = false;
        let mut whole_digits = 0;
        let mut decimals = None;
        for ch in text.chars() {
            let digit = match ch {
                '0'..='9' => ch as i64 - '0' as i64,
                '０'..='９' => ch as i64 - '０' as i64,
                ',' | '，' if decimals.is_none() => {
                    if !(1..=3).contains(&whole_digits) || (grouped && whole_digits != 3) {
                        return None;
                    }
                    grouped = true;
                    whole_digits = 0;
                    continue;
                }
                '.' | '．' if decimals.is_none() => {
                    decimals = Some(0);
                    continue;
                }
                _ => return None,
            };
            if let Some(count) = &mut decimals {
                if *count == 2 {
                    return None;
                }
                *count += 1;
            } else {
                whole_digits += 1;
            }
            value = value
                .checked_mul(10)?
                .checked_add(if negative { -digit } else { digit })?;
        }
        if whole_digits == 0 || (grouped && whole_digits != 3) || decimals == Some(0) {
            return None;
        }
        Some(Self(value.checked_mul(match decimals {
            None => 100,
            Some(1) => 10,
            _ => 1,
        })?))
    }

    pub fn filename_value(self) -> String {
        if self.0 % 100 == 0 {
            (self.0 / 100).to_string()
        } else {
            self.to_string()
        }
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let amount = self.0.unsigned_abs();
        write!(
            f,
            "{}{}.{:02}",
            if self.0 < 0 { "-" } else { "" },
            amount / 100,
            amount % 100
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "values", rename_all = "snake_case")]
pub enum Recognition<T> {
    Missing,
    Recognized(T),
    Conflict(Vec<T>),
}

impl<T: Clone + PartialEq> Recognition<T> {
    pub fn from_candidates(values: Vec<T>) -> Self {
        let mut unique = Vec::new();
        for value in values {
            if !unique.contains(&value) {
                unique.push(value);
            }
        }
        match unique.len() {
            0 => Self::Missing,
            1 => Self::Recognized(unique.remove(0)),
            _ => Self::Conflict(unique),
        }
    }

    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Recognized(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrStatus {
    Skipped,
    Used,
    Unavailable,
    Failed,
    Partial,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoiceData {
    pub page_count: usize,
    /// Only the original PDF text layer counts here, even when OCR succeeds.
    pub has_text: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr: Option<OcrStatus>,
    #[serde(default)]
    pub invoice_qr: bool,
    pub number: Recognition<String>,
    pub date: Recognition<String>,
    pub amount: Recognition<Money>,
    pub seller: Recognition<String>,
}

impl InvoiceData {
    pub fn needs_review(&self) -> bool {
        self.ocr.is_some()
            || self.invoice_qr
            || self.number.value().is_none()
            || self.amount.value().is_none()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Review {
    pub number: String,
    pub amount: String,
    pub confirmed: bool,
}

impl Review {
    pub fn from_invoice(data: &InvoiceData) -> Self {
        Self {
            number: data.number.value().cloned().unwrap_or_default(),
            amount: data
                .amount
                .value()
                .map(ToString::to_string)
                .unwrap_or_default(),
            confirmed: false,
        }
    }

    pub fn validated(&self, data: &InvoiceData) -> Result<(String, Money)> {
        let number = self.number.trim();
        if !(8..=20).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(message("请填写 8～20 位数字的完整发票号码"));
        }
        let amount =
            Money::parse(&self.amount).ok_or_else(|| message("金额须为最多两位小数的数字"))?;
        if data.needs_review() && !self.confirmed {
            if data.ocr.is_some() {
                return Err(message("发票包含扫描页，请核对票号、金额和正负号后确认"));
            }
            return Err(message(
                "关键字段未识别或存在冲突，请核对票面、补填后勾选确认",
            ));
        }
        Ok((number.to_owned(), amount))
    }
}

pub fn filename(name: &str, student_id: &str, amount: Money, number: &str) -> Result<String> {
    crate::config::validate_personal(name, "姓名")?;
    crate::config::validate_personal(student_id, "学号")?;
    if number.len() < 4 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(message("发票号码无效"));
    }
    Ok(format!(
        "{name}_{student_id}_{}_{}.pdf",
        amount.filename_value(),
        &number[number.len() - 4..]
    ))
}
