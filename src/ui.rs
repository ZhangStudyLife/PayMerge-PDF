use eframe::egui::{self, Color32, RichText};
use paymerge_pdf::{
    config::{Config, numbered_path, validate_personal},
    extract::{RecordCheck, check_records, extract_with_ocr},
    merge::merge_records,
    model::{InvoiceData, Recognition, Review, filename},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

mod records;
mod update_view;
mod view;
use update_view::Updates;

const ACCENT: Color32 = Color32::from_rgb(45, 44, 40);
const MUTED: Color32 = Color32::from_rgb(116, 112, 104);

enum Work {
    Extract(PathBuf, u64),
    CheckRecords(Vec<PathBuf>, Vec<PathBuf>, u64),
    Merge {
        invoice: PathBuf,
        invoice_digest: String,
        buy: Vec<PathBuf>,
        pay: Vec<PathBuf>,
        output: PathBuf,
        overwrite: bool,
    },
}

enum Completed {
    Extract(u64, paymerge_pdf::Result<(InvoiceData, String)>),
    Records(u64, paymerge_pdf::Result<Option<RecordCheck>>),
    Merge(PathBuf, paymerge_pdf::Result<usize>),
}

fn inspect_input(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
) -> paymerge_pdf::Result<(InvoiceData, String)> {
    let _input = crate::hold_invoice(path)?;
    let data = extract_with_ocr(path, true, cancelled)?;
    Ok((data, paymerge_pdf::update::hash_file(path)?))
}

fn reviewed_input(path: &Path, digest: &str) -> paymerge_pdf::Result<std::fs::File> {
    let input = crate::hold_invoice(path)?;
    if paymerge_pdf::update::hash_file(path)? != digest {
        return Err(paymerge_pdf::message(
            "发票在识别后已更改，请重新添加并核对",
        ));
    }
    Ok(input)
}

fn logo_pixels() -> image::RgbaImage {
    let logo = std::io::Cursor::new(include_bytes!("../.cache/bundle/logo.png"));
    image::codecs::png::PngDecoder::new(logo)
        .and_then(image::DynamicImage::from_decoder)
        .expect("embedded PayMerge icon")
        .into_rgba8()
}

pub fn run(startup_status: Option<String>) -> eframe::Result {
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let data_dir = paymerge_pdf::bundle::user_data_dir()
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let logo = logo_pixels();
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([860.0, 650.0])
        .with_min_inner_size([760.0, 590.0])
        .with_icon(egui::IconData {
            width: logo.width(),
            height: logo.height(),
            rgba: logo.into_raw(),
        });
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "合票 · PayMerge",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, app_dir, data_dir);
            if let Some(status) = startup_status {
                app.set_status(status.clone(), false);
                app.updates.notice = status;
            }
            Ok(Box::new(app))
        }),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsMode {
    Edit,
    Export,
}

