use super::*;

fn page(rows: &[(&str, f32, f32)]) -> PageText {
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
    PageText { glyphs }
}

fn invoice(rows: &[(&str, f32, f32)]) -> InvoiceData {
    from_pages(&[page(rows)])
}

fn single(text: &str) -> InvoiceData {
    invoice(&[(text, 0.0, 0.0)])
}

#[test]
fn offsets_and_short_glyphs_cannot_split_one_seller_baseline() {
    let mut page = page(&[
        ("销", 0.0, 10.0),
        ("名称：合成测试有限公司", 25.0, 15.0),
        ("售", 0.0, 25.0),
    ]);
    page.glyphs
        .iter_mut()
        .find(|g| g.ch == '：')
        .unwrap()
        .height = 1.0;
    for _ in 0..page.glyphs.len() {
        page.glyphs.rotate_left(1);
        let data = from_pages(std::slice::from_ref(&page));
        assert_eq!(
            data.seller.value().map(String::as_str),
            Some("合成测试有限公司")
        );
    }
}

#[test]
fn seller_excludes_item_headings_and_preserves_names_containing_phone() {
    for label in [
        "项目名称：合成零件商品",
        "商品名称规格型号数量",
        "服务名称：长途运输服务",
    ] {
        let data = invoice(&[("销售方", 100.0, 45.0), (label, 120.0, 80.0)]);
        assert_eq!(data.seller, Recognition::Missing, "{label}");
    }
    let data = invoice(&[
        ("销售方名称：", 100.0, 80.0),
        ("合成电话设备有限公司 电话：12345678", 190.0, 80.0),
    ]);
    assert_eq!(
        data.seller.value().map(String::as_str),
        Some("合成电话设备有限公司")
    );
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
        "发票号码：12345678/123",
        "发票号码：12345678￥99.99",
        "原始发票号码：12345678",
        "对应发票号码：12345678",
        "红冲发票号码：12345678",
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
fn overlapping_or_split_digits_are_never_a_complete_number() {
    for second_x in [80.0, 81.0, 170.0] {
        let data = invoice(&[
            ("发票号码：", 10.0, 35.0),
            ("01234567", 80.0, 35.0),
            ("98765432", second_x, 35.0),
        ]);
        assert_eq!(data.number, Recognition::Missing, "{second_x}");
    }
}

#[test]
fn explicit_field_prefixes_can_be_separate_from_their_values() {
    let data = invoice(&[
        ("发票号码：№01234567", 0.0, 20.0),
        ("小写金额：¥", 0.0, 60.0),
        ("-123.45", 95.0, 60.0),
        ("大写金额：负壹佰贰拾叁元肆角伍分", 0.0, 100.0),
    ]);
    assert_eq!(data.number.value().map(String::as_str), Some("01234567"));
    assert_eq!(data.amount.value(), Some(&Money(-12345)));
    assert_eq!(
        single("小写金额：¥123.45").amount.value(),
        Some(&Money(12345))
    );
    assert_eq!(
        single("大写金额：负壹佰元整").amount.value(),
        Some(&Money(-10000))
    );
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
        "2024年2月29日 15:20:30",
        "2024-02-29 15:20",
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
        "2024/02/29/03",
        "2024年2月29日 25:30:12",
        "2024-02-29 23:60",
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
        "12.30万元",
        "12.30分",
        "12.30¥34.00",
        "12.30，45",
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

#[test]
fn uppercase_totals_are_read_in_exact_cents() {
    assert_eq!(
        single("价税合计：壹佰圆整").amount.value(),
        Some(&Money(10000))
    );
    for (words, cents) in [
        ("零元整", 0),
        ("伍分", 5),
        ("贰角叁分", 23),
        ("ⓧ贰拾圆整", 2000),
        ("壹仟零贰元零叁分", 100203),
        ("人民币壹拾万零贰仟元伍角整", 10_200_050),
        ("壹亿零陆万零捌元柒角玖分", 10_006_000_879),
        ("（负数）壹拾圆整", -1000),
        ("负贰佰叁拾肆圓正", -23400),
        ("负人民币伍元整", -500),
    ] {
        assert_eq!(
            single(&format!("价税合计（大写）{words}")).amount.value(),
            Some(&Money(cents)),
            "{words}"
        );
    }
}

#[test]
fn uppercase_and_decimal_totals_must_agree_including_sign() {
    let data = single("价税合计（大写）负壹仟贰佰叁拾肆元伍角（小写）¥-1,234.50");
    assert_eq!(data.amount.value(), Some(&Money(-123450)));
    for (words, decimal) in [("壹拾圆整", "10.01"), ("（负数）壹拾圆整", "10.00")] {
        let data = single(&format!("价税合计（大写）{words}（小写）¥{decimal}"));
        assert!(matches!(data.amount, Recognition::Conflict(_)), "{words}");
        assert!(crate::model::Review::from_invoice(&data).amount.is_empty());
    }
}

#[test]
fn incomplete_or_ambiguous_uppercase_totals_stay_missing() {
    for text in [
        "税额（大写）壹元整",
        "不含税金额（小写）¥19.99",
        "未税总金额：20.00",
    ] {
        assert_eq!(single(text).amount, Recognition::Missing, "{text}");
    }
    for words in [
        "壹仟叁元整",
        "壹佰贰拾拾元整",
        "壹拾贰仟元整",
        "壹万万元整",
        "壹贰元整",
        "伍元肆",
        "玖元陆分整",
        "壹元整贰",
        "一百元整",
        "壹元",
        "整",
    ] {
        assert_eq!(
            single(&format!("价税合计（大写）{words}")).amount,
            Recognition::Missing,
            "{words}"
        );
    }
}
