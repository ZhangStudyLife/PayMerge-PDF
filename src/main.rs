#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod cli;
mod ui;

/// Keep one version of the input stable while PDFium opens it for reading.
/// The GUI releases this handle while the user reviews the invoice.
fn hold_invoice(path: &std::path::Path) -> paymerge_pdf::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    Ok(std::fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?)
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() == 3 && args[1] == "--apply-update" {
        let success = match paymerge_pdf::update::apply_plan(std::path::Path::new(&args[2])) {
            Ok(receipt) => receipt.success,
            Err(error) => {
                eprintln!("升级失败：{error}");
                false
            }
        };
        std::process::exit(if success { 0 } else { 1 });
    }
    if args.get(1).is_some_and(|arg| arg == "--verify-install") {
        let valid = (|| -> paymerge_pdf::Result<()> {
            if args.get(2).and_then(|arg| arg.to_str())
                != Some(paymerge_pdf::update::CURRENT_VERSION)
            {
                return Err(paymerge_pdf::message("安装版本不一致"));
            }
            let pdf = paymerge_pdf::pdf::engine()?;
            let _document = pdf.create_new_pdf()?;
            Ok(())
        })()
        .is_ok();
        std::process::exit(if valid { 0 } else { 1 });
    }
    let status = if args.len() == 4 && args[1] == "--finish-update" {
        let directory = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        let helper = args[3].to_string_lossy().parse::<u32>();
        match (directory, helper) {
            (Some(directory), Ok(helper)) => Some(
                paymerge_pdf::update::finish_update(
                    std::path::Path::new(&args[2]),
                    helper,
                    &directory,
                )
                .unwrap_or_else(|e| e.to_string()),
            ),
            _ => Some("更新清理参数无效".to_owned()),
        }
    } else if args.len() > 1 {
        std::process::exit(cli::run(&args[1..]));
    } else {
        None
    };
    if let Err(error) = ui::run(status) {
        rfd::MessageDialog::new()
            .set_title("启动失败")
            .set_description(error.to_string())
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}
