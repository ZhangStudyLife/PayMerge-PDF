use getopts::Options;
use paymerge_pdf::{
    Error,
    extract::extract_invoice,
    merge::merge_invoice,
    model::{Review, filename},
};
use serde_json::json;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

const HELP: &str = "PayMerge-PDF 命令行
  PayMerge-PDF.exe inspect --invoice FILE
  PayMerge-PDF.exe merge --invoice FILE --purchase IMG --payment IMG --output FILE
  PayMerge-PDF.exe merge --invoice FILE --purchase IMG --payment IMG --output-dir DIR --name NAME --group GROUP
  PayMerge-PDF.exe <命令> --help
  PayMerge-PDF.exe --version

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
    if command == "merge" {
        options.reqopt("", "purchase", "购买记录图片（PNG/JPEG）", "IMG");
        options.reqopt("", "payment", "支付记录图片（PNG/JPEG）", "IMG");
        options.optopt("", "output", "指定输出文件", "FILE");
        options.optopt(
            "",
            "output-dir",
            "按报销规则命名的输出目录（与 --name 和 --group 同用）",
            "DIR",
        );
        options.optopt("", "name", "姓名", "NAME");
        options.optopt("", "group", "组别", "GROUP");
        options.optopt("", "number", "核对后的完整发票号码（8～20 位）", "NUMBER");
        options.optopt("", "amount", "核对后的金额（元，最多两位小数）", "AMOUNT");
        options.optflag("", "confirm", "已核对原件（票号或金额缺失、冲突时必需）");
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
    let invoice = PathBuf::from(opts.opt_str("invoice").unwrap());
    let read_invoice =
        || extract_invoice(&invoice).map_err(|e| CliError::new("invoice_read_failed", e));
    if command == "inspect" {
        println!("{}", json!(read_invoice()?));
        return Ok(());
    }
    let output_file = opts.opt_str("output");
    let named_dir = match (
        opts.opt_str("output-dir"),
        opts.opt_str("name"),
        opts.opt_str("group"),
    ) {
        (None, None, None) if output_file.is_some() => None,
        (Some(dir), Some(name), Some(group)) if output_file.is_none() => Some((dir, name, group)),
        _ => {
            return Err(CliError::usage(
                "请选择 --output FILE，或同时指定 --output-dir DIR --name NAME --group GROUP",
            ));
        }
    };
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
    let output = if let Some((dir, name, group)) = named_dir {
        Path::new(&dir).join(filename(&name, &group, amount, &number).map_err(CliError::usage)?)
    } else {
        PathBuf::from(output_file.unwrap())
    };
    let output = std::path::absolute(output).map_err(|e| CliError::new("invalid_output", e))?;
    let overwrite = opts.opt_present("overwrite");
    if !overwrite && output.is_file() {
        return Err(CliError::new(
            "output_exists",
            format!("输出文件已存在：{}", output.display()),
        ));
    }
    let pages = merge_invoice(
        &invoice,
        Path::new(&opts.opt_str("purchase").unwrap()),
        Path::new(&opts.opt_str("payment").unwrap()),
        &output,
        overwrite,
    )
    .map_err(|e| match &e {
        Error::Io(io) if io.kind() == io::ErrorKind::AlreadyExists => {
            CliError::new("output_exists", e)
        }
        _ => CliError::new("merge_failed", e),
    })?;
    println!("{}", json!({"output": output, "page_count": pages}));
    Ok(())
}