struct App {
    logo: Option<egui::TextureHandle>,
    app_dir: PathBuf,
    data_dir: PathBuf,
    notices: Option<view::Notices>,
    config: Config,
    // Recheck the actual destination on export, not on every paint of a network folder.
    output_hint: std::cell::OnceCell<Option<PathBuf>>,
    draft: Config,
    draft_output: String,
    settings: Option<SettingsMode>,
    agent_prompt: Option<String>,
    pdf: Option<PathBuf>,
    purchases: Vec<PathBuf>,
    payments: Vec<PathBuf>,
    data: Option<InvoiceData>,
    invoice_digest: String,
    review: Review,
    generation: Arc<AtomicU64>,
    extracting: bool,
    checking_records: bool,
    record_check: Option<RecordCheck>,
    merging: bool,
    status: String,
    error: bool,
    sender: mpsc::Sender<Work>,
    receiver: mpsc::Receiver<Completed>,
    updates: Updates,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, app_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self::create(&cc.egui_ctx, app_dir, data_dir)
    }

    fn create(egui_context: &egui::Context, app_dir: PathBuf, data_dir: PathBuf) -> Self {
        view::configure_context(egui_context);
        let (sender, worker) = mpsc::channel::<Work>();
        let (done, receiver) = mpsc::channel();
        let context = egui_context.clone();
        let generation = Arc::new(AtomicU64::new(0));
        let latest = generation.clone();
        thread::spawn(move || {
            while let Ok(work) = worker.recv() {
                let completed = match work {
                    Work::Extract(path, id) => {
                        let cancelled = || id != latest.load(Ordering::Relaxed);
                        if cancelled() {
                            continue;
                        }
                        Completed::Extract(id, inspect_input(&path, &cancelled))
                    }
                    Work::CheckRecords(buy, pay, id) => Completed::Records(
                        id,
                        check_records(&buy, &pay, &|| id != latest.load(Ordering::Relaxed)),
                    ),
                    Work::Merge {
                        invoice,
                        invoice_digest,
                        buy,
                        pay,
                        output,
                        overwrite,
                    } => {
                        let result = reviewed_input(&invoice, &invoice_digest).and_then(|_input| {
                            merge_records(&invoice, &buy, &pay, &output, overwrite)
                        });
                        Completed::Merge(output, result)
                    }
                };
                if done.send(completed).is_err() {
                    break;
                }
                context.request_repaint();
            }
        });
        let (config, status, error) = match Config::load_migrated(&app_dir, &data_dir) {
            Ok(config) => (config, String::new(), false),
            Err(error) => (Config::default(), error.to_string(), true),
        };
        Self {
            logo: None,
            draft: config.clone(),
            draft_output: config.output_path_absolute.clone(),
            settings: None,
            agent_prompt: None,
            app_dir,
            data_dir,
            notices: None,
            config,
            output_hint: std::cell::OnceCell::new(),
            pdf: None,
            purchases: Vec::new(),
            payments: Vec::new(),
            data: None,
            invoice_digest: String::new(),
            review: Review::default(),
            generation,
            extracting: false,
            checking_records: false,
            record_check: None,
            merging: false,
            status,
            error,
            sender,
            receiver,
            updates: Updates::new(egui_context.clone()),
        }
    }

    fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    fn clear(&mut self) {
        self.output_hint.take();
        self.record_check = None;
        self.pdf = None;
        self.purchases.clear();
        self.payments.clear();
        self.data = None;
        self.invoice_digest.clear();
        self.review = Review::default();
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.extracting = false;
    }

    fn add_files(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        for path in files {
            if !path.is_file() {
                self.set_status("所选文件不存在或无法读取", true);
                continue;
            }
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if extension == "pdf" {
                if self.pdf.is_some() && !ask("替换 PDF", "已有发票 PDF，是否替换？") {
                    continue;
                }
                self.set_pdf(path);
            } else if ["jpg", "jpeg", "png"].contains(&extension.as_str()) {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                let payment = [
                    "支付记录",
                    "支付凭证",
                    "付款记录",
                    "付款凭证",
                    "支付详情",
                    "付款详情",
                    "账单详情",
                    "交易详情",
                    "支付成功",
                    "支付截图",
                ]
                .iter()
                .any(|label| name.contains(label));
                let purchase = ["购买记录", "订单详情", "订单记录", "购买截图", "订单截图"]
                    .iter()
                    .any(|label| name.contains(label));
                if payment && !purchase {
                    self.payments.push(path);
                } else if purchase && !payment || self.purchases.len() <= self.payments.len() {
                    self.purchases.push(path);
                } else {
                    self.payments.push(path);
                }
            } else {
                self.set_status("支持 PDF、JPG、JPEG 和 PNG 文件", true);
            }
        }
    }

    fn set_pdf(&mut self, path: PathBuf) {
        self.output_hint.take();
        self.pdf = Some(path.clone());
        self.data = None;
        self.invoice_digest.clear();
        self.review = Review::default();
        let id = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.extracting = true;
        self.set_status("识别中…", false);
        self.enqueue(Work::Extract(path, id));
    }

    fn enqueue(&mut self, work: Work) {
        if self.sender.send(work).is_err() {
            self.worker_stopped();
        }
    }

    fn worker_stopped(&mut self) {
        self.extracting = false;
        self.checking_records = false;
        self.merging = false;
        self.set_status("处理任务异常中断，请重新启动合票", true);
    }

    fn completed(&mut self) {
        loop {
            let result = match self.receiver.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if self.extracting || self.checking_records || self.merging {
                        self.worker_stopped();
                    }
                    break;
                }
            };
            match result {
                Completed::Extract(id, result) if id == self.generation.load(Ordering::Relaxed) => {
                    self.extracting = false;
                    match result {
                        Ok((data, digest)) => {
                            self.invoice_digest = digest;
                            self.review = Review::from_invoice(&data);
                            self.set_status("", false);
                            self.data = Some(data);
                        }
                        Err(error) => self.set_status(error.to_string(), true),
                    }
                }
                Completed::Records(id, result) if id == self.generation.load(Ordering::Relaxed) => {
                    self.checking_records = false;
                    match result {
                        Ok(Some(check)) => {
                            self.record_check = Some(check);
                            self.set_status("", false);
                        }
                        Ok(None) => self.set_status("本机中文 OCR 不可用，请手动核对截图", true),
                        Err(error) => self.set_status(error.to_string(), true),
                    }
                }
                Completed::Extract(..) | Completed::Records(..) => {}
                Completed::Merge(path, result) => {
                    self.merging = false;
                    match result {
                        Ok(pages) => {
                            self.clear();
                            self.set_status(
                                format!("已生成 {pages} 页 PDF：{}", path.display()),
                                false,
                            );
                        }
                        Err(error) => self.set_status(error.to_string(), true),
                    }
                }
            }
        }
    }

    fn output(&mut self) {
        self.output_hint.take();
        if !self.config.configured() {
            self.open_configuration(SettingsMode::Export);
            return;
        }
        let result = (|| -> paymerge_pdf::Result<(PathBuf, bool)> {
            let data = self
                .data
                .as_ref()
                .ok_or_else(|| paymerge_pdf::message("请先选择有效的 PDF"))?;
            let (number, amount) = self.review.validated(data)?;
            let output = self.config.output_directory(&self.app_dir)?.join(filename(
                &self.config.name,
                &self.config.student_id,
                amount,
                &number,
            )?);
            if output.exists() {
                let response = rfd::MessageDialog::new()
                    .set_title("文件已存在")
                    .set_description(format!(
                        "已存在同名文件：\n{}\n\n“是”覆盖；“否”添加序号；“取消”停止输出。",
                        output.file_name().unwrap_or_default().to_string_lossy()
                    ))
                    .set_buttons(rfd::MessageButtons::YesNoCancel)
                    .show();
                match response {
                    rfd::MessageDialogResult::Yes => Ok((output, true)),
                    rfd::MessageDialogResult::No => Ok((numbered_path(&output), false)),
                    _ => Err(paymerge_pdf::message("已取消输出")),
                }
            } else {
                Ok((output, false))
            }
        })();
        match result {
            Ok((output, overwrite)) => {
                let Some(invoice) = self.pdf.clone() else {
                    return;
                };
                if self.purchases.is_empty() || self.payments.is_empty() {
                    return;
                }
                self.merging = true;
                self.set_status("正在合并 PDF…", false);
                self.enqueue(Work::Merge {
                    invoice,
                    invoice_digest: self.invoice_digest.clone(),
                    buy: self.purchases.clone(),
                    pay: self.payments.clone(),
                    output,
                    overwrite,
                });
            }
            Err(error) => self.set_status(error.to_string(), true),
        }
    }

    fn configuration(&mut self, context: &egui::Context) {
        let Some(mode) = self.settings else { return };
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        egui::Window::new("设置")
            .open(&mut open)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .frame(egui::Frame::window(&context.global_style()).inner_margin(24))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .default_width(440.0)
            .show(context, |ui| {
                ui.heading(if mode == SettingsMode::Export {
                    "填写导出信息"
                } else {
                    "设置"
                });
                ui.add_space(14.0);
                ui.columns(2, |columns| {
                    let name = columns[0].label(RichText::new("姓名").size(12.0).color(MUTED));
                    columns[0]
                        .add(
                            egui::TextEdit::singleline(&mut self.draft.name)
                                .desired_width(f32::INFINITY)
                                .margin(egui::vec2(9.0, 8.0)),
                        )
                        .labelled_by(name.id);
                    let student_id =
                        columns[1].label(RichText::new("学号").size(12.0).color(MUTED));
                    columns[1]
                        .add(
                            egui::TextEdit::singleline(&mut self.draft.student_id)
                                .desired_width(f32::INFINITY)
                                .margin(egui::vec2(9.0, 8.0)),
                        )
                        .labelled_by(student_id.id);
                });
                ui.add_space(8.0);
                let output = ui.label(RichText::new("保存位置").size(12.0).color(MUTED));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.draft_output)
                            .desired_width(330.0)
                            .margin(egui::vec2(9.0, 8.0))
                            .hint_text("当前目录"),
                    )
                    .labelled_by(output.id);
                    if ui.button("浏览").clicked()
                        && let Some(folder) =
                            rfd::FileDialog::new().set_title("保存位置").pick_folder()
                    {
                        self.draft_output = folder.to_string_lossy().into_owned();
                    }
                });
                ui.add_space(12.0);
                ui.checkbox(
                    &mut self.draft.auto_check_updates,
                    "启动时及每 6 小时自动检查 GitHub 更新",
                );
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    save = ui
                        .add(
                            egui::Button::new(
                                RichText::new(if mode == SettingsMode::Export {
                                    "保存并合并"
                                } else {
                                    "保存"
                                })
                                .color(Color32::from_rgb(248, 246, 240)),
                            )
                            .fill(ACCENT)
                            .min_size(egui::vec2(86.0, 35.0)),
                        )
                        .clicked();
                    cancel = ui.add(egui::Button::new("取消").frame(false)).clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("许可").size(11.0).color(MUTED))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            self.notices = Some(view::Notices::load());
                        }
                    });
                });
            });
        if !open || cancel {
            self.settings = None;
        }
        if save {
            let result = (|| -> paymerge_pdf::Result<()> {
                self.draft.name = self.draft.name.trim().to_owned();
                self.draft.student_id = self.draft.student_id.trim().to_owned();
                validate_personal(&self.draft.name, "姓名")?;
                validate_personal(&self.draft.student_id, "学号")?;
                self.draft
                    .set_output(self.draft_output.trim(), &self.app_dir);
                if !self.draft.output_path_absolute.is_empty()
                    && !Path::new(&self.draft.output_path_absolute).is_dir()
                {
                    if !ask("创建输出目录", "输出目录不存在，是否创建？") {
                        return Err(paymerge_pdf::message("已取消创建目录"));
                    }
                    std::fs::create_dir_all(&self.draft.output_path_absolute)?;
                }
                std::fs::create_dir_all(&self.data_dir)?;
                self.draft.save(&self.data_dir)?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.config = self.draft.clone();
                    self.output_hint.take();
                    self.settings = None;
                    self.set_status("配置已保存", false);
                    if mode == SettingsMode::Export {
                        self.output();
                    }
                }
                Err(error) => self.set_status(error.to_string(), true),
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.completed();
        self.updates.poll();
        if !cfg!(test) && self.config.auto_check_updates && self.updates.due() {
            self.updates.check();
        }
        let context = ui.ctx().clone();
        if self.merging && context.input(|input| input.viewport().close_requested()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        if !self.merging
            && !self.checking_records
            && self.record_check.is_none()
            && self.settings.is_none()
            && self.agent_prompt.is_none()
        {
            let files = context.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>()
            });
            if !files.is_empty() {
                self.add_files(files);
            }
        }
        self.panels(ui);
        self.configuration(&context);
        self.agent_dialog(&context);
        self.record_dialog(&context);
        view::notices_window(&context, &mut self.notices);
        let pending = self.pdf.is_some()
            || !self.purchases.is_empty()
            || !self.payments.is_empty()
            || self.extracting
            || self.merging;
        if self.updates.dialog(pending) {
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.extracting
            || self.checking_records
            || self.merging
            || self.updates.checking
            || self.updates.downloading
        {
            context.request_repaint_after(Duration::from_millis(100));
        } else if self.config.auto_check_updates {
            context.request_repaint_after(Duration::from_secs(60));
        }
    }
}

