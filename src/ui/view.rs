use super::*;

const PAPER: Color32 = Color32::from_rgb(248, 246, 240);
const LIGHT: Color32 = Color32::from_rgb(241, 239, 232);
const LINE: Color32 = Color32::from_rgb(216, 211, 201);
pub(super) const SEAL: Color32 = Color32::from_rgb(153, 61, 47);

fn brush_rule(ui: &mut egui::Ui) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
    let points = (0..15)
        .map(|i| {
            egui::pos2(
                rect.left() + rect.width() * i as f32 / 14.0,
                rect.center().y + (i as f32 * 1.7).sin() * 0.35,
            )
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, egui::Stroke::new(0.8, LINE)));
}

fn material_card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(LIGHT)
        .inner_margin(16)
        .corner_radius(2)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(98.0);
            content(ui);
        });
}

fn file_label(ui: &mut egui::Ui, path: &Path) {
    ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
        .on_hover_ui(|ui| {
            ui.label(path.display().to_string());
        });
}

fn record_card(ui: &mut egui::Ui, label: &str, files: &mut Vec<PathBuf>, enabled: bool) {
    material_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{label}（{}）", files.len()))
                    .color(MUTED)
                    .size(12.0),
            );
            if ui.add_enabled(enabled, egui::Button::new("添加")).clicked()
                && let Some(paths) = rfd::FileDialog::new()
                    .set_title(format!("添加{label}"))
                    .add_filter("截图", &["png", "jpg", "jpeg"])
                    .pick_files()
            {
                files.extend(paths);
            }
        });
        ui.add_space(8.0);
        let mut remove = None;
        let row_height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Body));
        egui::ScrollArea::vertical()
            .id_salt(label)
            .max_height(3.0 * row_height + 2.0 * ui.spacing().item_spacing.y)
            .min_scrolled_height(0.0)
            .show_rows(ui, row_height, files.len(), |ui, visible| {
                for i in visible {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(enabled, egui::Button::new("×").frame(false))
                            .on_hover_text("移除这张截图")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                        file_label(ui, &files[i]);
                    });
                }
            });
        if let Some(i) = remove {
            files.remove(i);
        }
    });
}

