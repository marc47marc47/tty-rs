use crate::{app::App, settings::Preset};
use eframe::egui::{self, ComboBox, DragValue, ScrollArea, TextEdit, Ui};

const TABS: [&str; 6] = ["接收", "多條指令", "波形", "收發檢視", "SSH", "終端"];
const CHECKSUMS: [&str; 4] = ["無", "Modbus CRC16", "累加和補數", "異或和"];

pub fn render(app: &mut App, ui: &mut Ui) {
    // A focused terminal turns the zoom shortcuts off for the next frame.
    ui.ctx()
        .options_mut(|options| options.zoom_with_keyboard = true);
    egui::Panel::top("tabs").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, name) in TABS.iter().enumerate() {
                ui.selectable_value(&mut app.tab, i, *name);
            }
        });
    });
    // The SSH tab has its own session strip; serial settings would only take space.
    if app.tab != 4 {
        egui::Panel::top("connection").show(ui, |ui| crate::connection_ui::show(app, ui));
    }
    egui::Panel::bottom("status").show(ui, |ui| {
        if app.tab == 4 {
            crate::workspace_ui::status(&mut app.workspace, ui);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(&app.status);
            ui.separator();
            ui.label(format!(
                "接收 {} B   發送 {} B",
                app.received, app.transmitted
            ));
            if app.capture.is_some() {
                ui.label("● 正在記錄原始位元組");
            }
            if app.schedule.is_some() {
                ui.label("● 循環發送中");
            }
            if app.file_sending {
                ui.label("● 檔案發送中");
            }
            if let Some(transfer) = &app.transfer {
                ui.separator();
                if crate::transfer_ui::status(ui, transfer) {
                    app.cancel_transfer();
                }
            }
        });
    });
    if app.tab < 4 {
        egui::Panel::bottom("send")
            .resizable(true)
            .default_size(190.0)
            .min_size(150.0)
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("send_scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.strong("發送");
                            ui.checkbox(&mut app.settings.tx_hex, "HEX");
                            ui.checkbox(&mut app.settings.crlf, "附加 CRLF");
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let name = CHECKSUMS[app.settings.checksum.min(3)];
                                    if ui
                                        .add(
                                            egui::Button::new(format!("校驗：{name}"))
                                                .selected(app.checksum_open),
                                        )
                                        .clicked()
                                    {
                                        app.checksum_open = !app.checksum_open;
                                    }
                                },
                            );
                        });
                        if app.checksum_open || app.settings.checksum != 0 {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("附加校驗");
                                ComboBox::from_id_salt("checksum")
                                    .selected_text(CHECKSUMS[app.settings.checksum.min(3)])
                                    .show_ui(ui, |ui| {
                                        for (i, name) in CHECKSUMS.iter().enumerate() {
                                            ui.selectable_value(
                                                &mut app.settings.checksum,
                                                i,
                                                *name,
                                            );
                                        }
                                    });
                                ui.label("起始位元組（從 1 起算）");
                                ui.add(
                                    DragValue::new(&mut app.settings.checksum_first)
                                        .range(1..=1_000_000),
                                );
                                ui.label("排除尾端位元組");
                                ui.add(
                                    DragValue::new(&mut app.settings.checksum_trailer)
                                        .range(0..=1_000_000),
                                );
                                ui.label(&app.checksum_result);
                            });
                        }
                        ui.add_sized(
                            [ui.available_width(), 60.0],
                            TextEdit::multiline(&mut app.settings.draft).code_editor(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    app.connected && !app.busy && !app.file_sending,
                                    egui::Button::new("發送"),
                                )
                                .on_hover_text("Ctrl + Enter")
                                .clicked()
                            {
                                app.send_draft();
                            }
                            ui.label("間隔（毫秒）");
                            ui.add(
                                DragValue::new(&mut app.settings.interval).range(10..=3_600_000),
                            );
                            if ui.button("定時發送").clicked() {
                                app.start_schedule(false);
                            }
                            if ui.button("發送檔案").clicked() {
                                app.send_file();
                            }
                            if ui.button("停止發送").clicked() {
                                app.stop_sending();
                            }
                            if ui.button("清除輸入").clicked() {
                                app.settings.draft.clear();
                            }
                        });
                    });
            });
    }
    egui::CentralPanel::default().show(ui, |ui| match app.tab {
        4 => crate::workspace_ui::ssh(app, ui),
        5 => crate::workspace_ui::raw(app, ui),
        1 => presets(app, ui),
        2 => app.wave.ui(ui),
        3 => {
            ui.horizontal(|ui| {
                ui.checkbox(&mut app.trace_enabled, "記錄收發");
                if ui.button("清除紀錄").clicked() {
                    app.trace.clear();
                }
            });
            text_view(ui, "trace", &app.trace);
        }
        _ => {
            ui.horizontal_wrapped(|ui| {
                if ui.button("清除").clicked() {
                    app.clear_output();
                }
                if ui.button("儲存畫面").clicked() {
                    app.save_output();
                }
                if ui
                    .button(if app.capture.is_some() {
                        "停止記錄"
                    } else {
                        "記錄原始位元組"
                    })
                    .clicked()
                {
                    app.toggle_capture();
                }
                if ui.checkbox(&mut app.settings.rx_hex, "HEX 顯示").changed() {
                    app.decoder.reset();
                }
                ui.checkbox(&mut app.settings.timestamp, "時間戳記");
                if ui.checkbox(&mut app.settings.pinned, "置頂").changed() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                            if app.settings.pinned {
                                egui::WindowLevel::AlwaysOnTop
                            } else {
                                egui::WindowLevel::Normal
                            },
                        ));
                }
            });
            text_view(ui, "receive", &app.output);
        }
    });
    if app.tab < 4
        && !app.workspace.tabs.iter().any(|t| t.pending.is_some())
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter))
    {
        app.send_draft();
    }
    crate::workspace_ui::raw_offer(app, ui.ctx());
    crate::workspace_ui::prompts(&mut app.workspace, ui.ctx());
    if let Some(error) = app.error.clone() {
        egui::Window::new("操作未完成")
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(600.0);
                ui.label(error);
                if ui.button("關閉提示").clicked() {
                    app.error = None;
                }
                if ui.button("重試儲存設定").clicked() {
                    match app.settings.write().and_then(|()| app.workspace.save()) {
                        Ok(()) => app.error = None,
                        Err(e) => app.fail(e),
                    }
                }
                if ui.button("不儲存設定並離開").clicked() {
                    app.skip_save = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
    }
}

