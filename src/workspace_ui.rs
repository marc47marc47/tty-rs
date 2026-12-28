use crate::{
    app::App,
    transfer_ui::{TransferState, human},
    workspace::Workspace,
};
use eframe::egui::{self, Color32, Sense, TextEdit, Ui};
use serial_assistant_rust::{
    session::{Command, State},
    session_prompt::{Answer, PromptKind, Secret, Trust},
    ssh_client::Profile,
    zmodem_transfer::Request,
};
use std::time::{Duration, Instant};

/// Tab caption: a name the user chose, otherwise `user@host`.
pub fn tab_title(profile: &Profile) -> String {
    let name = profile.name.trim();
    if name.is_empty() || name == "SSH" {
        format!("{}@{}", profile.user, profile.host)
    } else {
        name.to_owned()
    }
}

/// Colour of the status dot shown in front of a session tab.
pub fn state_color(state: State) -> Color32 {
    match state {
        State::Ready => Color32::from_rgb(53, 208, 127),
        State::Failed => Color32::from_rgb(241, 76, 76),
        State::Closed | State::Disconnected => Color32::from_rgb(154, 154, 154),
        _ => Color32::from_rgb(229, 192, 80),
    }
}

fn ended(state: State) -> bool {
    matches!(state, State::Closed | State::Failed)
}

pub fn ssh(app: &mut App, ui: &mut Ui) {
    let App {
        workspace,
        settings,
        ..
    } = app;
    let mut close = None;
    let mut remove = None;
    let mut reconnect = None;
    let strip = ui.horizontal(|ui| {
        for tab in &workspace.tabs {
            let id = tab.identity;
            let state = workspace
                .manager
                .get(id.session)
                .map_or(State::Closed, |s| s.state);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // As tall as the buttons beside it, so the dot is centred on the row.
                let height = ui.text_style_height(&egui::TextStyle::Button)
                    + 2.0 * ui.spacing().button_padding.y;
                let (dot, _) = ui.allocate_exact_size(
                    egui::vec2(10.0, height.max(ui.spacing().interact_size.y)),
                    Sense::hover(),
                );
                ui.painter()
                    .circle_filled(dot.center(), 4.5, state_color(state));
                let mut title = tab_title(&tab.profile);
                if tab.transfer.is_some() {
                    title.push_str("（傳輸）");
                }
                ui.selectable_value(&mut workspace.selected, Some(id), title)
                    .on_hover_text(format!("#{} {state:?}", id.session.value()));
                if ui.small_button("×").clicked() {
                    if ended(state) {
                        remove = Some(id);
                    } else {
                        close = Some(id);
                    }
                }
            });
        }
        if ui.button("+").on_hover_text("新增 SSH 連線").clicked() {
            workspace.form_open = !workspace.form_open;
        }
        let finished = workspace.selected.filter(|id| {
            workspace
                .manager
                .get(id.session)
                .is_some_and(|s| ended(s.state))
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(id) = finished
                && ui.button("重新連線").clicked()
            {
                reconnect = Some(id);
            }
            // The free part of the strip carries the keyboard hint: a tooltip on the
            // strip as a whole only appeared in the gaps between its widgets.
            ui.allocate_response(ui.available_size(), Sense::hover())
                .on_hover_text("選取即複製，雙擊選字、三擊選行；貼上：滑鼠右鍵、Shift+Insert 或 Ctrl+Shift+V；Ctrl+Shift+C 複製選取或整頁");
        });
    });
    let form_position = strip.response.rect.left_bottom() + egui::vec2(120.0, 8.0);
    crate::ssh_form::show(workspace, ui.ctx(), form_position);
    if let Some(id) = close {
        workspace.cancel(id);
    }
    if let Some(id) = remove {
        workspace.remove(id);
        return;
    }
    if let Some(id) = reconnect {
        workspace.reconnect(id);
        return;
    }
    let Some(id) = workspace.selected else {
        if !workspace.form_open && ui.button("新增 SSH 連線").clicked() {
            workspace.form_open = true;
        }
        return;
    };
    let Some(state) = workspace.manager.get(id.session).map(|s| s.state) else {
        return;
    };
    // An offer is answered once, through the native file dialog.
    let asked = egui::Id::unique(("transfer-asked", id.session.value(), id.generation));
    let offered = workspace
        .tabs
        .iter()
        .find(|t| t.identity == id)
        .and_then(|t| match t.transfer {
            Some(TransferState::Offered(direction)) => Some(direction),
            _ => None,
        });
    match offered {
        Some(direction) => {
            if !ui
                .ctx()
                .data_mut(|d| d.get_temp::<bool>(asked).unwrap_or(false))
            {
                ui.ctx().data_mut(|d| d.insert_temp(asked, true));
                match crate::transfer_ui::ask(direction, &settings.download_dir) {
                    Some(request) => {
                        if let Request::Download(directory) = &request {
                            settings.download_dir = directory.to_string_lossy().into();
                        }
                        workspace.answer_transfer(id, request);
                    }
                    None => workspace.cancel_transfer(id),
                }
            }
        }
        None => ui.ctx().data_mut(|d| d.remove::<bool>(asked)),
    }
    let any_prompt = workspace.tabs.iter().any(|t| t.pending.is_some());
    let form_open = workspace.form_open;
    let Some(tab) = workspace.tabs.iter_mut().find(|t| t.identity == id) else {
        return;
    };
    // Keystrokes during a transfer would corrupt the protocol stream.
    let enabled = state == State::Ready && !any_prompt && tab.transfer.is_none();
    let output = crate::terminal_view::view(
        ui,
        &mut tab.terminal,
        format!("ssh-{}-{}", id.session.value(), id.generation),
        enabled,
    );
    // The terminal has the keyboard whenever nothing else asked for it, so typing
    // works right after logging in without a click.
    if enabled && !form_open && ui.memory(|memory| memory.focused().is_none()) {
        ui.memory_mut(|memory| memory.request_focus(output.widget));
    }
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
    // One write per frame: keys pressed together travel in a single packet.
    let input = output.input.concat();
    if !input.is_empty() {
        workspace.send_selected(input);
    }
}

