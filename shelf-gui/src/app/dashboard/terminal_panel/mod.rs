// This module is an special UI component which handles the interfacing between shelf-cli
// This has it's own local state eventhough this belongs to dashboard

mod terminal_panel;

use shelf_session::{ClientId, ClientMessage, ExecutionId, ServerMessage, Terminal};
use tokio::sync::mpsc as tokio_mpsc;


#[derive(Debug)]
pub struct TerminalPanel {
    terminals: Vec<Terminal>,
    selected: Option<ClientId>,
    connected: bool,
    pending: Option<Pending>,
    error: Option<String>,
    requests: tokio_mpsc::Sender<ClientMessage>,
}

#[derive(Debug)]
enum Pending {
    Execute {
        terminal_id: ClientId,
        item_id: i32
    },
    Stop {
        terminal_id: ClientId,
        execution_id: ExecutionId
    },
}


#[derive(Debug, Clone)]
pub enum Message {
    Selected(Terminal),
    Stop,
    Connected,
    Disconnected(String),
    Received(ServerMessage),
}
