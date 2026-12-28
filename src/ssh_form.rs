//! "New SSH connection" window opened from the session strip.
use crate::workspace::Workspace;
use eframe::egui::{self, TextEdit};

/// Starts a connection from the draft and closes the form once a tab exists for it.
pub fn connect(workspace: &mut Workspace) {
    let before = workspace.tabs.len();
    workspace.connect();
    if workspace.tabs.len() > before {
        workspace.form_open = false;
    }
}

pub fn show(workspace: &mut Workspace, ctx: &egui::Context, position: egui::Pos2) {
    if !workspace.form_open {
        return;
    }
    let mut open = true;
    let mut start = false;
    egui::Window::new("新增 SSH 連線")
        .collapsible(false)
        .resizable(false)
        .default_pos(position)
        .open(&mut open)
        .show(ctx, |ui| {
            egui::Grid::new("ssh-form")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    ui.label("已儲存");
                    egui::ComboBox::from_id_salt("ssh-profiles")
                        .selected_text(&workspace.draft.name)
                        .width(250.0)
                        .show_ui(ui, |ui| {
                            for profile in &workspace.saved {
                                if ui.selectable_label(false, &profile.name).clicked() {
                                    workspace.draft = profile.clone();
                                }
                            }
                        });
                    ui.end_row();
                    ui.label("主機");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut workspace.draft.host).desired_width(190.0),
                        );
                        ui.add(egui::DragValue::new(&mut workspace.draft.port).range(1..=65535))
                            .on_hover_text("埠");
                    });
                    ui.end_row();
                    ui.label("使用者");
                    ui.add(TextEdit::singleline(&mut workspace.draft.user).desired_width(250.0));
                    ui.end_row();
                    ui.label("私鑰");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut workspace.draft.key_path)
                                .hint_text("留空使用密碼")
                                .desired_width(190.0),
                        );
                        if ui.button("選擇").clicked()
                            && let Some(path) = rfd::FileDialog::new().pick_file()
                        {
                            workspace.draft.key_path = path.to_string_lossy().into();
                        }
                    });
                    ui.end_row();
                    ui.label("名稱");
                    ui.add(TextEdit::singleline(&mut workspace.draft.name).desired_width(250.0));
                    ui.end_row();
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                start = ui.button("連線").clicked();
                if ui.button("儲存設定").clicked()
                    && let Err(e) = workspace.save()
                {
                    workspace.error = Some(e);
                }
            });
        });
    if start {
        connect(workspace);
    }
    if !open {
        workspace.form_open = false;
    }
}