/// Bottom status line of the SSH tab: endpoint, state, size, traffic and errors.
pub fn status(workspace: &mut Workspace, ui: &mut Ui) {
    let mut cancel = None;
    ui.horizontal_wrapped(|ui| {
        let selected = workspace.selected.and_then(|id| {
            let session = workspace.manager.get(id.session)?;
            Some((id, session.state, session.received, session.sent))
        });
        match selected {
            Some((id, state, received, sent)) => {
                if let Some(tab) = workspace.tabs.iter_mut().find(|t| t.identity == id) {
                    let (rows, columns) = tab.terminal.screen().size();
                    ui.label(format!(
                        "{}@{}:{} · {state:?} · {}×{} · 接收 {}  發送 {}",
                        tab.profile.user,
                        tab.profile.host,
                        tab.profile.port,
                        columns,
                        rows,
                        human(received),
                        human(sent)
                    ));
                    if let Some(transfer) = &tab.transfer {
                        ui.separator();
                        if crate::transfer_ui::status(ui, transfer) {
                            cancel = Some(id);
                        }
                    } else if let Some(notice) = &tab.notice {
                        ui.separator();
                        ui.label(notice);
                    }
                    if let Some(error) = tab.error.clone() {
                        ui.colored_label(Color32::LIGHT_RED, error);
                        if ui.small_button("×").on_hover_text("關閉提示").clicked() {
                            tab.error = None;
                        }
                    }
                }
            }
            None => {
                ui.label("尚未建立 SSH 連線");
            }
        }
        if let Some(error) = workspace.error.clone() {
            ui.colored_label(Color32::LIGHT_RED, error);
            if ui.small_button("×").on_hover_text("關閉提示").clicked() {
                workspace.error = None;
            }
        }
    });
    if let Some(id) = cancel {
        workspace.cancel_transfer(id);
    }
}

pub fn raw(app: &mut App, ui: &mut Ui) {
    ui.checkbox(&mut app.workspace.raw_terminal_enabled, "互動終端")
        .on_hover_text("回覆終端查詢。此頁輸入直接送往目前串口／TCP，略過 HEX、CRC 與附加 CRLF。");
    let enabled = app.connected
        && !app.workspace.tabs.iter().any(|t| t.pending.is_some())
        && !app.busy
        && !app.file_sending
        && app.transfer.is_none()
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

/// Answers an rz/sz offer on the serial/TCP connection once, through the native dialog.
pub fn raw_offer(app: &mut App, ctx: &egui::Context) {
    let asked = egui::Id::unique("raw-transfer-asked");
    let Some(TransferState::Offered(direction)) = app.transfer else {
        ctx.data_mut(|d| d.remove::<bool>(asked));
        return;
    };
    if ctx.data_mut(|d| d.get_temp::<bool>(asked).unwrap_or(false)) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(asked, true));
    match crate::transfer_ui::ask(direction, &app.settings.download_dir) {
        Some(request) => {
            if let Request::Download(directory) = &request {
                app.settings.download_dir = directory.to_string_lossy().into();
            }
            app.answer_transfer(request);
        }
        None => app.cancel_transfer(),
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
                        // A single-line field gives up focus on the frame Enter is pressed,
                        // so "has focus and Enter" never holds; "lost focus by Enter" does.
                        let entered =
                            response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("登入").clicked() || entered {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_tab_title_prefers_custom_name() {
        let profile = |name: &str| Profile {
            name: name.into(),
            user: "root".into(),
            host: "h".into(),
            ..Default::default()
        };
        assert_eq!(tab_title(&profile("SSH")), "root@h");
        assert_eq!(tab_title(&profile("  ")), "root@h");
        assert_eq!(tab_title(&profile("build")), "build");
    }
    #[test]
    fn ssh_state_color_table() {
        let green = Color32::from_rgb(53, 208, 127);
        let red = Color32::from_rgb(241, 76, 76);
        let gray = Color32::from_rgb(154, 154, 154);
        let yellow = Color32::from_rgb(229, 192, 80);
        for (state, expected) in [
            (State::Disconnected, gray),
            (State::Connecting, yellow),
            (State::Listening, yellow),
            (State::AwaitingHostTrust, yellow),
            (State::Authenticating, yellow),
            (State::OpeningPty, yellow),
            (State::Ready, green),
            (State::Closing, yellow),
            (State::Closed, gray),
            (State::Failed, red),
        ] {
            assert_eq!(state_color(state), expected, "{state:?}");
        }
    }
}