impl App {
    pub(super) fn can_output(&self) -> bool {
        !self.merging
            && !self.checking_records
            && !self.extracting
            && !self.purchases.is_empty()
            && !self.payments.is_empty()
            && self
                .data
                .as_ref()
                .is_some_and(|data| self.review.validated(data).is_ok())
    }
    pub(super) fn open_configuration(&mut self, mode: SettingsMode) {
        self.draft = self.config.clone();
        self.draft_output = self.config.output_for_edit(&self.app_dir);
        self.settings = Some(mode);
    }
    pub(super) fn panels(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(PAPER).inner_margin(30))
            .show(ui, |ui| {
                if self.settings.is_some() || self.checking_records || self.record_check.is_some() {
                    ui.disable();
                }
                egui::Panel::bottom("output")
                    .exact_size(82.0)
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(PAPER))
                    .show(ui, |ui| self.output_bar(ui));
                self.content(ui);
            });
    }
    pub(super) fn content(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("合票")
                    .font(egui::FontId::new(
                        40.0,
                        egui::FontFamily::Name("ink".into()),
                    ))
                    .color(ACCENT),
            );
            let logo = self.logo.get_or_insert_with(|| {
                let pixels = logo_pixels();
                let size = [pixels.width() as usize, pixels.height() as usize];
                ui.ctx().load_texture(
                    "合票",
                    egui::ColorImage::from_rgba_unmultiplied(size, &pixels),
                    egui::TextureOptions::LINEAR,
                )
            });
            ui.image((logo.id(), egui::Vec2::splat(30.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new(self.updates.badge()).size(13.0))
                            .frame(false),
                    )
                    .clicked()
                {
                    self.updates.open = true;
                    self.updates.check();
                }
                if ui
                    .add_enabled(
                        !self.merging,
                        egui::Button::new(RichText::new("设置").size(13.0)).frame(false),
                    )
                    .clicked()
                {
                    self.open_configuration(SettingsMode::Edit);
                }
                ui.hyperlink_to("给个 Star", paymerge_pdf::update::REPOSITORY_URL)
                    .on_hover_text("在 GitHub 仓库右上角点击 Star 支持合票");
                if ui.button("Agent 自动合并").clicked() {
                    match std::env::current_exe() {
                        Ok(exe) => self.agent_prompt = Some(self.merge_prompt(&exe)),
                        Err(error) => {
                            self.set_status(format!("无法读取当前 EXE 路径：{error}"), true)
                        }
                    }
                }
            });
        });
        ui.add_space(7.0);
        brush_rule(ui);
        ui.add_space(19.0);
        egui::ScrollArea::vertical()
            .id_salt("materials")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.merging,
                            egui::Button::new("添加").min_size(egui::vec2(68.0, 29.0)),
                        )
                        .clicked()
                        && let Some(paths) = rfd::FileDialog::new()
                            .set_title("添加材料")
                            .add_filter("材料", &["pdf", "png", "jpg", "jpeg"])
                            .pick_files()
                    {
                        self.add_files(paths);
                    }
                    if ui
                        .add_enabled(
                            !self.merging
                                && (self.pdf.is_some()
                                    || !self.purchases.is_empty()
                                    || !self.payments.is_empty()),
                            egui::Button::new("清空").frame(false),
                        )
                        .clicked()
                    {
                        self.clear();
                        self.set_status("", false);
                    }
                    if !self.purchases.is_empty() || !self.payments.is_empty() {
                        self.check_records_button(ui);
                    }
                    if self.extracting {
                        ui.spinner();
                    }
                });
                ui.add_space(12.0);
                ui.columns(3, |columns| {
                    material_card(&mut columns[0], |ui| {
                        ui.label(RichText::new("发票").color(MUTED).size(12.0));
                        ui.add_space(17.0);
                        if let Some(path) = &self.pdf {
                            file_label(ui, path);
                        } else {
                            ui.label("—");
                        }
                    });
                    record_card(
                        &mut columns[1],
                        "购买记录",
                        &mut self.purchases,
                        !self.merging,
                    );
                    record_card(
                        &mut columns[2],
                        "支付记录",
                        &mut self.payments,
                        !self.merging,
                    );
                });
                ui.add_space(26.0);
                let enabled = self.data.is_some() && !self.extracting && !self.merging;
                let generation = self.generation.load(Ordering::Relaxed);
                ui.add_enabled_ui(enabled, |ui| {
                    ui.columns(2, |columns| {
                        let number =
                            columns[0].label(RichText::new("票号").size(12.0).color(MUTED));
                        let number = columns[0]
                            .add(
                                egui::TextEdit::singleline(&mut self.review.number)
                                    .id_salt(("invoice_number", generation))
                                    .desired_width(f32::INFINITY)
                                    .margin(egui::vec2(10.0, 9.0))
                                    .hint_text("—"),
                            )
                            .labelled_by(number.id);
                        let amount =
                            columns[1].label(RichText::new("金额 / 元").size(12.0).color(MUTED));
                        let amount = columns[1]
                            .add(
                                egui::TextEdit::singleline(&mut self.review.amount)
                                    .id_salt(("invoice_amount", generation))
                                    .desired_width(f32::INFINITY)
                                    .font(egui::FontId::proportional(19.0))
                                    .margin(egui::vec2(10.0, 7.0))
                                    .hint_text("—"),
                            )
                            .labelled_by(amount.id);
                        if number.changed() || amount.changed() {
                            self.review.confirmed = false;
                        }
                    });
                });
                if let Some(data) = &self.data {
                    if data.needs_review() {
                        use paymerge_pdf::model::OcrStatus;
                        ui.add_space(5.0);
                        ui.label(
                            RichText::new(match data.ocr {
                                Some(OcrStatus::Used) => "已尝试本机 OCR，请核对票号、金额和正负号",
                                Some(OcrStatus::Skipped) => "已跳过扫描页识别，请核对票号和金额",
                                Some(OcrStatus::Unavailable) => {
                                    "本机中文 OCR 不可用，请核对并补填票号和金额"
                                }
                                Some(OcrStatus::Failed | OcrStatus::Partial) => {
                                    "扫描页未能全部识别，请核对并补填票号和金额"
                                }
                                None if !data.has_text => "图片发票，请补填金额与票号",
                                None => "字段缺失或有冲突，请核对金额与票号",
                            })
                            .size(12.0)
                            .color(SEAL),
                        );
                        conflict_label(ui, "票号", &data.number);
                        conflict_label(ui, "金额（元）", &data.amount);
                        ui.checkbox(&mut self.review.confirmed, "已核对原件");
                    }
                    ui.add_space(9.0);
                    ui.horizontal(|ui| {
                        if let Some(date) = data.date.value() {
                            ui.label(RichText::new(date).size(12.0).color(MUTED));
                        }
                        if let Some(seller) = data.seller.value() {
                            ui.add(
                                egui::Label::new(RichText::new(seller).size(12.0).color(MUTED))
                                    .truncate(),
                            )
                            .on_hover_text(seller);
                        }
                    });
                }
            });
    }
    pub(super) fn merge_prompt(&self, exe: &Path) -> String {
        let folder = self.config.output_directory(&self.app_dir).ok();
        let value = |s: &str, placeholder: &str| {
            if s.is_empty() {
                placeholder.to_owned()
            } else {
                s.to_owned()
            }
        };
        let name = value(&self.config.name, "<姓名>");
        let student_id = value(&self.config.student_id, "<学号>");
        let output = folder.map_or_else(|| "<输出目录>".to_owned(), |p| p.display().to_string());
        format!(
            "请用以下 EXE 在本机合并报销材料，按参数列表启动子进程：\n{}\n\n\
             按发票匹配购买和支付截图。缺少目录、姓名或学号时问我，匹配不确定时请我核对。\n\
             逐张运行以下命令，将占位符替换为实际值：\n\
             inspect --invoice \"<发票.pdf>\"\n\
             merge --invoice \"<发票.pdf>\" --purchase \"<购买截图>\" --payment \"<支付截图>\" --output-dir \"{output}\" --name \"{name}\" --student-id \"{student_id}\"\n\n\
             多张截图就重复对应参数。需要核对实付时，可给 inspect 传入相同的截图参数。返回金额以分为单位，截图结果只供参考。\n\
             若 requires_confirmation 为 true，先让我核对原件，必要时用 --number、--amount（元）补齐，确认后加 --confirm。仅读取本机文件，不上传材料。读取 UTF-8 JSON，汇总生成的 PDF 路径和待处理项。",
            exe.display()
        )
    }

    pub(super) fn agent_dialog(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &self.agent_prompt else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::unique("agent_merge")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Agent 自动合并");
            ui.label("提示词含姓名、学号和路径。请仅交给可信的本地 Agent。");
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(270.0)
                .show(ui, |ui| {
                    ui.add(egui::Label::new(prompt.as_str()).wrap().selectable(true));
                });
            ui.separator();
            ui.horizontal(|ui| {
                let copy = ui.button("复制提示词").clicked();
                if ui.button("关闭").clicked() {
                    ui.close();
                }
                copy
            })
            .inner
        });
        if modal.inner {
            ctx.copy_text(prompt.clone());
            self.set_status("提示词已复制", false);
        }
        if modal.inner || modal.should_close() {
            self.agent_prompt = None;
        }
    }

    fn output_bar(&mut self, ui: &mut egui::Ui) {
        brush_rule(ui);
        ui.add_space(11.0);
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 164.0).max(200.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 45.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    let preview = self
                        .data
                        .as_ref()
                        .and_then(|data| self.review.validated(data).ok())
                        .and_then(|(number, amount)| {
                            filename(&self.config.name, &self.config.student_id, amount, &number)
                                .ok()
                        });
                    if let Some(preview) = preview {
                        ui.add(egui::Label::new(RichText::new(preview).size(12.0)).truncate());
                    }
                    if self.error || self.merging || !self.status.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.status).size(12.0).color(if self.error {
                                    SEAL
                                } else {
                                    MUTED
                                }),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.status);
                    } else if self.config.configured() {
                        match self
                            .output_hint
                            .get_or_init(|| self.config.output_directory(&self.app_dir).ok())
                        {
                            Some(folder) => {
                                let label = if folder == &self.app_dir {
                                    "当前目录".into()
                                } else {
                                    folder
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned()
                                };
                                ui.label(
                                    RichText::new(format!("→ {label}")).size(11.0).color(MUTED),
                                )
                                .on_hover_ui(|ui| {
                                    ui.label(folder.display().to_string());
                                });
                            }
                            None => {
                                ui.label(RichText::new("保存位置无效").size(11.0).color(SEAL));
                            }
                        }
                    }
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        self.can_output(),
                        egui::Button::new(
                            RichText::new(if self.merging {
                                "合并中…"
                            } else {
                                "合并 PDF"
                            })
                            .color(PAPER)
                            .size(16.0),
                        )
                        .fill(ACCENT)
                        .corner_radius(2)
                        .min_size(egui::vec2(145.0, 44.0)),
                    )
                    .clicked()
                {
                    self.output();
                }
            });
        });
    }
}