fn text_view(ui: &mut Ui, id: &str, text: &str) {
    ScrollArea::both()
        .id_salt(id)
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // &str is a read-only TextBuffer: selection and copying remain enabled.
            let mut view = text;
            ui.add(
                TextEdit::multiline(&mut view)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(12),
            );
        });
}

fn presets(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui.button("新增").clicked() {
            app.settings.presets.push(Preset {
                order: app.settings.presets.len() as i32 + 1,
                ..Preset::default()
            });
            app.selected = Some(app.settings.presets.len() - 1);
        }
        if ui.button("刪除選取").clicked()
            && let Some(i) = app
                .selected
                .take()
                .filter(|i| *i < app.settings.presets.len())
        {
            app.settings.presets.remove(i);
        }
        if ui.button("匯入舊 INI").clicked() {
            app.import_presets();
        }
        if ui.button("發送選取指令").clicked() {
            app.send_selected();
        }
        if ui.button("循環發送").clicked() {
            app.start_schedule(true);
        }
        if ui.button("停止循環").clicked() {
            app.schedule = None;
        }
    });
    ScrollArea::both()
        .id_salt("presets")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("command_grid")
                .striped(true)
                .min_col_width(40.0)
                .show(ui, |ui| {
                    for name in [
                        "選取",
                        "循環",
                        "註解",
                        "發送內容",
                        "HEX",
                        "順序",
                        "延遲毫秒",
                    ] {
                        ui.strong(name);
                    }
                    ui.end_row();
                    for (i, row) in app.settings.presets.iter_mut().enumerate() {
                        ui.radio_value(&mut app.selected, Some(i), (i + 1).to_string());
                        ui.checkbox(&mut row.enabled, "");
                        ui.add(TextEdit::singleline(&mut row.name).desired_width(160.0));
                        ui.add(TextEdit::singleline(&mut row.text).desired_width(330.0));
                        ui.checkbox(&mut row.hex, "");
                        ui.add(DragValue::new(&mut row.order));
                        ui.add(DragValue::new(&mut row.delay).range(0..=3_600_000));
                        ui.end_row();
                    }
                });
        });
}
