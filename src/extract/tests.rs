use super::*;

fn invoice(rows: &[(&str, f32, f32)]) -> InvoiceData {
    let mut glyphs = Vec::new();
    for &(text, x, y) in rows {
        glyphs.extend(text.chars().enumerate().map(|(i, ch)| Glyph {
            ch,
            x: x + 7.0 * i as f32,
            y,
            width: 7.0,
            height: 10.0,
        }));
    }
    from_pages(&[PageText { glyphs }])
}

fn single(text: &str) -> InvoiceData {
    invoice(&[(text, 0.0, 0.0)])
}

#[test]
fn empty_or_malformed_fields_do_not_capture_neighbouring_values() {
    for text in [
        "发票号码：订单号：12345678",
        "发票号：开票日期：20261120",
        "发票号码：纳税人识别号：914400001234567890",
        "发票号：123456789012345678901",
        "发票号码：12345678X",
        "发票号码：12345678.00",
    ] {
        assert_eq!(single(text).number, Recognition::Missing, "{text}");
    }
    let data = invoice(&[
        ("发票号码：", 140.0, 10.0),
        ("订单号：12345678", 112.0, 25.0),
        ("价税合计（小写）：", 0.0, 60.0),
        ("税额：12.34", 0.0, 75.0),
        ("合计金额：123.45", 0.0, 100.0),
    ]);
    assert_eq!(data.number, Recognition::Missing);
    assert_eq!(data.amount, Recognition::Missing);
}

#[test]
fn adjacent_value_rows_are_scoped_to_their_column() {
    let data = invoice(&[
        ("发票号码", 10.0, 20.0),
        ("开票日期", 240.0, 20.0),
        ("００００１２３４", 10.0, 36.0),
        ("２０２４０２２９", 240.0, 36.0),
        ("小写", 160.0, 75.0),
        ("￥１２．３０", 160.0, 90.0),
    ]);
    assert_eq!(data.number.value().map(String::as_str), Some("00001234"));
    assert_eq!(data.date.value().map(String::as_str), Some("2024-02-29"));
    assert_eq!(data.amount.value(), Some(&Money(1230)));
}

#[test]
fn multiple_candidates_in_one_field_require_review() {
    let data = single("发票号：00001234、00005678 小写：¥12.30/¥45.60");
    assert_eq!(
        data.number,
        Recognition::Conflict(vec!["00001234".into(), "00005678".into()])
    );
    assert_eq!(
        data.amount,
        Recognition::Conflict(vec![Money(1230), Money(4560)])
    );
    let data = single("价税合计：12.30（小写）¥45.60");
    assert!(matches!(data.amount, Recognition::Conflict(_)));
}

#[test]
fn referenced_blue_invoice_is_not_the_current_invoice() {
    let data = invoice(&[
        ("发票号码：00001234 开票日期：2026年2月1日", 0.0, 10.0),
        (
            "备注：对应蓝字发票号码：00005678 开票日期：2025年1月2日",
            0.0,
            40.0,
        ),
    ]);
    assert_eq!(data.number.value().map(String::as_str), Some("00001234"));
    assert_eq!(data.date.value().map(String::as_str), Some("2026-02-01"));
    assert_eq!(single("原发票号码：00005678").number, Recognition::Missing);
}

#[test]
fn date_requires_a_complete_calendar_date_with_consistent_separators() {
    for value in [
        "２０２４／２／２９",
        "20240229",
        "2024年02月29日",
        "2024.2.29",
        "2024-2-29",
    ] {
        assert_eq!(
            single(&format!("开票日期：{value}"))
                .date
                .value()
                .map(String::as_str),
            Some("2024-02-29"),
            "{value}"
        );
    }
    for value in [
        "20230229",
        "2024-02/29",
        "2024年2-29",
        "2024-02-299",
        "202402291",
        "订单日期：2024.2.29",
    ] {
        assert_eq!(
            single(&format!("开票日期：{value}")).date,
            Recognition::Missing,
            "{value}"
        );
    }
}

#[test]
fn negative_currency_and_malformed_amounts_are_not_read_as_positive_totals() {
    for value in [
        "－￥１，２３４．５６",
        "¥−1234.56",
        "-1234.56",
        "人民币负1234.56",
    ] {
        assert_eq!(
            single(&format!("小写：{value}")).amount.value(),
            Some(&Money(-123456)),
            "{value}"
        );
    }
    for value in [
        "1,23.45",
        "1,,234.56",
        "1.23.45",
        "1.234",
        "12.30%",
        "--1234.56",
        "¥-¥1234.56",
        "税额：1234.56",
    ] {
        assert_eq!(
            single(&format!("小写：{value}")).amount,
            Recognition::Missing,
            "{value}"
        );
    }
}
