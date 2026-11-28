use iced::futures::{SinkExt, channel::mpsc};
use iced::widget::{button, container, pick_list, row, text, text_input, tooltip};
use iced::{Border, Element, Length, Task, Theme};
use iced_phosphor::{fill, regular};
use shelf_session::{ClientMessage, ExecutionState, Role, ServerMessage, Terminal};
use std::{path::PathBuf, time::Duration};
use tokio::sync::mpsc as tokio_mpsc;

use super::{TerminalCreationMessage, TerminalPanel, TerminalPanelMessage, TerminalPending};
use crate::app::dashboard::DashboardMessage;
use crate::components::status_bar::{StatusMessage, StatusType};
use crate::data::settings::{ShellKind, TerminalKind, TextSize};
use crate::services::session::open_terminal;
use crate::utils::font_size::font_size;

impl TerminalPanel {
    pub fn new(directory: Result<PathBuf, String>) -> (Self, Task<TerminalPanelMessage>) {
        let (requests, receiver) = tokio_mpsc::channel(32);
        let task = match directory.clone() {
            Ok(path) => Task::run(
                iced::stream::channel(32, async move |output| {
                    connection_worker(path, receiver, output).await;
                }),
                |message| message,
            ),
            Err(error) => Task::done(TerminalPanelMessage::Disconnected(error)),
        };

        (
            Self {
                directory: directory.ok(),
                new_name: None,
                opening: false,
                terminals: Vec::new(),
                selected: None,
                connected: false,
                pending: None,
                error: None,
                requests,
            },
            task,
        )
    }

    pub fn view(
        &self,
        text_size: &TextSize,
        shell: &ShellKind,
        terminal: &TerminalKind,
    ) -> Element<'_, DashboardMessage> {
        let font_scale = font_size(15.0, text_size);
        let terminal_state = self.terminal_state();

