use getopts::Options;
use paymerge_pdf::{
    Error,
    extract::{check_records, extract_with_ocr},
    merge::merge_records,
    model::{Review, filename},
};
use serde_json::json;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

const HELP: &str = "PayMerge-PDF 命令行
  PayMerge-PDF.exe inspect --invoice FILE [--purchase IMG] [--payment IMG]
  PayMerge-PDF.exe merge --invoice FILE --purchase IMG --payment IMG --output FILE
  PayMerge-PDF.exe merge --invoice FILE --purchase IMG --payment IMG --output-dir DIR --name NAME --student-id ID
  PayMerge-PDF.exe <命令> --help
  PayMerge-PDF.exe --version

--purchase 和 --payment 可分别重复，按给定顺序排版。
扫描页尝试使用本机中文 OCR。可加 --no-ocr 只读取 PDF 文本层。
inspect 传入截图时另行核对实付金额，不修改发票字段。
成功时 stdout 返回 JSON，失败时 stderr 返回 JSON。退出码 0 成功、1 处理失败、2 参数错误。";

struct CliError {
    code: &'static str,
    message: String,
}

impl CliError {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self {
            code,
            message: message.to_string(),
        }
    }

    fn usage(message: impl ToString) -> Self {
        Self::new("invalid_arguments", message)
    }
}

pub fn run(args: &[OsString]) -> i32 {
    // A GUI-subsystem EXE already has usable handles when launched with pipes.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            System::Console::{
                ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
                STD_OUTPUT_HANDLE,
            },
        };
        if [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].into_iter().all(|id| {
            let handle = GetStdHandle(id);
            handle.is_null() || handle == INVALID_HANDLE_VALUE
        }) {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    match execute(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!(
                "{}",
                json!({"error": {"code": error.code, "message": error.message}})
            );
            if error.code == "invalid_arguments" {
                2
            } else {
                1
            }
        }
    }
}

