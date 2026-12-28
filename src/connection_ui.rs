//! One-line serial/TCP/UDP connection row with a collapsible advanced row.
use crate::{app::App, settings::Settings, worker::Command};
use eframe::egui::{self, ComboBox, TextEdit, Ui};

const BAUD_RATES: [&str; 8] = [
    "9600", "19200", "38400", "57600", "115200", "230400", "460800", "921600",
];

fn combo(ui: &mut Ui, id: &str, value: &mut String, values: &[(&str, &str)]) {
    let selected = values
        .iter()
        .find(|v| v.0 == value)
        .map(|v| v.1)
        .unwrap_or(value);
    ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(90.0)
        .show_ui(ui, |ui| {
            for &(key, label) in values {
                ui.selectable_value(value, key.into(), label);
            }
        });
}

fn choice(ui: &mut Ui, label: &str, value: &mut String, values: &[(&str, &str)]) {
    ui.label(label);
    combo(ui, label, value, values);
}

/// Compact description of the serial framing, e.g. `8N1 · 無流控`.
pub fn summary(settings: &Settings) -> String {
    let parity = match settings.parity.as_str() {
        "None" => "N",
        "Odd" => "O",
        "Even" => "E",
        "Mark" => "M",
        "Space" => "S",
        other => other,
    };
    let stop = match settings.stop_bits.as_str() {
        "One" => "1",
        "OnePointFive" => "1.5",
        "Two" => "2",
        other => other,
    };
    let flow = match settings.flow.as_str() {
        "None" => "無流控",
        "XOnXOff" => "XON/XOFF",
        "RequestToSend" => "RTS/CTS",
        "RequestToSendXOnXOff" => "RTS/CTS+XON/XOFF",
        other => other,
    };
    format!("{}{parity}{stop} · {flow}", settings.data_bits)
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let serial = app.settings.mode == "Serial";
    ui.horizontal(|ui| {
        ui.add_enabled_ui(app.worker.is_none(), |ui| {
            combo(
                ui,
                "mode",
                &mut app.settings.mode,
                &[
                    ("Serial", "串列埠"),
                    ("TCP Client", "TCP Client"),
                    ("TCP Server", "TCP Server"),
                    ("UDP", "UDP"),
                ],
            );
            if serial {
                ui.add(TextEdit::singleline(&mut app.settings.port).desired_width(90.0))
                    .on_hover_text("串列埠");
                // The list is refreshed each time the menu opens.
                let ports = ui.menu_button("選", |ui| {
                    if !app.ports_menu_open {
                        app.refresh_ports();
                        app.ports_menu_open = true;
                    }
                    if app.ports.is_empty() {
                        ui.weak("找不到串列埠");
                    }
                    for port in app.ports.clone() {
                        if ui.button(&port).clicked() {
                            app.settings.port = port;
                            ui.close();
                        }
                    }
                });
                if ports.inner.is_none() {
                    app.ports_menu_open = false;
                }
                ui.add(TextEdit::singleline(&mut app.settings.baud).desired_width(85.0))
                    .on_hover_text("鮑率");
                ui.menu_button("選", |ui| {
                    for baud in BAUD_RATES {
                        if ui.button(baud).clicked() {
                            app.settings.baud = baud.into();
                            ui.close();
                        }
                    }
                });
            } else {
                if app.settings.mode != "TCP Client" {
                    ui.label("本機位址");
                    ui.add(
                        TextEdit::singleline(&mut app.settings.local_address).desired_width(210.0),
                    );
                }
                if app.settings.mode != "TCP Server" {
                    ui.label("遠端位址");
                    ui.add(
                        TextEdit::singleline(&mut app.settings.remote_address).desired_width(210.0),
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
        if serial {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new("進階").selected(app.advanced))
                    .clicked()
                {
                    app.advanced = !app.advanced;
                }
                ui.label(egui::RichText::new(summary(&app.settings)).weak());
            });
        }
    });
    if serial && app.advanced {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings(data: &str, parity: &str, stop: &str, flow: &str) -> Settings {
        Settings {
            data_bits: data.into(),
            parity: parity.into(),
            stop_bits: stop.into(),
            flow: flow.into(),
            ..Default::default()
        }
    }
    #[test]
    fn connection_summary_formats() {
        assert_eq!(
            summary(&settings("8", "None", "One", "None")),
            "8N1 · 無流控"
        );
        assert_eq!(
            summary(&settings("7", "Even", "Two", "RequestToSend")),
            "7E2 · RTS/CTS"
        );
        assert_eq!(
            summary(&settings("8", "Odd", "OnePointFive", "XOnXOff")),
            "8O1.5 · XON/XOFF"
        );
        assert_eq!(
            summary(&settings("5", "Mark", "One", "RequestToSendXOnXOff")),
            "5M1 · RTS/CTS+XON/XOFF"
        );
    }
}
