mod app;
mod dashboard;
mod home;
mod settings;

use sqlx::{Pool, Sqlite};
use std::sync::Arc;

use super::data::settings::{AppScreen, AppTheme, ShellKind, TerminalKind, TextSize};
use crate::services::session::SessionManager;
use dashboard::{Dashboard, DashboardMessage};
use home::{Home, HomeMessage};
use settings::{Settings, SettingsMessage};

#[derive(Debug)]
pub struct App<'a: 'static> {
    title: &'a str,
    theme: AppTheme,
    screen: AppScreen,
    text_size: TextSize,
    default_screen: AppScreen,
    shell: ShellKind,
    terminal: TerminalKind,
    session_manager: Result<SessionManager, String>,

    home: Option<Home>,
    dashboard: Option<Dashboard>,
    settings: Option<Settings>,

    // Set when startup (database init) fails, shown instead of an endless loading screen
    init_error: Option<String>,
}

#[derive(Debug)]
pub enum AppMessage {
    PoolLoaded(Result<Arc<Pool<Sqlite>>, String>),
    LoadApp(Arc<Pool<Sqlite>>),

    HomeMessage(HomeMessage),
    DashboardMessage(DashboardMessage),
    SettingsMessage(SettingsMessage),
}
