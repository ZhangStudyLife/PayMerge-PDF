use super::*;
use paymerge_pdf::{extract::RecordGroup, model::Money};

fn group(
    ui: &mut egui::Ui,
    name: &str,
    paths: &[PathBuf],
    group: &RecordGroup,
    invoice: Option<Money>,
) {
    if paths.is_empty() {
        return;
    }
    ui.add_space(8.0);
    let (summary, warning) = match group.total {
        Some(total) => match invoice {
            Some(value) if value == total => (format!("合计 {total} 元，与票面相同"), false),
            Some(value) if value.0 < 0 => (format!("合计 {total} 元，红字发票请人工核对"), true),
            Some(value) => {
                let direction = if total > value { "多" } else { "少" };
                let gap = Money((total.0 - value.0).abs());
                (format!("合计 {total} 元，比票面{direction} {gap} 元"), true)
            }
            None => (format!("合计 {total} 元"), false),
        },
        None if group.duplicate => ("有重复截图，未合计".into(), true),
        None => ("有金额待核对，未合计".into(), true),
    };
    ui.horizontal(|ui| {
        ui.strong(format!("{name}（{}）", paths.len()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.colored_label(if warning { view::SEAL } else { ACCENT }, summary);
        });
    });
    for (path, amount) in paths.iter().zip(&group.amounts) {
        ui.horizontal(|ui| {
            let label = match amount {
                Recognition::Recognized(value) => format!("{value} 元"),
                Recognition::Conflict(_) => "多个金额".into(),
                Recognition::Missing => "待核对".into(),
            };
            let width = (ui.available_width() - 165.0).max(100.0);
            ui.allocate_ui(egui::vec2(width, 18.0), |ui| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ui.add(egui::Label::new(RichText::new(name).size(12.0).color(MUTED)).truncate())
                    .on_hover_ui(|ui| {
                        ui.label(path.display().to_string());
                    });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(label).size(12.0).color(MUTED));
            });
        });
    }
}

impl App {
    pub(super) fn check_records_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                !self.extracting && !self.merging,
                egui::Button::new("核对截图金额").frame(false),
            )
            .on_hover_text("用本机中文 OCR 分别核对购买与支付记录，不改动发票金额")
            .clicked()
        {
            self.checking_records = true;
            self.set_status("本机正在识别截图…", false);
            self.enqueue(Work::CheckRecords(
                self.purchases.clone(),
                self.payments.clone(),
                self.generation.load(Ordering::Relaxed),
            ));
        }
    }

    pub(super) fn record_dialog(&mut self, context: &egui::Context) {
        if self.checking_records {
            let modal =
                egui::Modal::new(egui::Id::unique("reading_receipts")).show(context, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "正在本机核对 {} 张截图",
                            self.purchases.len() + self.payments.len()
                        ));
                        if ui.button("取消核对").clicked() {
                            ui.close();
                        }
                    });
                });
            if modal.should_close() {
                self.generation.fetch_add(1, Ordering::Relaxed);
                self.checking_records = false;
                self.set_status("已取消核对", false);
            }
            return;
        }
        let Some(check) = &self.record_check else {
            return;
        };
        let amount = Money::parse(&self.review.amount);
        let modal = egui::Modal::new(egui::Id::unique("record_check"))
            .frame(egui::Frame::window(&context.global_style()).inner_margin(24))
            .show(context, |ui| {
                ui.set_width(470.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("核对截图金额").size(22.0).strong());
                    if let Some(value) = amount {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("票面  {value} 元")).size(16.0));
                        });
                    }
                });
                ui.label(
                    RichText::new("每张截图按一笔实付核对，支出按正数显示。请以原件为准。")
                        .size(12.0)
                        .color(MUTED),
                );
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        group(ui, "购买记录", &self.purchases, &check.purchases, amount);
                        if !self.purchases.is_empty() && !self.payments.is_empty() {
                            ui.add_space(8.0);
                        }
                        group(ui, "支付记录", &self.payments, &check.payments, amount);
                    });
                ui.add_space(8.0);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("关闭").color(Color32::WHITE))
                                .min_size(egui::vec2(78.0, 32.0))
                                .fill(ACCENT),
                        )
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
        if modal.should_close() {
            self.record_check = None;
        }
    }
}