fn conflict_label<T: ToString>(ui: &mut egui::Ui, name: &str, field: &Recognition<T>) {
    if let Recognition::Conflict(values) = field {
        let mut candidates = values
            .iter()
            .take(4)
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("、");
        if values.len() > 4 {
            candidates.push('…');
        }
        ui.label(
            RichText::new(format!("{name}候选  {candidates}"))
                .size(12.0)
                .color(SEAL),
        );
    }
}

pub(super) fn configure_context(context: &egui::Context) {
    use egui::epaint::text::{FallbackRequest, FontInsert};
    use std::sync::{Arc, LazyLock};
    static PRIMARY: LazyLock<egui::FontData> =
        LazyLock::new(|| egui::FontData::from_owned(paymerge_pdf::bundle::font_data()));
    static HAN: LazyLock<egui::FontData> =
        LazyLock::new(|| egui::FontData::from_owned(paymerge_pdf::bundle::han_data()));
    let mut fonts = egui::FontDefinitions::empty();
    fonts
        .font_data
        .insert("noto-sc".into(), PRIMARY.clone().into());
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "noto-sc".into());
    fonts
        .families
        .get_mut(&egui::FontFamily::Monospace)
        .unwrap()
        .push("noto-sc".into());
    fonts.font_data.insert(
        "ink".into(),
        egui::FontData::from_static(include_bytes!("../../assets/PayMergeInk.ttf")).into(),
    );
    fonts.families.insert(
        egui::FontFamily::Name("ink".into()),
        vec!["ink".into(), "noto-sc".into()],
    );
    context.set_fonts(fonts);
    context.add_font_provider(Arc::new(|request: &FallbackRequest<'_>| {
        let first = request.cluster.chars().next()?;
        (0x3400..=0x9fff)
            .contains(&(first as u32))
            .then(|| FontInsert::new("noto-sc-han", HAN.clone(), Vec::new()))
    }));
    let mut style = (*context.global_style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.override_text_color = Some(ACCENT);
    style.visuals.panel_fill = PAPER;
    style.visuals.window_fill = PAPER;
    style.visuals.window_corner_radius = egui::CornerRadius::same(3);
    style.visuals.window_stroke = egui::Stroke::new(1.0, LINE);
    style.visuals.text_edit_bg_color = Some(LIGHT);
    style.visuals.selection.bg_fill = Color32::from_rgb(213, 208, 196);
    style.visuals.hyperlink_color = SEAL;
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widget.corner_radius = egui::CornerRadius::same(2);
    }
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(231, 227, 217);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(221, 216, 204);
    style.visuals.widgets.active.bg_fill = Color32::from_rgb(205, 198, 181);
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(29.0, egui::FontFamily::Name("ink".into())),
    );
    context.set_global_style(style);
}

pub(super) struct Notices {
    text: String,
    offsets: Vec<usize>,
}

impl Notices {
    pub(super) fn load() -> Self {
        let text = paymerge_pdf::bundle::notices().unwrap_or_else(|error| error.to_string());
        let mut offsets = vec![0];
        offsets.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        if offsets.last() != Some(&text.len()) {
            offsets.push(text.len());
        }
        Self { text, offsets }
    }
}

pub(super) fn notices_window(context: &egui::Context, notices: &mut Option<Notices>) {
    let Some(Notices { text, offsets }) = notices.as_ref() else {
        return;
    };
    let mut open = true;
    egui::Window::new("第三方许可")
        .open(&mut open)
        .default_width(650.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(context, |ui| {
            egui::ScrollArea::both().max_height(420.0).show_rows(
                ui,
                16.0,
                offsets.len() - 1,
                |ui, range| {
                    for index in range {
                        let line =
                            text[offsets[index]..offsets[index + 1]].trim_end_matches(['\n', '\r']);
                        ui.add(
                            egui::Label::new(RichText::new(line).monospace().size(11.0))
                                .wrap_mode(egui::TextWrapMode::Extend),
                        );
                    }
                },
            );
        });
    if !open {
        *notices = None;
    }
}
