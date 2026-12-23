use crate::{app::App, workspace::Workspace};
use eframe::egui::{self, TextEdit, Ui};
use serial_assistant_rust::{
    session::{Command, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
};
use std::time::{Duration, Instant};

pub fn ssh(workspace: &mut Workspace, ui: &mut Ui) {
    {
        ui.horizontal(|ui| {
            ui.label("已儲存設定");
            egui::ComboBox::from_id_salt("ssh-profiles")
                .selected_text(&workspace.draft.name)
                .show_ui(ui, |ui| {
                    for profile in &workspace.saved {
                        if ui.selectable_label(false, &profile.name).clicked() {
                            workspace.draft = profile.clone();
                        }
                    }
                });
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("名稱");
        ui.add(TextEdit::singleline(&mut workspace.draft.name).desired_width(90.0));
        ui.label("主機");
        ui.add(TextEdit::singleline(&mut workspace.draft.host).desired_width(160.0));
        ui.label("埠");
        ui.add(egui::DragValue::new(&mut workspace.draft.port).range(1..=65535));
        ui.label("使用者");
        ui.add(TextEdit::singleline(&mut workspace.draft.user).desired_width(110.0));
        if ui.button("新建 SSH 連線").clicked() {
            workspace.connect();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("OpenSSH 私鑰（留空使用密碼）");
        ui.add(TextEdit::singleline(&mut workspace.draft.key_path).desired_width(300.0));
        if ui.button("選擇私鑰").clicked()
            && let Some(path) = rfd::FileDialog::new().pick_file()
        {
            workspace.draft.key_path = path.to_string_lossy().into();
        }
        if ui.button("儲存連線設定").clicked()
            && let Err(e) = workspace.save()
        {
            workspace.error = Some(e);
        }
    });
    if let Some(error) = workspace.error.clone() {
        ui.colored_label(egui::Color32::LIGHT_RED, error);
        if ui.button("關閉提示").clicked() {
            workspace.error = None;
        }
    }
    ui.horizontal_wrapped(|ui| {
        for tab in &workspace.tabs {
            ui.selectable_value(
                &mut workspace.selected,
                Some(tab.identity),
                format!("{} #{}", tab.profile.name, tab.identity.session.value()),
            );
        }
    });
    let Some(id) = workspace.selected else {
        ui.label("新增連線後，在終端區按一下取得鍵盤焦點。登入內容不寫入 log 或 MCP。");
        return;
    };
    let Some(state) = workspace.manager.get(id.session).map(|s| s.state) else {
        return;
    };
    let mut close = false;
    let mut remove = false;
    let mut reconnect = false;
    ui.horizontal(|ui| {
        ui.label(format!("#{}, {state:?}", id.session.value()));
        if matches!(state, State::Closed | State::Failed) {
            reconnect = ui.button("重新連線").clicked();
            remove = ui.button("移除此分頁").clicked();
        } else {
            close = ui.button("關閉連線").clicked();
        }
        ui.label("複製：選取後 Ctrl+C；整頁：Ctrl+Shift+C；貼上：Ctrl+V");
    });
    if close {
        workspace.cancel(id);
    }
    if reconnect {
        workspace.reconnect(id);
        return;
    }
    if remove {
        workspace.remove(id);
        return;
    }
    let any_prompt = workspace.tabs.iter().any(|t| t.pending.is_some());
    let Some(tab) = workspace.tabs.iter_mut().find(|t| t.identity == id) else {
        return;
    };
    if let Some(error) = &tab.error {
        ui.colored_label(egui::Color32::LIGHT_RED, error);
    }
    let output = crate::terminal_view::view(
        ui,
        &mut tab.terminal,
        format!("ssh-{}-{}", id.session.value(), id.generation),
        state == State::Ready && !any_prompt,
    );
    let current = tab.terminal.screen().size();
    if let Some(error) = output.error {
        tab.error = Some(error);
    }
    let size_changed = (current.0.get(), current.1.get()) != output.size;
    if size_changed && state == State::Ready {
        let key = ui.make_persistent_id(("resize", id.session.value()));
        let previous = ui.ctx().data_mut(|d| d.get_temp::<Instant>(key));
        if previous.is_none_or(|time| time.elapsed() >= Duration::from_millis(50))
            && let Some(conn) = &tab.connection
            && conn
                .commands
                .try_send(Command::Resize {
                    rows: output.size.0,
                    columns: output.size.1,
                })
                .is_ok()
        {
            let _ = tab.terminal.resize(output.size.0, output.size.1);
            ui.ctx().data_mut(|d| d.insert_temp(key, Instant::now()));
        }
    }
    for data in output.input {
        workspace.send_selected(data);
    }
}

pub fn raw(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(
            &mut app.workspace.raw_terminal_enabled,
            "互動終端模式（回覆終端查詢）",
        );
        ui.label("此頁輸入直接送往目前串口／TCP，略過 HEX、CRC 與附加 CRLF。");
    });
    let enabled = app.connected
        && !app.workspace.tabs.iter().any(|t| t.pending.is_some())
        && !app.busy
        && !app.file_sending
        && app.schedule.is_none()
        && app.settings.mode != "UDP";
    let output =
        crate::terminal_view::view(ui, &mut app.workspace.raw_terminal, "raw-terminal", enabled);
    let _ = app
        .workspace
        .raw_terminal
        .resize(output.size.0, output.size.1);
    if let Some(error) = output.error {
        app.fail(error);
    }
    for data in output.input {
        if data.len() > 8192 {
            app.fail("串口終端單次輸入最多8192位元組，未送出。");
            continue;
        }
        if app.command(crate::worker::Command::Write(data)) {
            app.busy = true;
        }
    }
}

pub fn prompts(workspace: &mut Workspace, ctx: &egui::Context) {
    let mut answers = vec![];
    let mut cancelled = vec![];
    for tab in &mut workspace.tabs {
        let Some(pending) = &mut tab.pending else {
            continue;
        };
        let id = tab.identity;
        egui::Window::new(format!("SSH 驗證 #{}", id.session.value()))
            .id(egui::Id::unique(("ssh-prompt", id.session.value())))
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(&pending.text);
                match pending.ticket.kind {
                    PromptKind::HostTrust => {
                        ui.horizontal(|ui| {
                            if ui.button("僅信任本次").clicked() {
                                answers.push((id, Answer::Trust(Trust::Once)));
                            }
                            if ui.button("記住此主機").clicked() {
                                answers.push((id, Answer::Trust(Trust::Remember)));
                            }
                        });
                    }
                    PromptKind::Credentials => {
                        let response = ui.add(
                            TextEdit::singleline(&mut *pending.secret)
                                .password(true)
                                .desired_width(300.0),
                        );
                        let focus_id =
                            ui.make_persistent_id(("auth-focus", pending.ticket.request_id));
                        let focused = ui
                            .ctx()
                            .data_mut(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
                        if !focused {
                            response.request_focus();
                            ui.ctx().data_mut(|d| d.insert_temp(focus_id, true));
                        }
                        if ui.button("登入").clicked()
                            || (response.has_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            answers.push((
                                id,
                                Answer::Credentials(Secret::new(std::mem::take(
                                    &mut *pending.secret,
                                ))),
                            ));
                        }
                    }
                }
                if ui.button("取消連線").clicked() {
                    cancelled.push(id);
                }
            });
    }
    for id in cancelled {
        workspace.cancel(id);
    }
    for (id, answer) in answers {
        workspace.answer(id, answer);
    }
}