fn ask(title: &str, message: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

#[cfg(test)]
fn field_status<T>(field: &Recognition<T>) -> &'static str {
    match field {
        Recognition::Recognized(_) => "已识别",
        Recognition::Missing => "未识别",
        Recognition::Conflict(_) => "存在冲突，请核对",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paymerge_pdf::model::Money;

    fn invoice() -> InvoiceData {
        InvoiceData {
            page_count: 1,
            has_text: true,
            ocr: None,
            invoice_qr: false,
            number: Recognition::Recognized("00000000000000001234".into()),
            amount: Recognition::Recognized(Money(1230)),
            date: Recognition::Recognized("2026-11-20".into()),
            seller: Recognition::Recognized("测试电子有限公司".into()),
        }
    }

    fn app(directory: &Path) -> (App, mpsc::Receiver<Work>, mpsc::Sender<Completed>) {
        let mut app = App::create(
            &egui::Context::default(),
            directory.to_owned(),
            directory.join("settings"),
        );
        let (sender, work) = mpsc::channel();
        let (done, receiver) = mpsc::channel();
        app.sender = sender;
        app.receiver = receiver;
        (app, work, done)
    }

    #[test]
    fn workspace_renders_regular_and_less_common_han_characters() {
        let context = egui::Context::default();
        view::configure_context(&context);
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            ui.fonts_mut(|fonts| {
                for ch in "合票 ¥￥０→×龘喆".chars() {
                    assert!(
                        fonts.has_glyph(&egui::FontId::proportional(15.0), ch),
                        "{ch}"
                    );
                }
            });
        });
        output.textures_delta.clear();
    }

    #[test]
    fn startup_opens_workspace_and_reloads_saved_identity() {
        let directory = tempfile::tempdir().unwrap();
        let (first, _, _) = app(directory.path());
        assert!(first.settings.is_none() && !first.config.configured());
        let config = Config {
            name: "测试者".into(),
            student_id: "00260001".into(),
            ..Default::default()
        };
        config.save(directory.path()).unwrap();
        let (second, _, _) = app(directory.path());
        assert!(second.settings.is_none());
        assert_eq!(second.config.name, "测试者");
    }

    #[test]
    fn selected_files_keep_order_and_pdf_replacement_resets_manual_values() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, work, _) = app(directory.path());
        let paths =
            ["发票 文件.PDF", "购买记录.png", "支付记录.jpg"].map(|s| directory.path().join(s));
        for path in &paths {
            std::fs::write(path, b"fixture").unwrap();
        }
        app.add_files(paths.clone());
        assert_eq!(app.purchases, paths[1..2]);
        assert_eq!(app.payments, paths[2..]);
        assert!(matches!(work.recv().unwrap(), Work::Extract(_, 1)));
        app.review.number = "12345678".into();
        app.review.amount = "999".into();
        app.review.confirmed = true;
        app.data = Some(invoice());
        app.set_pdf(directory.path().join("另一张.pdf"));
        assert!(
            app.data.is_none()
                && app.review.number.is_empty()
                && app.review.amount.is_empty()
                && !app.review.confirmed
        );
        assert!(matches!(work.recv().unwrap(), Work::Extract(_, 2)));
        app.clear();
        assert!(
            app.pdf.is_none()
                && app.purchases.is_empty()
                && app.payments.is_empty()
                && !app.extracting
        );
    }

    #[test]
    fn named_screenshots_preserve_group_order_before_balancing_unknowns() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _, _) = app(directory.path());
        let paths = [
            "支付凭证1.png",
            "账单详情2.JPG",
            "订单详情1.png",
            "订单截图2.png",
            "未命名.png",
        ]
        .map(|name| directory.path().join(name));
        for path in &paths {
            std::fs::write(path, b"fixture").unwrap();
        }
        app.add_files(paths.clone());
        assert_eq!(app.payments, paths[..2]);
        assert_eq!(app.purchases, paths[2..]);
    }

    #[test]
    fn late_extraction_does_not_restore_a_cleared_invoice() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _, done) = app(directory.path());
        app.generation.store(5, Ordering::Relaxed);
        app.extracting = true;
        app.clear();
        done.send(Completed::Extract(5, Ok((invoice(), "stale".into()))))
            .unwrap();
        app.completed();
        assert!(app.data.is_none() && app.review.number.is_empty() && !app.extracting);
        app.pdf = Some(directory.path().join("current.pdf"));
        app.extracting = true;
        done.send(Completed::Extract(
            6,
            Err(paymerge_pdf::message("损坏的 PDF")),
        ))
        .unwrap();
        app.completed();
        assert!(app.pdf.is_some() && !app.extracting && app.error);
    }

    #[test]
    fn replacing_a_reviewed_invoice_cannot_silently_export_the_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("发票.pdf");
        std::fs::write(&path, b"invoice 1").unwrap();
        let original = paymerge_pdf::update::hash_file(&path).unwrap();
        let held = reviewed_input(&path, &original).unwrap();
        assert!(std::fs::write(&path, b"invoice 2").is_err());
        drop(held);
        std::fs::write(&path, b"invoice 2").unwrap();
        assert!(reviewed_input(&path, &original).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"invoice 2");
    }

    #[test]
    fn worker_failure_unblocks_the_workspace_and_keeps_materials() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, work, done) = app(directory.path());
        drop(work);
        drop(done);
        app.set_pdf(directory.path().join("发票.pdf"));
        assert!(app.error && !app.extracting && app.pdf.is_some());
        app.merging = true;
        app.completed();
        assert!(app.error && !app.merging && app.pdf.is_some());
    }

    #[test]
    fn checking_receipts_never_replaces_reviewed_invoice_values() {
        use egui_kittest::{Harness, kittest::Queryable};
        use paymerge_pdf::extract::RecordGroup;
        let directory = tempfile::tempdir().unwrap();
        let (mut app, work, done) = app(directory.path());
        app.data = Some(invoice());
        app.review = Review::from_invoice(app.data.as_ref().unwrap());
        app.purchases.push("购买记录.png".into());
        app.payments.push("支付记录.jpg".into());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(760.0, 590.0))
            .with_context_setup(view::configure_context)
            .build_ui_state(
                |ui, app: &mut App| {
                    app.completed();
                    app.panels(ui);
                    app.record_dialog(ui.ctx());
                },
                app,
            );
        harness.get_by_label("核对截图金额").click();
        // The worker spinner deliberately keeps requesting a repaint.
        harness.run_steps(3);
        assert!(
            matches!(work.try_recv(), Ok(Work::CheckRecords(buy, pay, 0)) if buy.len() == 1 && pay.len() == 1)
        );
        assert!(harness.state().checking_records && !harness.state().can_output());
        done.send(Completed::Records(
            0,
            Ok(Some(RecordCheck {
                purchases: RecordGroup {
                    amounts: vec![Recognition::Recognized(Money(900))],
                    total: Some(Money(900)),
                    duplicate: false,
                },
                payments: RecordGroup {
                    amounts: vec![Recognition::Missing],
                    ..Default::default()
                },
            })),
        ))
        .unwrap();
        harness.step();
        harness.run();
        assert!(harness.state().record_check.is_some());
        harness.get_by_label("关闭").click();
        harness.run();
        let state = harness.state();
        assert!(state.record_check.is_none() && !state.checking_records);
        assert_eq!(state.review.amount, "12.30");
        assert!(!state.review.confirmed);

        harness.get_by_label("核对截图金额").click();
        harness.run_steps(3);
        harness.get_by_label("取消核对").click();
        harness.run_steps(3);
        assert!(!harness.state().checking_records);
        done.send(Completed::Records(
            0,
            Ok(Some(RecordCheck {
                purchases: RecordGroup::default(),
                payments: RecordGroup::default(),
            })),
        ))
        .unwrap();
        harness.step();
        assert!(harness.state().record_check.is_none());
        assert_eq!(harness.state().purchases.len(), 1);
        assert_eq!(harness.state().payments.len(), 1);
    }

    #[test]
    fn output_uses_reviewed_fields_and_failure_keeps_inputs() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, work, done) = app(directory.path());
        app.config = Config {
            name: "测试者".into(),
            student_id: "00260001".into(),
            ..Default::default()
        };
        app.pdf = Some(directory.path().join("invoice.pdf"));
        app.purchases = vec![
            directory.path().join("buy.png"),
            directory.path().join("buy2.png"),
        ];
        app.payments = vec![directory.path().join("pay.png")];
        app.data = Some(invoice());
        app.review = Review::from_invoice(app.data.as_ref().unwrap());
        app.review.amount = "23.45".into();
        app.config.student_id.clear();
        app.output();
        assert!(app.settings == Some(SettingsMode::Export) && work.try_recv().is_err());
        app.settings = None;
        app.config.student_id = "00260001".into();
        app.output();
        match work.recv().unwrap() {
            Work::Merge {
                buy,
                pay,
                output,
                overwrite,
                ..
            } => {
                assert!(buy == app.purchases && pay == app.payments && !overwrite);
                assert_eq!(
                    output.file_name().unwrap(),
                    "测试者_00260001_23.45_1234.pdf"
                );
                done.send(Completed::Merge(
                    output,
                    Err(paymerge_pdf::message("文件被占用")),
                ))
                .unwrap();
            }
            _ => panic!("expected merge request"),
        }
        app.completed();
        assert!(
            app.pdf.is_some()
                && app.purchases.len() == 2
                && app.payments.len() == 1
                && app.error
                && !app.merging
        );
        assert_eq!(app.review.amount, "23.45");
    }

    #[cfg(windows)]
    #[test]
    fn first_export_collects_identity_and_resumes_merge() {
        use egui_kittest::{Harness, kittest::Queryable};
        let directory = tempfile::tempdir().unwrap();
        let (mut app, work, _) = app(directory.path());
        app.pdf = Some(directory.path().join("invoice.pdf"));
        app.purchases.push(directory.path().join("buy.png"));
        app.payments.push(directory.path().join("pay.png"));
        app.data = Some(invoice());
        app.review = Review::from_invoice(app.data.as_ref().unwrap());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(760.0, 590.0))
            .with_context_setup(view::configure_context)
            .build_ui_state(
                |ui, app: &mut App| {
                    app.panels(ui);
                    app.configuration(ui.ctx());
                },
                app,
            );
        harness.get_by_label("合并 PDF").click();
        harness.run();
        assert!(harness.state().settings == Some(SettingsMode::Export));
        harness.state_mut().draft.name = "张三".into();
        harness.state_mut().draft.student_id = "00260001".into();
        harness.get_by_label("保存并合并").click();
        harness.run();
        assert!(
            matches!(work.try_recv(), Ok(Work::Merge {output, ..}) if output.ends_with("张三_00260001_12.30_1234.pdf"))
        );
        assert_eq!(
            Config::load(&harness.state().data_dir).unwrap().student_id,
            "00260001"
        );
    }

    #[cfg(windows)]
    #[test]
    fn agent_dialog_copies_the_displayed_prompt() {
        use egui_kittest::{Harness, kittest::Queryable};
        let directory = tempfile::tempdir().unwrap();
        let (app, _, _) = app(directory.path());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(760.0, 590.0))
            .with_context_setup(view::configure_context)
            .build_ui_state(
                |ui, app: &mut App| {
                    app.panels(ui);
                    app.agent_dialog(ui.ctx());
                },
                app,
            );
        harness.get_by_label("Agent 自动合并").click();
        harness.run();
        let prompt = harness.state().agent_prompt.clone().unwrap();
        assert!(prompt.contains(std::env::current_exe().unwrap().to_str().unwrap()));
        assert!(prompt.contains("--student-id \"<学号>\"") && prompt.contains("inspect --invoice"));
        harness.get_by_label("复制提示词").click();
        let mut copied = false;
        for _ in 0..6 {
            harness.step();
            copied |= harness.output().platform_output.commands.iter().any(
                |command| matches!(command, egui::OutputCommand::CopyText(text) if text == &prompt),
            );
        }
        assert!(copied && harness.state().agent_prompt.is_none());
    }

    #[test]
    fn headless_layout_handles_recognized_missing_and_conflicting_fields() {
        let directory = tempfile::tempdir().unwrap();
        let context = egui::Context::default();
        let mut app = App::create(
            &context,
            directory.path().to_owned(),
            directory.path().join("settings"),
        );
        app.settings = None;
        for state in 0..3 {
            let mut data = invoice();
            if state == 1 {
                data.has_text = false;
                data.amount = Recognition::Missing;
                data.number = Recognition::Missing;
            }
            if state == 2 {
                data.amount = Recognition::Conflict(vec![Money(1230), Money(4560)]);
            }
            app.review = Review::from_invoice(&data);
            app.data = Some(data);
            let mut result = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(920.0, 820.0),
                    )),
                    ..Default::default()
                },
                |ui| app.content(ui),
            );
            let has_shapes = !result.shapes.is_empty();
            // No GPU renderer exists in this test, so consume its font texture delta explicitly.
            result.textures_delta.clear();
            assert!(has_shapes);
            assert_eq!(
                field_status(&app.data.as_ref().unwrap().amount),
                ["已识别", "未识别", "存在冲突，请核对"][state]
            );
        }
        #[cfg(all(windows, feature = "previews"))]
        if let Some(directory) = std::env::var_os("PAYMERGE_PREVIEW_DIR") {
            export_previews(Path::new(&directory));
        }
    }

    #[cfg(all(windows, feature = "previews"))]
    fn export_previews(output: &Path) {
        use egui_kittest::Harness;
        std::fs::create_dir_all(output).unwrap();
        for (name, ready, settings) in [
            ("workspace-empty", false, false),
            ("workspace-ready", true, false),
            ("settings", false, true),
            ("record-check", true, false),
        ] {
            let directory = tempfile::tempdir().unwrap();
            std::fs::create_dir(directory.path().join("报销材料")).unwrap();
            let mut app = App::create(
                &egui::Context::default(),
                directory.path().to_owned(),
                directory.path().join("settings"),
            );
            app.config = Config {
                name: "示例使用者".into(),
                student_id: "00260002".into(),
                ..Default::default()
            };
            app.config.set_output(
                &directory.path().join("报销材料").display().to_string(),
                directory.path(),
            );
            app.draft = app.config.clone();
            app.draft_output = "报销材料".into();
            app.settings = settings.then_some(SettingsMode::Edit);
            app.updates.notice = "已是最新公开版本".into();
            if ready {
                app.pdf = Some(PathBuf::from("电子发票_示例.pdf"));
                app.purchases = vec![PathBuf::from("购买记录_示例.png")];
                app.payments = vec![PathBuf::from("支付记录_示例.png")];
                app.data = Some(invoice());
                app.review = Review::from_invoice(app.data.as_ref().unwrap());
                app.status = "".into();
            }
            if name == "record-check" {
                let single = |amount| paymerge_pdf::extract::RecordGroup {
                    amounts: vec![Recognition::Recognized(Money(amount))],
                    total: Some(Money(amount)),
                    duplicate: false,
                };
                app.record_check = Some(RecordCheck {
                    purchases: single(1230),
                    payments: single(1130),
                });
            }
            let mut harness = Harness::builder()
                .with_size(egui::vec2(860.0, 650.0))
                .with_context_setup(view::configure_context)
                .build_ui_state(
                    |ui, app: &mut App| {
                        app.panels(ui);
                        let context = ui.ctx().clone();
                        app.configuration(&context);
                        app.record_dialog(&context);
                    },
                    app,
                );
            harness.run();
            harness
                .render()
                .unwrap()
                .save(output.join(format!("{name}.png")))
                .unwrap();
        }
    }
}
