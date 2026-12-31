//! Parse formal RMB words without guessing omitted units or rounding.
use crate::model::Money;

fn digit(ch: char) -> Option<i64> {
    Some(match ch {
        '壹' => 1,
        '贰' | '貳' => 2,
        '叁' | '參' => 3,
        '肆' => 4,
        '伍' => 5,
        '陆' | '陸' => 6,
        '柒' => 7,
        '捌' => 8,
        '玖' => 9,
        _ => return None,
    })
}

// One group of up to four digits. A skipped place needs 零 so that an
// ambiguous expression like 壹佰伍 cannot silently become 105 or 150.
fn group(text: &str, follows_group: bool) -> Option<i64> {
    let mut chars = text.chars().peekable();
    let mut previous = 0;
    let mut sum = 0;
    while let Some(ch) = chars.next() {
        let gap = ch == '零';
        let value = digit(if gap { chars.next()? } else { ch })?;
        let place = match chars.peek() {
            Some('仟') => 1000,
            Some('佰') => 100,
            Some('拾') => 10,
            _ => 1,
        };
        if previous == 0 {
            if (!follows_group && gap) || (follows_group && place < 1000 && !gap) {
                return None;
            }
        } else if place >= previous || gap != (previous > place * 10) {
            return None;
        }
        if place > 1 {
            chars.next();
        }
        sum += value * place;
        previous = place;
    }
    (sum > 0).then_some(sum)
}

fn yuan(mut text: &str) -> Option<i64> {
    if text == "零" {
        return Some(0);
    }
    // At most three groups, so conversion to cents also fits in i64.
    let mut sum = 0;
    for (unit, scale) in [(['亿', '億'], 100_000_000), (['万', '萬'], 10_000)] {
        if let Some((part, rest)) = text.split_once(unit) {
            sum += group(part, sum > 0)? * scale;
            text = rest;
        }
    }
    if !text.is_empty() {
        sum += group(text, sum > 0)?;
    }
    (sum > 0).then_some(sum)
}

fn cents(text: &str) -> Option<i64> {
    let mut chars = text.chars();
    let first = digit(chars.next()?)?;
    match chars.next()? {
        '分' if chars.as_str().is_empty() => Some(first),
        '角' if matches!(chars.as_str(), "" | "整" | "正") => Some(first * 10),
        '角' => {
            let second = digit(chars.next()?)?;
            (chars.as_str() == "分").then_some(first * 10 + second)
        }
        _ => None,
    }
}

pub(super) fn uppercase(text: &str) -> Option<(Money, &str)> {
    let text = text.strip_prefix(['ⓧ', 'Ⓧ', '⊗']).unwrap_or(text);
    let (negative, text) = super::signed(text, "人民币");
    let words = text
        .split(['(', ',', '、', '/', '|', ';', '；'])
        .next()?
        .split("小写")
        .next()?;
    let value = match words.split_once(['元', '圆', '圓']) {
        Some((whole, "整" | "正")) => yuan(whole)? * 100,
        Some((whole, change)) => {
            yuan(whole)? * 100 + cents(change.strip_prefix('零').unwrap_or(change))?
        }
        None => cents(words)?,
    };
    Some((
        Money(if negative { -value } else { value }),
        &text[words.len()..],
    ))
}