        let sessions: Element<'_, TerminalPanelMessage> = row![
            text("Terminal:").size(font_scale),
            pick_list(
                self.terminals.as_slice(),
                self.selected(),
                TerminalPanelMessage::Selected
            )
            .placeholder("No sessions available")
            .text_size(font_scale)
            .width(Length::Fill),
            tooltip(
                // Icon
                match terminal_state {
                    ExecutionState::Idle =>
                        container(fill::circle().size(font_scale).style(text::success)),
                    ExecutionState::Running => container(
                        button(fill::pause().size(font_scale))
                            .on_press_maybe(self.can_stop().then_some(TerminalPanelMessage::Stop))
                            .padding(0)
                            .style(|theme, _| button::Style {
                                text_color: theme.palette().danger,
                                ..Default::default()
                            })
                    ),
                    ExecutionState::Disconnected => container(
                        regular::plugs()
                            .size(font_scale)
                            .style(|theme: &iced::Theme| text::Style {
                                color: Some(theme.palette().primary)
                            }),
                    ),
                    _ => container(regular::spinner_gap().size(font_scale).style(text::danger)),
                }
                .padding([2, 8]),
                // Hint
                text(match terminal_state {
                    ExecutionState::Idle => "Idle — terminal available",
                    ExecutionState::Running => "Terminate current command (not suspend/resume)",
                    ExecutionState::Starting => "Starting — waiting for acknowledgement or the CLI",
                    ExecutionState::Stopping => "Stopping — waiting for completion",
                    ExecutionState::Disconnected =>
                        self.error.as_deref().unwrap_or("No terminals connected"),
                    _ => "Waiting for the manager to report Idle",
                })
                .size(font_scale),
                tooltip::Position::Top
            ), // TODO: Need modification
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center)
        .into();

        let controls: Element<'_, TerminalCreationMessage> = match &self.new_name {
            None => button(regular::plus().size(font_scale))
                .on_press_maybe(self.connected.then_some(TerminalCreationMessage::Begin))
                .padding(3)
                .style(|theme, _| button::Style {
                    background: None,
                    text_color: theme.palette().primary,
                    ..Default::default()
                })
                .into(),
            Some(name) => {
                let submit = (self.connected && !self.opening && valid_name(name))
                    .then(|| TerminalCreationMessage::Open(shell.clone(), terminal.clone()));

                row![
                    text_input("Terminal name", name)
                        .id("new-terminal-name")
                        .on_input_maybe(
                            (!self.opening).then_some(TerminalCreationMessage::NameChanged)
                        )
                        .on_submit_maybe(submit.clone())
                        .size(font_scale)
                        .width(145),
                    button(regular::x().size(font_scale))
                        .padding(3)
                        .on_press_maybe((!self.opening).then_some(TerminalCreationMessage::Cancel))
                        .style(|theme, _| button::Style {
                            background: None,
                            text_color: theme.palette().primary,
                            ..Default::default()
                        }),
                    button(regular::arrow_elbow_down_left().size(font_scale))
                        .padding(3)
                        .on_press_maybe(submit)
                        .style(|theme, _| button::Style {
                            background: None,
                            text_color: theme.palette().primary,
                            ..Default::default()
                        }),
                ]
                .spacing(4)
                .align_y(iced::Alignment::Center)
                .into()
            }
        };

        container(
            row![
                sessions.map(DashboardMessage::Terminal),
                controls.map(DashboardMessage::TerminalCreation)
            ]
            .width(Length::Fill)
            .spacing(10)
            .padding(10)
            .align_y(iced::Alignment::Center),
        )
        .style(|theme: &Theme| container::Style {
            border: Border {
                color: theme.palette().primary,
                width: 0.5,
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
    }

    fn selected(&self) -> Option<&Terminal> {
        self.terminals
            .iter()
            .find(|terminal| Some(terminal.id) == self.selected)
    }

    pub fn update_creation(&mut self, message: TerminalCreationMessage) -> Task<DashboardMessage> {
        match message {
            TerminalCreationMessage::Begin if self.connected && self.new_name.is_none() => {
                self.new_name = Some(String::new());
                return iced::widget::operation::focus("new-terminal-name");
            }
            TerminalCreationMessage::NameChanged(value)
                if !self.opening && self.new_name.is_some() =>
            {
                self.new_name = Some(value);
            }
            TerminalCreationMessage::Cancel if !self.opening => self.new_name = None,
            TerminalCreationMessage::Open(shell, terminal) if self.connected && !self.opening => {
                if let (Some(directory), Some(name)) = (&self.directory, &self.new_name)
                    && valid_name(name)
                {
                    self.opening = true;
                    return Task::perform(
                        open_terminal(directory.clone(), name.trim().to_owned(), shell, terminal),
                        |result| {
                            DashboardMessage::TerminalCreation(TerminalCreationMessage::Opened(
                                result,
                            ))
                        },
                    );
                }
            }
            TerminalCreationMessage::Opened(result) if self.opening => {
                self.opening = false;
                match result {
                    Ok(()) => self.new_name = None,
                    Err(error) => {
                        return Task::done(DashboardMessage::SetStatusMessage(StatusMessage::new(
                            Some(error),
                            StatusType::Error,
                        )));
                    }
                }
            }
            _ => (),
        }
        Task::none()
    }

    pub fn can_run(&self) -> bool {
        self.connected
            && self.pending.is_none()
            && self.selected().is_some_and(|terminal| {
                terminal.connected && terminal.state == ExecutionState::Idle
            })
    }

    pub fn execute(&mut self, command: String, item_id: i32) -> Result<(), String> {
        if !self.connected {
            return Err("This window's session manager is disconnected.".into());
        }
        let terminal = self
            .selected()
            .ok_or("No terminal selected. Use + to open one.")?;
        if !terminal.connected {
            return Err("Selected terminal disconnected.".into());
        }
        if !self.can_run() {
            return Err(
                "Selected terminal is busy or a request is awaiting acknowledgement.".into(),
            );
        }
        shelf_session::validate_command(&command).map_err(str::to_owned)?;
        let terminal_id = terminal.id;
        self.send(
            ClientMessage::Execute {
                terminal_id,
                command,
            },
            TerminalPending::Execute {
                terminal_id,
                item_id,
            },
        )
    }

    fn send(&mut self, message: ClientMessage, pending: TerminalPending) -> Result<(), String> {
        self.requests
            .try_send(message)
            .map_err(|_| "Session connection unavailable; wait for reconnection.".to_string())?;
        self.pending = Some(pending);
        self.error = None;
        Ok(())
    }

    fn terminal_state(&self) -> ExecutionState {
        if !self.connected {
            return ExecutionState::Disconnected;
        }
        match &self.pending {
            Some(TerminalPending::Execute { terminal_id, .. })
                if Some(*terminal_id) == self.selected =>
            {
                return ExecutionState::Starting;
            }
            Some(TerminalPending::Stop { terminal_id, .. })
                if Some(*terminal_id) == self.selected =>
            {
                return ExecutionState::Stopping;
            }
            _ => (),
        }
        self.selected()
            .filter(|terminal| terminal.connected)
            .map(|terminal| terminal.state)
            .unwrap_or(ExecutionState::Disconnected)
    }

    fn can_stop(&self) -> bool {
        self.pending.is_none()
            && self.terminal_state() == ExecutionState::Running
            && self
                .selected()
                .is_some_and(|terminal| terminal.execution_id.is_some())
    }

    fn report_error(&mut self, error: String) -> Option<DashboardMessage> {
        self.error = Some(error.clone());
        Some(DashboardMessage::SetStatusMessage(StatusMessage::new(
            Some(error),
            StatusType::Error,
        )))
    }

    pub fn update(&mut self, message: TerminalPanelMessage) -> Option<DashboardMessage> {
        match message {
            TerminalPanelMessage::Selected(terminal) => {
                if self
                    .terminals
                    .iter()
                    .any(|item| item.id == terminal.id && item.connected)
                {
                    self.selected = Some(terminal.id);
                }
            }
            TerminalPanelMessage::Stop => {
                if !self.can_stop() {
                    return self.report_error(
                        "No running command is available to stop, or a request is already pending."
                            .into(),
                    );
                }
                let terminal = self.selected().unwrap();
                let terminal_id = terminal.id;
                let execution_id = terminal.execution_id.unwrap();
                if let Err(error) = self.send(
                    ClientMessage::Stop {
                        terminal_id,
                        execution_id,
                    },
                    TerminalPending::Stop {
                        terminal_id,
                        execution_id,
                    },
                ) {
                    return self.report_error(error);
                }
            }
            TerminalPanelMessage::Connected => {
                self.connected = true;
                self.error = None;
            }
            TerminalPanelMessage::Disconnected(reason) => {
                let error = format!("Session manager unavailable: {reason}");
                self.connected = false;
                self.terminals.clear();
                self.selected = None;
                if let Some(TerminalPending::Execute { item_id, .. }) = self.pending.take() {
                    self.error = Some(error.clone());
                    return Some(DashboardMessage::RunItemDone(item_id, Err(error)));
                }
                if self.error.as_ref() != Some(&error) {
                    return self.report_error(error);
                }
            }
            TerminalPanelMessage::Received(ServerMessage::Snapshot { terminals }) => {
                let lost = self
                    .selected()
                    .filter(|old| {
                        !terminals
                            .iter()
                            .any(|item| item.id == old.id && item.connected)
                    })
                    .map(|terminal| {
                        format!(
                            "Terminal {} disconnected{}.",
                            terminal.name,
                            if terminal.state.is_busy() {
                                " during execution; outcome unknown"
                            } else {
                                ""
                            }
                        )
                    });
                self.terminals = terminals
                    .into_iter()
                    .filter(|terminal| {
                        terminal.connected && terminal.state != ExecutionState::Disconnected
                    })
                    .collect();
                if !self
                    .terminals
                    .iter()
                    .any(|terminal| Some(terminal.id) == self.selected)
                {
                    self.selected = self.terminals.first().map(|terminal| terminal.id);
                }
                // Snapshots never acknowledge our request: another client may have reserved the terminal.
                if let Some(error) = lost {
                    return self.report_error(error);
                }
            }
            TerminalPanelMessage::Received(ServerMessage::ExecutionAccepted {
                terminal_id,
                execution_id,
            }) => {
                if matches!(self.pending, Some(TerminalPending::Execute { terminal_id: id, .. }) if id == terminal_id)
                {
                    if let Some(TerminalPending::Execute { item_id, .. }) = self.pending.take() {
                        if let Some(terminal) = self
                            .terminals
                            .iter_mut()
                            .find(|terminal| terminal.id == terminal_id)
                        {
                            terminal.state = ExecutionState::Starting;
                            terminal.execution_id = Some(execution_id);
                        }
                        return Some(DashboardMessage::RunItemDone(item_id, Ok(())));
                    }
                }
            }
            TerminalPanelMessage::Received(ServerMessage::StopAccepted {
                terminal_id,
                execution_id,
            }) => {
                if matches!(self.pending, Some(TerminalPending::Stop { terminal_id: id, execution_id: eid }) if id == terminal_id && eid == execution_id)
                {
                    self.pending = None;
                    if let Some(terminal) = self.terminals.iter_mut().find(|terminal| {
                        terminal.id == terminal_id && terminal.execution_id == Some(execution_id)
                    }) {
                        terminal.state = ExecutionState::Stopping;
                    }
                }
            }
            TerminalPanelMessage::Received(ServerMessage::Error { message }) => {
                if let Some(TerminalPending::Execute { item_id, .. }) = self.pending.take() {
                    self.error = Some(message.clone());
                    return Some(DashboardMessage::RunItemDone(item_id, Err(message)));
                }
                return self.report_error(message);
            }
            _ => (),
        }
        None
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim().len() <= shelf_session::MAX_NAME
        && !name.chars().any(char::is_control)
}

// One long-lived iced Task; main.rs needs no subscription or extra runtime.
async fn connection_worker(
    directory: PathBuf,
    mut requests: tokio_mpsc::Receiver<ClientMessage>,
    mut output: mpsc::Sender<TerminalPanelMessage>,
) {
    // The child publishes its endpoint after binding its listener.
    for _ in 0..40 {
        if directory.join("endpoint.json").exists() || requests.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    loop {
        // Never replay queued commands after losing the connection.
        while requests.try_recv().is_ok() {}
        if requests.is_closed() {
            return;
        }
        let result = async {
            let endpoint = shelf_session::discovery::load_from(&directory)
                .map_err(|_| "Could not read this window's private session endpoint".to_string())?;
            let stream = shelf_session::connect(&endpoint, Role::Gui)
                .await
                .map_err(|error| error.to_string())?;
            output
                .send(TerminalPanelMessage::Connected)
                .await
                .map_err(|error| error.to_string())?;
            session(stream, &mut requests, &mut output).await
        }
        .await;
        let error = result.err().unwrap_or_else(|| "Connection closed".into());
        if output
            .send(TerminalPanelMessage::Disconnected(error))
            .await
            .is_err()
        {
            return;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn session(
    stream: tokio::net::TcpStream,
    requests: &mut tokio_mpsc::Receiver<ClientMessage>,
    output: &mut mpsc::Sender<TerminalPanelMessage>,
) -> Result<(), String> {
    let (mut reader, mut writer) = stream.into_split();
    let read = async {
        loop {
            let message = match shelf_session::read_frame::<_, ServerMessage>(&mut reader).await {
                Ok(message) => message,
                Err(error) => return Err(error.to_string()),
            };
            if output
                .send(TerminalPanelMessage::Received(message))
                .await
                .is_err()
            {
                return Err("GUI closed".into());
            }
        }
    };
    let write = async {
        while let Some(message) = requests.recv().await {
            tokio::time::timeout(
                Duration::from_secs(3),
                shelf_session::write_frame(&mut writer, &message),
            )
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        }
        Ok(())
    };
    // Each loop owns its frame read/write until completion; no partial reads are cancelled by commands.
    tokio::select! { result = read => result, result = write => result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;
    use shelf_session::{ClientId, ExecutionId};

    fn terminal(name: &str) -> Terminal {
        Terminal {
            id: ClientId::new(),
            name: name.into(),
            shell: "bash".into(),
            connected: true,
            state: ExecutionState::Idle,
            execution_id: None,
            last_result: None,
        }
    }

    fn panel(terminals: Vec<Terminal>) -> (TerminalPanel, tokio_mpsc::Receiver<ClientMessage>) {
        let (requests, receiver) = tokio_mpsc::channel(32);
        (
            TerminalPanel {
                directory: None,
                new_name: None,
                opening: false,
                selected: terminals.first().map(|terminal| terminal.id),
                terminals,
                connected: true,
                pending: None,
                error: None,
                requests,
            },
            receiver,
        )
    }

    fn snapshot(panel: &mut TerminalPanel, terminals: Vec<Terminal>) {
        panel.update(TerminalPanelMessage::Received(ServerMessage::Snapshot {
            terminals,
        }));
    }

    #[test]
    fn terminal_creation_can_cancel_retry_and_submit_only_once() {
        let (mut panel, _requests) = panel(Vec::new());
        panel.directory = Some(PathBuf::from("test-instance"));
        let submit = || TerminalCreationMessage::Open(ShellKind::Bash, TerminalKind::Gnome);
        let _ = panel.update_creation(TerminalCreationMessage::Begin);
        let _ = panel.update_creation(submit());
        assert!(!panel.opening);
        let _ = panel.update_creation(TerminalCreationMessage::Cancel);
        assert!(panel.new_name.is_none());
        let _ = panel.update_creation(TerminalCreationMessage::Begin);
        let _ = panel.update_creation(TerminalCreationMessage::NameChanged("Dev terminal".into()));
        let _ = panel.update_creation(submit());
        assert!(panel.opening);
        let _ = panel.update_creation(TerminalCreationMessage::Cancel);
        assert!(panel.new_name.is_some());
        let _ = panel.update_creation(TerminalCreationMessage::Opened(Err("launch failed".into())));
        assert_eq!(panel.new_name.as_deref(), Some("Dev terminal"));
        let _ = panel.update_creation(submit());
        let _ = panel.update_creation(TerminalCreationMessage::Opened(Ok(())));
        assert!(panel.new_name.is_none());
        assert!(!panel.opening);
    }

    #[test]
    fn acceptance_tracks_the_submitted_item_across_selection_changes() {
        let a = terminal("A");
        let b = terminal("B");
        let (mut panel, mut requests) = panel(vec![a.clone(), b.clone()]);
        assert!(panel.can_run());
        panel.execute("echo saved".into(), 42).unwrap();
        assert!(
            matches!(requests.try_recv().unwrap(), ClientMessage::Execute { terminal_id, command } if terminal_id == a.id && command == "echo saved")
        );
        assert!(!panel.can_run());
        assert!(panel.execute("echo duplicate".into(), 43).is_err());
        snapshot(&mut panel, vec![a.clone(), b.clone()]);
        assert!(
            !panel.can_run(),
            "an old Idle snapshot cannot clear a pending request"
        );
        panel.update(TerminalPanelMessage::Selected(b.clone()));
        assert!(
            panel
                .update(TerminalPanelMessage::Received(
                    ServerMessage::ExecutionAccepted {
                        terminal_id: b.id,
                        execution_id: ExecutionId::new(),
                    }
                ))
                .is_none(),
            "an acknowledgement for a different terminal cannot record usage"
        );
        let execution_id = ExecutionId::new();
        assert!(matches!(
            panel.update(TerminalPanelMessage::Received(
                ServerMessage::ExecutionAccepted {
                    terminal_id: a.id,
                    execution_id,
                }
            )),
            Some(DashboardMessage::RunItemDone(42, Ok(())))
        ));
        assert!(panel.can_run(), "B remains independently available");
        panel.update(TerminalPanelMessage::Selected(a.clone()));
        assert!(
            !panel.can_run(),
            "acceptance confirms A is reserved even before its snapshot"
        );
        assert!(
            panel
                .update(TerminalPanelMessage::Received(
                    ServerMessage::ExecutionAccepted {
                        terminal_id: a.id,
                        execution_id,
                    }
                ))
                .is_none(),
            "a repeated acknowledgement cannot record usage twice"
        );
        let mut finished = a.clone();
        finished.state = ExecutionState::Finished;
        snapshot(&mut panel, vec![finished, b.clone()]);
        assert!(!panel.can_run());
        snapshot(&mut panel, vec![a, b]);
        assert!(
            panel.can_run(),
            "only the manager's Idle state makes A free"
        );
    }

    #[test]
    fn rejection_and_disconnect_do_not_record_usage() {
        let a = terminal("A");
        let b = terminal("B");
        let (mut panel, _requests) = panel(vec![a.clone(), b.clone()]);
        panel.execute("sleep 30".into(), 1).unwrap();
        let mut busy = a.clone();
        busy.state = ExecutionState::Running;
        busy.execution_id = Some(ExecutionId::new());
        assert!(
            panel
                .update(TerminalPanelMessage::Received(ServerMessage::Snapshot {
                    terminals: vec![busy.clone(), b.clone()]
                }))
                .is_none()
        );
        assert!(matches!(
            panel.update(TerminalPanelMessage::Received(ServerMessage::Error {
                message: "Terminal is busy".into()
            })),
            Some(DashboardMessage::RunItemDone(1, Err(_)))
        ));
        assert!(!panel.can_run());
        assert!(panel.can_stop());
        assert_eq!(panel.terminals.len(), 2, "busy terminals stay selectable");
        busy.connected = false;
        snapshot(&mut panel, vec![busy, b.clone()]);
        assert_eq!(panel.selected, Some(b.id));
        assert_eq!(panel.terminals.len(), 1);
        panel.execute("echo B".into(), 2).unwrap();
        assert!(matches!(
            panel.update(TerminalPanelMessage::Disconnected("socket closed".into())),
            Some(DashboardMessage::RunItemDone(2, Err(_)))
        ));
        assert!(panel.terminals.is_empty());
        assert!(panel.selected.is_none());
        assert!(!panel.can_run());
        assert!(!panel.can_stop());
        panel.update(TerminalPanelMessage::Connected);
        snapshot(&mut panel, vec![a]);
        assert!(panel.can_run());
        snapshot(&mut panel, vec![]);
        assert!(!panel.can_run());
        assert!(panel.selected.is_none());
    }

    #[test]
    fn stop_waits_for_its_reply_and_never_confuses_it_with_a_new_run() {
        let mut a = terminal("A");
        a.state = ExecutionState::Running;
        let execution_id = ExecutionId::new();
        a.execution_id = Some(execution_id);
        let (mut panel, mut requests) = panel(vec![a.clone()]);
        panel.update(TerminalPanelMessage::Stop);
        assert!(
            matches!(requests.try_recv().unwrap(), ClientMessage::Stop { terminal_id, execution_id: id } if terminal_id == a.id && id == execution_id)
        );
        assert_eq!(panel.terminal_state(), ExecutionState::Stopping);
        assert!(!panel.can_stop());
        panel.update(TerminalPanelMessage::Stop);
        assert!(
            requests.try_recv().is_err(),
            "duplicate Stop must not be sent"
        );
        a.state = ExecutionState::Idle;
        a.execution_id = None;
        snapshot(&mut panel, vec![a.clone()]);
        assert!(
            !panel.can_run(),
            "wait for the old Stop reply before allowing a new request"
        );
        assert!(matches!(
            panel.update(TerminalPanelMessage::Received(ServerMessage::Error {
                message: "Execution is no longer active".into()
            })),
            Some(DashboardMessage::SetStatusMessage(_))
        ));
        assert!(panel.can_run());
        a.state = ExecutionState::Running;
        a.execution_id = Some(execution_id);
        snapshot(&mut panel, vec![a.clone()]);
        panel.update(TerminalPanelMessage::Stop);
        panel.update(TerminalPanelMessage::Received(
            ServerMessage::StopAccepted {
                terminal_id: a.id,
                execution_id,
            },
        ));
        assert_eq!(panel.terminal_state(), ExecutionState::Stopping);
        assert!(!panel.can_run());
        a.state = ExecutionState::Idle;
        a.execution_id = None;
        snapshot(&mut panel, vec![a]);
        assert!(panel.can_run());
    }

    #[tokio::test]
    async fn dashboard_runs_saved_content_in_the_selected_terminal() {
        use crate::app::dashboard::{Dashboard, ItemInfo, ItemType};
        let a = terminal("A");
        let (terminal, mut requests) = panel(vec![a.clone()]);
        let pool = std::sync::Arc::new(sqlx::SqlitePool::connect_lazy("sqlite::memory:").unwrap());
        let (mut dashboard, _) = Dashboard::new(pool, Err("test panel".into()));
        dashboard.terminal_panel = terminal;
        let mut screen = Default::default();
        let mut theme = Default::default();
        dashboard.item_list.push(ItemInfo {
            id: 42,
            item_type: ItemType::Command,
            name: None,
            content: "cargo --version".into(),
            description: String::new(),
            is_favourite: false,
            last_used_at: None,
            tags: Vec::new(),
            hovered: false,
            highlighted: false,
            copied: false,
            description_open: false,
        });
        let _ = dashboard.update(DashboardMessage::RunItem(42), &mut screen, &mut theme);
        assert!(
            matches!(requests.try_recv().unwrap(), ClientMessage::Execute { terminal_id, command } if terminal_id == a.id && command == "cargo --version")
        );
        assert!(dashboard.item_list[0].last_used_at.is_none());
        let _ = dashboard.update(DashboardMessage::RunItem(42), &mut screen, &mut theme);
        assert!(
            requests.try_recv().is_err(),
            "Dashboard revalidates a duplicate Run"
        );
    }

    #[tokio::test]
    async fn iced_stream_receives_real_manager_events_and_routes_run_stop() {
        use shelf_session::{Outcome, connect, read_frame, write_frame};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = shelf_session::discovery::Endpoint {
            address: listener.local_addr().unwrap(),
            token: "test-token".into(),
        };
        let token = endpoint.token.clone();
        let server = tokio::spawn(async move {
            shelf_session::server::serve(listener, token).await.unwrap();
        });
        let id = ClientId::new();
        let mut cli = connect(
            &endpoint,
            Role::Terminal {
                id,
                name: "Development".into(),
                shell: "bash".into(),
            },
        )
        .await
        .unwrap();
        let stream = connect(&endpoint, Role::Gui).await.unwrap();
        let (mut panel, mut requests) = panel(Vec::new());
        let mut events = Box::pin(iced::stream::channel(32, async move |mut output| {
            let _ = session(stream, &mut requests, &mut output).await;
        }));
        let next = tokio::time::timeout(Duration::from_secs(3), events.next())
            .await
            .unwrap()
            .unwrap();
        panel.update(next);
        assert_eq!(panel.selected, Some(id));
        assert!(panel.can_run());
        panel.execute("cargo --version".into(), 42).unwrap();
        let next = tokio::time::timeout(Duration::from_secs(3), events.next())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            panel.update(next),
            Some(DashboardMessage::RunItemDone(42, Ok(())))
        ));
        let execution_id = match read_frame(&mut cli).await.unwrap() {
            ServerMessage::Execute {
                execution_id,
                command,
            } => {
                assert_eq!(command, "cargo --version");
                execution_id
            }
            event => panic!("Unexpected CLI event: {event:?}"),
        };
        write_frame(&mut cli, &ClientMessage::Started { execution_id })
            .await
            .unwrap();
        while panel.terminal_state() != ExecutionState::Running {
            panel.update(
                tokio::time::timeout(Duration::from_secs(3), events.next())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        assert!(!panel.can_run());
        panel.update(TerminalPanelMessage::Stop);
        while panel.pending.is_some() {
            panel.update(
                tokio::time::timeout(Duration::from_secs(3), events.next())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        assert_eq!(panel.terminal_state(), ExecutionState::Stopping);
        assert!(
            matches!(read_frame(&mut cli).await.unwrap(), ServerMessage::Stop { execution_id: eid } if eid == execution_id)
        );
        write_frame(
            &mut cli,
            &ClientMessage::Finished {
                outcome: Outcome {
                    execution_id,
                    exit_code: Some(1),
                    error: None,
                },
            },
        )
        .await
        .unwrap();
        while !panel.can_run() {
            panel.update(
                tokio::time::timeout(Duration::from_secs(3), events.next())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        drop(cli);
        while panel.selected.is_some() {
            panel.update(
                tokio::time::timeout(Duration::from_secs(3), events.next())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        assert!(panel.terminals.is_empty());
        assert!(!panel.can_run());
        server.abort();
    }
}