fn execute(args: &[OsString]) -> Result<(), CliError> {
    let command = args[0].to_str().unwrap_or("");
    match command {
        "-h" | "--help" if args.len() == 1 => {
            println!("{HELP}");
            return Ok(());
        }
        "--version" if args.len() == 1 => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "inspect" | "merge" => {}
        _ => return Err(CliError::usage("未知命令或多余参数，请查看 --help")),
    }
    let mut options = Options::new();
    options.reqopt("", "invoice", "发票 PDF", "FILE");
    options.optflag("", "no-ocr", "仅读取 PDF 文本层，跳过本机 OCR");
    options.optmulti("", "purchase", "购买记录图片（可重复）", "IMG");
    options.optmulti("", "payment", "支付记录图片（可重复）", "IMG");
    if command == "merge" {
        options.optopt("", "output", "指定输出文件", "FILE");
        options.optopt(
            "",
            "output-dir",
            "按报销规则命名的输出目录（与 --name 和 --student-id 同用）",
            "DIR",
        );
        options.optopt("", "name", "姓名", "NAME");
        options.optopt("", "student-id", "学号（保留前导零）", "ID");
        options.optopt("", "group", "旧版命名参数，与 --student-id 互斥", "GROUP");
        options.optopt("", "number", "核对后的完整发票号码（8～20 位）", "NUMBER");
        options.optopt("", "amount", "核对后的金额（元，最多两位小数）", "AMOUNT");
        options.optflag(
            "",
            "confirm",
            "已核对原件（扫描页、票号或金额缺失、冲突时必需）",
        );
        options.optflag("", "overwrite", "允许覆盖已有输出");
    }
    if args.len() == 2 && (args[1] == "--help" || args[1] == "-h") {
        println!(
            "{}",
            options.usage(&format!("PayMerge-PDF.exe {command} [选项]"))
        );
        return Ok(());
    }
    let opts = options.parse(&args[1..]).map_err(CliError::usage)?;
    if !opts.free.is_empty() {
        return Err(CliError::usage(format!(
            "多余的位置参数：{}",
            opts.free.join(" ")
        )));
    }
    // getopts accepts the next flag as the value of a preceding option. In
    // particular, "--output --overwrite" used to create a file named "--overwrite".
    let validate_path = |option: &str, value: &str| {
        if value.trim().is_empty()
            || value
                .strip_prefix("--")
                .is_some_and(|arg| opts.opt_defined(arg))
        {
            Err(CliError::usage(format!("请为 --{option} 提供路径")))
        } else {
            Ok(())
        }
    };
    let invoice = opts.opt_str("invoice").unwrap();
    validate_path("invoice", &invoice)?;
    let invoice = PathBuf::from(invoice);
    let read_invoice = || {
        extract_with_ocr(&invoice, !opts.opt_present("no-ocr"), &|| false)
            .map_err(|e| CliError::new("invoice_read_failed", e))
    };
    let purchases = opts.opt_strs("purchase");
    let payments = opts.opt_strs("payment");
    for (option, paths) in [("purchase", &purchases), ("payment", &payments)] {
        for path in paths {
            validate_path(option, path)?;
        }
    }
    if command == "inspect" {
        let with_records = !purchases.is_empty() || !payments.is_empty();
        if with_records && opts.opt_present("no-ocr") {
            return Err(CliError::usage(
                "核对截图需要本机 OCR，不能同时指定 --no-ocr",
            ));
        }
        let data = read_invoice()?;
        let mut output = json!(data);
        output["requires_confirmation"] = json!(data.needs_review());
        if with_records {
            let check = check_records(&purchases, &payments, &|| false)
                .map_err(|e| CliError::new("record_check_failed", e))?;
            output["records"] = json!(check);
        }
        println!("{output}");
        return Ok(());
    }
    if purchases.is_empty() || payments.is_empty() {
        return Err(CliError::usage(
            "--purchase 和 --payment 各至少需要一张图片",
        ));
    }
    let output_file = opts.opt_str("output");
    let output_dir = opts.opt_str("output-dir");
    if let Some(file) = &output_file {
        validate_path("output", file)?;
        if !Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            return Err(CliError::new("invalid_output", "输出文件须以 .pdf 结尾"));
        }
    }
    if let Some(dir) = &output_dir {
        validate_path("output-dir", dir)?;
    }
    if opts.opt_present("student-id") && opts.opt_present("group") {
        return Err(CliError::usage(
            "--student-id 与旧参数 --group 只能指定一个",
        ));
    }
    let named_dir = match (
        output_dir,
        opts.opt_str("name"),
        opts.opt_str("student-id").or_else(|| opts.opt_str("group")),
    ) {
        (None, None, None) if output_file.is_some() => None,
        (Some(dir), Some(name), Some(student_id)) if output_file.is_none() => {
            Some((dir, name, student_id))
        }
        _ => {
            return Err(CliError::usage(
                "请选择 --output FILE，或同时指定 --output-dir DIR --name NAME --student-id ID",
            ));
        }
    };
    let _input =
        crate::hold_invoice(&invoice).map_err(|e| CliError::new("invoice_read_failed", e))?;
    let data = read_invoice()?;
    let mut review = Review::from_invoice(&data);
    if let Some(number) = opts.opt_str("number") {
        review.number = number;
    }
    if let Some(amount) = opts.opt_str("amount") {
        review.amount = amount;
    }
    review.confirmed = opts.opt_present("confirm");
    let (number, amount) = review
        .validated(&data)
        .map_err(|e| CliError::new("review_required", e))?;
    let output = if let Some((dir, name, student_id)) = named_dir {
        Path::new(&dir)
            .join(filename(&name, &student_id, amount, &number).map_err(CliError::usage)?)
    } else {
        PathBuf::from(output_file.unwrap())
    };
    let output = std::path::absolute(output).map_err(|e| CliError::new("invalid_output", e))?;
    if output.is_dir() || !output.parent().is_some_and(Path::is_dir) {
        return Err(CliError::new(
            "invalid_output",
            "输出目录不存在或目标不是文件",
        ));
    }
    let overwrite = opts.opt_present("overwrite");
    if !overwrite && output.is_file() {
        return Err(CliError::new(
            "output_exists",
            format!("输出文件已存在：{}", output.display()),
        ));
    }
    let pages = merge_records(&invoice, &purchases, &payments, &output, overwrite).map_err(
        |e| match &e {
            Error::Io(io) if io.kind() == io::ErrorKind::AlreadyExists => {
                CliError::new("output_exists", e)
            }
            _ => CliError::new("merge_failed", e),
        },
    )?;
    println!("{}", json!({"output": output, "page_count": pages}));
    Ok(())
}
