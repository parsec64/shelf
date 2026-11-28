// This module is an special UI component which handles the interfacing between shelf-cli
// This has it's own local state eventhough this belongs to dashboard

mod terminal_panel;

use crate::data::settings::{ShellKind, TerminalKind};
use shelf_session::{ClientId, ClientMessage, ExecutionId, ServerMessage, Terminal};
use std::path::PathBuf;
use tokio::sync::mpsc as tokio_mpsc;

#[derive(Debug)]
pub struct TerminalPanel {
    directory: Option<PathBuf>,
    new_name: Option<String>,
    opening: bool,
    terminals: Vec<Terminal>,
    selected: Option<ClientId>,
    connected: bool,
    pending: Option<TerminalPending>,
    error: Option<String>,
    requests: tokio_mpsc::Sender<ClientMessage>,
}

#[derive(Debug, Clone)]
pub enum TerminalCreationMessage {
    Begin,
    NameChanged(String),
    Cancel,
    Open(ShellKind, TerminalKind),
    Opened(Result<(), String>),
}

#[derive(Debug)]
enum TerminalPending {
    Execute {
        terminal_id: ClientId,
        item_id: i32,
    },
    Stop {
        terminal_id: ClientId,
        execution_id: ExecutionId,
    },
}

#[derive(Debug, Clone)]
pub enum TerminalPanelMessage {
    Selected(Terminal),
    Stop,
    Connected,
    Disconnected(String),
    Received(ServerMessage),
}
