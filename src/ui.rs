use crate::{app::App, settings::Preset, worker::Command};
use eframe::egui::{self, ComboBox, DragValue, ScrollArea, TextEdit, Ui};

fn choice(ui: &mut Ui, label: &str, value: &mut String, values: &[(&str, &str)]) {
    ui.label(label);
    let selected = values
        .iter()
        .find(|v| v.0 == value)
        .map(|v| v.1)
        .unwrap_or(value);
    ComboBox::from_id_salt(label)
        .selected_text(selected)
        .width(90.0)
        .show_ui(ui, |ui| {
            for &(key, label) in values {
                ui.selectable_value(value, key.into(), label);
            }
        });
}

pub fn render(app: &mut App, ui: &mut Ui) {
    egui::Panel::top("connection").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.heading("串列埠助手");
            ui.label(egui::RichText::new("Rust · egui").weak());
            ui.label(egui::RichText::new("MCP / WebView").weak());
            if app.preview {
                ui.label("介面預覽");
            }
            ui.add_enabled_ui(app.worker.is_none(), |ui| {
                choice(
                    ui,
                    "模式",
                    &mut app.settings.mode,
                    &[
                        ("Serial", "串列埠"),
                        ("TCP Client", "TCP Client"),
                        ("TCP Server", "TCP Server"),
                        ("UDP", "UDP"),
                    ],
                );
            });
        });
        let serial = app.settings.mode == "Serial";
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(app.worker.is_none(), |ui| {
                if serial {
                    ui.label("串列埠");
                    ui.add(TextEdit::singleline(&mut app.settings.port).desired_width(90.0));
                    ComboBox::from_id_salt("ports")
                        .selected_text("選擇")
                        .width(60.0)
                        .show_ui(ui, |ui| {
                            for port in &app.ports {
                                ui.selectable_value(&mut app.settings.port, port.clone(), port);
                            }
                        });
                    if ui.button("重新整理").clicked() {
                        app.refresh_ports();
                    }
                    ui.label("鮑率");
                    ui.add(TextEdit::singleline(&mut app.settings.baud).desired_width(85.0));
                    ComboBox::from_id_salt("baud_rates")
                        .selected_text("常用")
                        .width(60.0)
                        .show_ui(ui, |ui| {
                            for baud in [
                                "9600", "19200", "38400", "57600", "115200", "230400", "460800",
                                "921600",
                            ] {
                                ui.selectable_value(&mut app.settings.baud, baud.into(), baud);
                            }
                        });
                } else {
                    if app.settings.mode != "TCP Client" {
                        ui.label("本機位址");
                        ui.add(
                            TextEdit::singleline(&mut app.settings.local_address)
                                .desired_width(210.0),
                        );
                    }
                    if app.settings.mode != "TCP Server" {
                        ui.label("遠端位址");
                        ui.add(
                            TextEdit::singleline(&mut app.settings.remote_address)
                                .desired_width(210.0),
                        );
                    }
                    ui.label("格式：主機:埠");
                }
            });
            let label = if app.worker.is_some() && (!serial || app.connected) {
                "關閉連線"
            } else if app.worker.is_some() {
                "取消開啟"
            } else {
                "開啟連線"
            };
            if ui.button(label).clicked() {
                app.toggle_port();
            }
        });
        if serial {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(app.worker.is_none(), |ui| {
                    choice(
                        ui,
                        "資料位元",
                        &mut app.settings.data_bits,
                        &[("5", "5"), ("6", "6"), ("7", "7"), ("8", "8")],
                    );
                    choice(
                        ui,
                        "同位檢查",
                        &mut app.settings.parity,
                        &[
                            ("None", "無"),
                            ("Odd", "奇數"),
                            ("Even", "偶數"),
                            ("Mark", "固定 1"),
                            ("Space", "固定 0"),
                        ],
                    );
                    choice(
                        ui,
                        "停止位元",
                        &mut app.settings.stop_bits,
                        &[("One", "1"), ("OnePointFive", "1.5"), ("Two", "2")],
                    );
                    choice(
                        ui,
                        "流量控制",
                        &mut app.settings.flow,
                        &[
                            ("None", "無"),
                            ("XOnXOff", "XON／XOFF"),
                            ("RequestToSend", "RTS／CTS"),
                            ("RequestToSendXOnXOff", "RTS／CTS + XON／XOFF"),
                        ],
                    );
                });
                let dtr = ui.checkbox(&mut app.settings.dtr, "DTR").changed();
                let hardware = app.settings.flow.starts_with("RequestToSend");
                let rts = ui
                    .add_enabled(!hardware, egui::Checkbox::new(&mut app.settings.rts, "RTS"))
                    .changed();
                if app.connected && (dtr || rts) {
                    app.command(Command::Signals(app.settings.dtr, app.settings.rts));
                }
            });
        }
    });
    egui::Panel::bottom("status").show(ui, |ui| {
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
        });
    });
    if app.tab < 4 {
        egui::Panel::bottom("send")
            .resizable(true)
            .default_size(235.0)
            .min_size(180.0)
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("send_scroll")
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong("發送內容");
                            ui.label("Ctrl + Enter 發送");
                            ui.checkbox(&mut app.settings.tx_hex, "HEX 發送");
                            ui.checkbox(&mut app.settings.crlf, "附加 CRLF（文字）");
                        });
                        ui.add_sized(
                            [ui.available_width(), 75.0],
                            TextEdit::multiline(&mut app.settings.draft).code_editor(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    app.connected && !app.busy && !app.file_sending,
                                    egui::Button::new("發送"),
                                )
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
                        ui.horizontal_wrapped(|ui| {
                            ui.label("附加校驗");
                            let names = ["無", "Modbus CRC16", "累加和補數", "異或和"];
                            ComboBox::from_id_salt("checksum")
                                .selected_text(names[app.settings.checksum])
                                .show_ui(ui, |ui| {
                                    for (i, name) in names.iter().enumerate() {
                                        ui.selectable_value(&mut app.settings.checksum, i, *name);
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
                    });
            });
    }
    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [
                "接收",
                "多條指令",
                "資料波形",
                "收發檢視",
                "SSH 終端",
                "串口／TCP 終端",
            ]
            .iter()
            .enumerate()
            {
                ui.selectable_value(&mut app.tab, i, *name);
            }
        });
        ui.separator();
        match app.tab {
            4 => crate::workspace_ui::ssh(&mut app.workspace, ui),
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
        }
    });
    if app.tab < 4
        && !app.workspace.tabs.iter().any(|t| t.pending.is_some())
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter))
    {
        app.send_draft();
    }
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
                    match app.settings.write() {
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
