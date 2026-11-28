use iced::widget::{center_x, column, container, scrollable};
use iced::{Border, Element, Length, Task, Theme};

use super::{Settings, SettingsMessage};
use crate::components::status_bar::{StatusMessage, StatusType, status_bar_view};
use crate::constants::APP_VERSION;
use crate::data::ensure_data_dir;
use crate::data::settings::{
    AppScreen, AppTheme, ShellKind, TerminalKind, TextSize, load_settings, save_setting,
};
use crate::utils::logger::log_error;

impl Settings {
    pub fn new() -> (Self, Task<SettingsMessage>) {
        (
            Self {
                data_dir: String::new(),
                version: String::new(),
                status_message: StatusMessage::default(),
            },
            Task::done(SettingsMessage::LoadSettings),
        )
    }

    pub fn view(
        &self,
        theme: &AppTheme,
        default_screen: &AppScreen,
        text_size: &TextSize,
        shell: &ShellKind,
        terminal: &TerminalKind,
    ) -> Element<'_, SettingsMessage> {
        container(column![
            // Navigator
            self.navigator_view(text_size),
            // Setting list
            container(center_x(scrollable(self.setting_list_view(
                theme,
                default_screen,
                text_size,
                shell,
                terminal
            ))))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|theme: &Theme| container::Style {
                border: Border {
                    color: theme.palette().primary,
                    width: 0.5,
                    ..Default::default()
                },
                ..Default::default()
            }),
            // Status bar
            status_bar_view(
                &self.status_message,
                SettingsMessage::SetStatusMessage(StatusMessage::default()),
                text_size,
            ),
        ])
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

    pub fn update(
        &mut self,
        message: SettingsMessage,
        screen: &mut AppScreen,
        theme: &mut AppTheme,
        default_screen: &mut AppScreen,
        text_size: &mut TextSize,
        shell: &mut ShellKind,
        terminal: &mut TerminalKind,
    ) -> Task<SettingsMessage> {
        let result = match message {
            SettingsMessage::LoadSettings => {
                match load_settings() {
                    Ok(settings) => {
                        *theme = settings.theme;
                        *screen = settings.screen.clone();
                        *default_screen = settings.screen;
                        *text_size = settings.text_size;
                        *shell = settings.shell;
                        *terminal = settings.terminal;
                        self.data_dir = match ensure_data_dir() {
                            Ok(path) => path.to_string_lossy().into_owned(),
                            Err(e) => {
                                log_error(&e);
                                String::new()
                            }
                        };
                        self.version = format!("Version {}", APP_VERSION);
                    }
                    Err(e) => log_error(&e),
                }
                return Task::none();
            }
            SettingsMessage::SetScreen(scrn) => {
                *screen = scrn;
                return Task::none();
            }
            SettingsMessage::OpenDataDir => {
                let handle = std::process::Command::new("xdg-open") // ISSUE: Implement executor
                    .arg(&self.data_dir)
                    .spawn();

                return match handle {
                    Ok(_) => Task::none(),
                    Err(e) => {
                        log_error(&e.to_string());
                        Task::done(SettingsMessage::SetStatusMessage(StatusMessage::new(
                            Some(e.to_string()),
                            StatusType::Error,
                        )))
                    }
                };
            }
            SettingsMessage::SetStatusMessage(m) => {
                self.status_message = m;
                return Task::none();
            }
            SettingsMessage::SetThemeSetting(value) => save_setting(theme, value, |s| &mut s.theme),
            SettingsMessage::SetScreenSetting(value) => {
                save_setting(default_screen, value, |s| &mut s.screen)
            }
            SettingsMessage::SetTextSize(value) => {
                save_setting(text_size, value, |s| &mut s.text_size)
            }
            SettingsMessage::SetShell(value) => save_setting(shell, value, |s| &mut s.shell),
            SettingsMessage::SetTerminal(value) => {
                save_setting(terminal, value, |s| &mut s.terminal)
            }
        };
        if let Err(error) = result {
            log_error(&error);
            self.status_message = StatusMessage::new(Some(error), StatusType::Error);
        }
        Task::none()
    }
}
