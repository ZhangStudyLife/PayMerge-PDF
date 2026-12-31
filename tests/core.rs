use paymerge_pdf::{
    config::{Config, numbered_path},
    extract::{Glyph, PageText, from_pages},
    model::{Money, Recognition, Review, filename},
};

#[test]
fn settings_migrate_to_private_storage_without_changing_relative_output_paths() {
    let temporary = tempfile::tempdir().unwrap();
    let app = temporary.path().join("程序 目录");
    let data = temporary.path().join("用户 数据");
    std::fs::create_dir(&app).unwrap();
    assert!(!Config::load_migrated(&app, &data).unwrap().configured());
    assert_eq!(std::fs::read_dir(&app).unwrap().count(), 0);
    assert!(!data.exists());
    std::fs::create_dir(app.join("输出")).unwrap();
    std::fs::write(app.join("config.json"), r#"{"name":"测试者","group":"实验组","output_path_absolute":"missing-directory","output_path_relative":"输出"}"#).unwrap();
    let original = std::fs::read(app.join("config.json")).unwrap();
    let mut migrated = Config::load_migrated(&app, &data).unwrap();
    assert!(migrated.student_id.is_empty() && !migrated.configured());
    assert_eq!(migrated.name, "测试者");
    assert!(data.join("config.json").is_file());
    assert_eq!(migrated.output_directory(&app).unwrap(), app.join("输出"));
    assert_eq!(std::fs::read(app.join("config.json")).unwrap(), original);
    migrated.student_id = "00260001".into();
    migrated.name = "新姓名".into();
    migrated.save(&data).unwrap();
    assert_eq!(Config::load_migrated(&app, &data).unwrap().name, "新姓名");
    assert_eq!(std::fs::read(app.join("config.json")).unwrap(), original);
}

fn row(text: &str, x: f32, y: f32) -> Vec<Glyph> {
    text.chars()
        .enumerate()
        .map(|(i, ch)| Glyph {
            ch,
            x: x + i as f32 * 7.0,
            y,
            width: 7.0,
            height: 10.0,
        })
        .collect()
}

fn page(rows: &[(&str, f32, f32)]) -> PageText {
    PageText {
        glyphs: rows
            .iter()
            .flat_map(|(text, x, y)| row(text, *x, *y))
            .collect(),
    }
}

#[test]
fn money_is_exact_and_formats_existing_names() {
    assert_eq!(Money::parse("￥１,２３４．５０"), Some(Money(123450)));
    assert_eq!(Money::parse("1.15"), Some(Money(115)));
    assert_eq!(Money::parse("1.005"), None);
    assert_eq!(
        filename("测试", "00260001", Money(10000), "00000000000000001234").unwrap(),
        "测试_00260001_100_1234.pdf"
    );
    assert_eq!(Money(-125).to_string(), "-1.25");
}

#[test]
fn money_validates_grouping_signs_and_cent_boundaries() {
    for text in [
        " －￥１，２３４．５ ",
        "¥ −1,234.50",
        "-1234.5",
        "- ¥ 1234.50",
    ] {
        assert_eq!(Money::parse(text), Some(Money(-123450)), "{text}");
    }
    for text in [
        "1,2.30",
        "1234,567",
        ",1",
        "12,",
        "1.2,3",
        "1¥2",
        "¥￥2",
        "1 2",
        "-¥-1",
        "12.",
        "92233720368547758.08",
        "-92233720368547758.09",
    ] {
        assert_eq!(Money::parse(text), None, "{text}");
    }
    for value in [i64::MIN, -1, 0, 1, i64::MAX] {
        assert_eq!(Money::parse(&Money(value).to_string()), Some(Money(value)));
    }
}

#[test]
fn fields_follow_geometry_instead_of_content_stream_order() {
    let mut p = page(&[
        ("发 票 号 码：", 250.0, 20.0),
        ("00000000000000001234", 360.0, 20.0),
        ("开票日期：2026年11月20日", 250.0, 42.0),
        ("价税合计（小写）￥1,234.50", 20.0, 180.0),
        ("无关商品金额 ¥9999.00", 20.0, 130.0),
    ]);
    p.glyphs.reverse();
    for glyph in p.glyphs.iter_mut().filter(|g| g.ch == '.' || g.ch == ',') {
        glyph.height = 1.0;
    }
    let data = from_pages(&[p]);
    assert_eq!(
        data.number.value().map(String::as_str),
        Some("00000000000000001234")
    );
    assert_eq!(data.amount.value(), Some(&Money(123450)));
    assert_eq!(data.date.value().map(String::as_str), Some("2026-11-20"));
}

#[test]
fn unlabeled_largest_amount_is_never_assumed_to_be_total() {
    let data = from_pages(&[page(&[
        ("商品单价 ¥500.00", 10.0, 20.0),
        ("实付 ¥100.00", 10.0, 50.0),
    ])]);
    assert_eq!(data.amount, Recognition::Missing);
}

#[test]
fn different_totals_require_review_but_repeated_totals_do_not() {
    let a = page(&[("价税合计（小写）¥12.30", 10.0, 50.0)]);
    let b = page(&[("价税合计（小写）¥45.60", 10.0, 50.0)]);
    assert!(matches!(
        from_pages(&[a.clone(), b]).amount,
        Recognition::Conflict(_)
    ));
    assert_eq!(
        from_pages(&[a.clone(), a]).amount.value(),
        Some(&Money(1230))
    );
}

#[test]
fn seller_is_selected_from_seller_column_without_truncation() {
    let data = from_pages(&[page(&[
        ("购", 5.0, 20.0),
        ("买", 5.0, 35.0),
        ("销", 300.0, 20.0),
        ("售", 300.0, 35.0),
        ("名称:杭州电子科技大学", 25.0, 20.0),
        ("名称:深圳市很长很长的电子元件有限公司", 320.0, 20.0),
    ])]);
    assert_eq!(
        data.seller.value().map(String::as_str),
        Some("深圳市很长很长的电子元件有限公司")
    );
}

#[test]
fn offset_name_labels_exclude_distant_vertical_watermark() {
    let mut input = page(&[
        ("销", 300.0, 10.0),
        ("售", 300.0, 20.0),
        ("名称:", 25.0, 22.8),
        ("名称:", 320.0, 22.8),
        ("杭州电子科技大学", 53.0, 20.0),
        ("深圳市测试电子有限公司", 348.0, 20.0),
        ("数", 580.0, 20.0),
    ]);
    for glyph in input.glyphs.iter_mut().filter(|g| (g.y - 22.8).abs() < 0.1) {
        glyph.height = if glyph.ch == ':' { 1.0 } else { 5.0 };
    }
    assert_eq!(
        from_pages(&[input]).seller.value().map(String::as_str),
        Some("深圳市测试电子有限公司")
    );
}

#[cfg(windows)]
#[test]
fn locked_output_keeps_original_and_removes_partial_file() {
    use pdfium_render::prelude::PdfPagePaperSize;
    use std::os::windows::fs::OpenOptionsExt;
    let synthetic = tempfile::tempdir().unwrap();
    let root = match std::env::var_os("PAYMERGE_TEST_FIXTURES").filter(|s| !s.is_empty()) {
        Some(path) => std::path::PathBuf::from(path),
        None => {
            let root = synthetic.path();
            let mut pdf = paymerge_pdf::pdf::engine()
                .unwrap()
                .create_new_pdf()
                .unwrap();
            pdf.pages_mut()
                .create_page_at_end(PdfPagePaperSize::a4())
                .unwrap();
            pdf.save_to_file(&root.join("invoice-1.pdf")).unwrap();
            for name in ["购买 记录.png", "支付 记录.png"] {
                image::RgbImage::new(32, 32).save(root.join(name)).unwrap();
            }
            root.to_owned()
        }
    };
    let output = root.join("windows-locked.pdf");
    std::fs::write(&output, b"original locked content").unwrap();
    let files = || {
        std::fs::read_dir(&root)
            .unwrap()
            .map(|p| p.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&output)
        .unwrap();
    let result = paymerge_pdf::merge::merge_invoice(
        &root.join("invoice-1.pdf"),
        &root.join("购买 记录.png"),
        &root.join("支付 记录.png"),
        &output,
        true,
    );
    assert!(result.is_err());
    drop(held);
    assert_eq!(std::fs::read(&output).unwrap(), b"original locked content");
    assert_eq!(before, files());
    std::fs::remove_file(output).unwrap();
}

#[test]
fn a_scan_needs_confirmation_even_when_both_fields_were_read() {
    use paymerge_pdf::model::OcrStatus;
    let mut data = from_pages(&[page(&[
        ("发票号码：00001234", 10.0, 20.0),
        ("价税合计（小写）¥12.30", 10.0, 50.0),
    ])]);
    assert!(!data.needs_review());
    data.has_text = false;
    data.ocr = Some(OcrStatus::Used);
    let mut review = Review::from_invoice(&data);
    assert!(review.validated(&data).is_err());
    review.confirmed = true;
    assert_eq!(
        review.validated(&data).unwrap(),
        ("00001234".to_owned(), Money(1230))
    );
}

#[test]
fn no_text_requires_valid_manual_fields_and_confirmation() {
    let data = from_pages(&[PageText { glyphs: vec![] }]);
    let mut review = Review::from_invoice(&data);
    review.number = "00000000000000001234".into();
    review.amount = "12.30".into();
    assert!(review.validated(&data).is_err());
    review.confirmed = true;
    assert_eq!(
        review.validated(&data).unwrap(),
        (review.number.clone(), Money(1230))
    );
    let replacement = Review::from_invoice(&data);
    assert!(
        replacement.number.is_empty() && replacement.amount.is_empty() && !replacement.confirmed
    );
}

#[test]
fn invalid_date_is_not_reported_as_recognized() {
    assert_eq!(
        from_pages(&[page(&[("开票日期:2026-02-30", 10.0, 20.0)])]).date,
        Recognition::Missing
    );
}

#[test]
fn existing_config_relative_output_and_duplicate_names() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path();
    std::fs::create_dir(app.join("输出 空间")).unwrap();
    let mut config = Config {
        name: "测试者".into(),
        student_id: "00260001".into(),
        ..Default::default()
    };
    config.set_output("输出 空间", app);
    config.save(app).unwrap();
    let mut loaded = Config::load(app).unwrap();
    assert_eq!(loaded.name, "测试者");
    loaded.output_path_absolute = "不存在的绝对目录".into();
    assert_eq!(loaded.output_directory(app).unwrap(), app.join("输出 空间"));
    let output = app.join("测试_00260001_12.30_1234.pdf");
    std::fs::write(&output, b"original").unwrap();
    let first = numbered_path(&output);
    assert_eq!(first.file_name().unwrap(), "测试_00260001_12.30_1234_1.pdf");
    std::fs::write(first, b"first").unwrap();
    assert_eq!(
        numbered_path(&output).file_name().unwrap(),
        "测试_00260001_12.30_1234_2.pdf"
    );
    loaded.output_path_relative = "also missing".into();
    assert!(loaded.output_directory(app).is_err());
    assert_eq!(std::fs::read(output).unwrap(), b"original");
}

#[test]
fn page_counts_preserve_v6_last_invoice_and_screenshots_sheet() {
    for (invoices, expected) in [(1, 1), (2, 2), (3, 2), (4, 3)] {
        assert_eq!(paymerge_pdf::merge::output_page_count(invoices), expected);
    }
}

#[test]
fn merge_protects_inputs_and_existing_outputs_before_rendering() {
    use paymerge_pdf::{Error, merge::merge_invoice};
    let dir = tempfile::tempdir().unwrap();
    let invoice = dir.path().join("票.pdf");
    let buy = dir.path().join("购.png");
    let pay = dir.path().join("付.jpg");
    for path in [&invoice, &buy, &pay] {
        std::fs::write(path, b"original").unwrap();
    }
    for path in [&invoice, &buy, &pay] {
        let alias = dir.path().join(".").join(path.file_name().unwrap());
        let error = merge_invoice(&invoice, &buy, &pay, &alias, true).unwrap_err();
        assert!(error.to_string().contains("输出文件与输入文件相同"));
        assert_eq!(std::fs::read(path).unwrap(), b"original");
        let linked = path.with_extension("linked.pdf");
        std::fs::hard_link(path, &linked).unwrap();
        let error = merge_invoice(&invoice, &buy, &pay, &linked, true).unwrap_err();
        assert!(error.to_string().contains("输出文件与输入文件相同"));
        assert_eq!(std::fs::read(&linked).unwrap(), b"original");
    }
    let output = dir.path().join("原报销.pdf");
    std::fs::write(&output, b"existing").unwrap();
    assert!(matches!(
        merge_invoice(&invoice, &buy, &pay, &output, false),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists
    ));
    assert_eq!(std::fs::read(output).unwrap(), b"existing");
}
