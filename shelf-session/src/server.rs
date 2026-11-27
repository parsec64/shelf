use crate::*;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, Semaphore, mpsc},
};
use uuid::Uuid;

// Keeps even a worst-case escaped registry snapshot below MAX_FRAME.
const MAX_CLIENTS: usize = 32;
#[derive(Clone)]
struct Peer {
    role: Role,
    sender: mpsc::Sender<ServerMessage>,
    close: Arc<Notify>,
}
impl Peer {
    fn send(&self, message: ServerMessage) -> bool {
        if self.sender.try_send(message).is_err() {
            self.close.notify_one();
            false
        } else {
            true
        }
    }
}
#[derive(Default)]
struct Registry {
    peers: HashMap<Uuid, Peer>,
    terminals: HashMap<ClientId, (Terminal, Uuid)>,
}
impl Registry {
    fn snapshot(&self) -> ServerMessage {
        let mut terminals: Vec<_> = self.terminals.values().map(|(t, _)| t.clone()).collect();
        terminals.sort_by_key(|t| (t.name.clone(), t.id.to_string()));
        ServerMessage::Snapshot { terminals }
    }
    fn broadcast(&self) {
        let snapshot = self.snapshot();
        for peer in self.peers.values().filter(|p| matches!(p.role, Role::Gui)) {
            peer.send(snapshot.clone());
        }
    }
    fn register(&mut self, connection: Uuid, peer: Peer) -> Result<(), &'static str> {
        if let Role::Terminal { id, name, shell } = &peer.role {
            if name.trim().is_empty()
                || name.len() > MAX_NAME
                || name.chars().any(char::is_control)
                || shell != "bash"
            {
                return Err("Terminal requires a printable name (1–80 bytes) and shell bash");
            }
            if self.terminals.get(id).is_some_and(|(t, _)| t.connected) {
                return Err("Terminal ID already registered");
            }
            if self.terminals.len() >= MAX_CLIENTS {
                return Err("Terminal registry is full");
            }
            self.terminals.insert(
                *id,
                (
                    Terminal {
                        id: *id,
                        name: name.clone(),
                        shell: shell.clone(),
                        connected: true,
                        state: ExecutionState::Idle,
                        execution_id: None,
                        last_result: None,
                    },
                    connection,
                ),
            );
            eprintln!("[INFO] Terminal registered: {name}");
        }
        peer.send(ServerMessage::Welcome);
        self.peers.insert(connection, peer);
        self.broadcast();
        Ok(())
    }
    fn handle(&mut self, connection: Uuid, message: ClientMessage) -> Result<(), &'static str> {
        let peer = self
            .peers
            .get(&connection)
            .ok_or("Connection is not registered")?
            .clone();
        match message {
            ClientMessage::List => {
                peer.send(self.snapshot());
            }
            ClientMessage::Execute {
                terminal_id,
                command,
            } => {
                validate_command(&command)?;
                if let Role::Terminal { id, .. } = peer.role
                    && id != terminal_id
                {
                    return Err("CLI may only execute on its own terminal");
                }
                let (terminal, owner) = self
                    .terminals
                    .get_mut(&terminal_id)
                    .ok_or("Terminal not found")?;
                if !terminal.connected {
                    return Err("Terminal disconnected");
                }
                if terminal.state != ExecutionState::Idle {
                    return Err("Terminal is busy");
                }
                let target = self.peers.get(owner).ok_or("Terminal disconnected")?;
                let execution_id = ExecutionId::new();
                // Reservation and dispatch happen under the same registry lock.
                terminal.state = ExecutionState::Starting;
                terminal.execution_id = Some(execution_id);
                if !target.send(ServerMessage::Execute {
                    execution_id,
                    command,
                }) {
                    terminal.connected = false;
                    terminal.state = ExecutionState::Disconnected;
                    return Err("Terminal connection unavailable; command was not dispatched");
                }
                if matches!(peer.role, Role::Gui) {
                    peer.send(ServerMessage::ExecutionAccepted {
                        terminal_id,
                        execution_id,
                    });
                }
                self.broadcast();
            }
            ClientMessage::Stop {
                terminal_id,
                execution_id,
            } => {
                if let Role::Terminal { id, .. } = peer.role
                    && id != terminal_id
                {
                    return Err("CLI may only stop its own terminal");
                }
                let (terminal, owner) = self
                    .terminals
                    .get_mut(&terminal_id)
                    .ok_or("Terminal not found")?;
                if !terminal.connected
                    || !terminal.state.is_busy()
                    || terminal.execution_id != Some(execution_id)
                {
                    return Err("Execution is no longer active");
                }
                terminal.state = ExecutionState::Stopping;
                self.peers
                    .get(owner)
                    .ok_or("Terminal disconnected")?
                    .send(ServerMessage::Stop { execution_id });
                if matches!(peer.role, Role::Gui) {
                    peer.send(ServerMessage::StopAccepted {
                        terminal_id,
                        execution_id,
                    });
                }
                self.broadcast();
            }
            ClientMessage::Started { execution_id } => {
                let terminal = self.owned_execution(connection, &peer.role, execution_id)?;
                match terminal.state {
                    ExecutionState::Starting => terminal.state = ExecutionState::Running,
                    ExecutionState::Stopping => (), // Stop can arrive before the spawn acknowledgement.
                    _ => return Err("Invalid Started transition"),
                }
                eprintln!("[INFO] Execution started: {}", execution_id.0);
                self.broadcast();
            }
            ClientMessage::Finished { outcome } => {
                if outcome
                    .error
                    .as_ref()
                    .is_some_and(|e| e.len() > 512 || e.chars().any(char::is_control))
                {
                    return Err("Invalid execution error");
                }
                let terminal =
                    self.owned_execution(connection, &peer.role, outcome.execution_id)?;
                if !terminal.state.is_busy() {
                    return Err("Invalid Finished transition");
                }
                terminal.state = if outcome.error.is_some() {
                    ExecutionState::Failed
                } else {
                    ExecutionState::Finished
                };
                terminal.last_result = Some(outcome.clone());
                self.broadcast();
                let terminal =
                    self.owned_execution(connection, &peer.role, outcome.execution_id)?;
                terminal.state = ExecutionState::Idle;
                terminal.execution_id = None;
                eprintln!("[INFO] Execution finished: {:?}", outcome.exit_code);
                self.broadcast();
            }
            ClientMessage::Hello { .. } => return Err("Already authenticated"),
            ClientMessage::Unregister => return Err("Unregister must close the connection"),
        }
        Ok(())
    }
    fn owned_execution(
        &mut self,
        connection: Uuid,
        role: &Role,
        execution_id: ExecutionId,
    ) -> Result<&mut Terminal, &'static str> {
        let Role::Terminal { id, .. } = role else {
            return Err("Only CLI clients may report execution status");
        };
        let (terminal, owner) = self
            .terminals
            .get_mut(id)
            .ok_or("Terminal not registered")?;
        if *owner != connection
            || !terminal.connected
            || terminal.execution_id != Some(execution_id)
        {
            return Err("Execution ID does not match the active execution");
        }
        Ok(terminal)
    }
    fn disconnect(&mut self, connection: Uuid) {
        self.peers.remove(&connection);
        self.terminals.retain(|_, (terminal, owner)| {
            if *owner != connection {
                return true;
            }
            // Removal is not completion: never emit Finished/Idle for a lost CLI.
            terminal.connected = false;
            terminal.state = ExecutionState::Disconnected;
            eprintln!(
                "[INFO] Terminal disconnected: {} (execution outcome unknown: {:?})",
                terminal.name, terminal.execution_id
            );
            false
        });
        self.broadcast();
    }
}

/// Runs until cancelled by the executable (or the test harness).
pub async fn serve(listener: TcpListener, token: String) -> anyhow::Result<()> {
    anyhow::ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "Listener must be loopback"
    );
    let registry = Arc::new(Mutex::new(Registry::default()));
    let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
    loop {
        let (stream, address) = listener.accept().await?;
        if !address.ip().is_loopback() {
            continue;
        }
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let registry = registry.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = connection(stream, token, registry).await {
                eprintln!("[INFO] Connection closed: {error}");
            }
        });
    }
}
async fn connection(
    mut stream: TcpStream,
    token: String,
    registry: Arc<Mutex<Registry>>,
) -> anyhow::Result<()> {
    stream.set_nodelay(true)?;
    let hello: ClientMessage =
        tokio::time::timeout(Duration::from_secs(3), read_frame(&mut stream)).await??;
    let role = match hello {
        ClientMessage::Hello {
            token: supplied,
            role,
        } if token == supplied => role,
        _ => {
            let _ = tokio::time::timeout(
                Duration::from_secs(1),
                write_frame(
                    &mut stream,
                    &ServerMessage::Error {
                        message: "Authentication failed".into(),
                    },
                ),
            )
            .await;
            anyhow::bail!("Authentication failed");
        }
    };
    let (mut reader, mut writer) = stream.into_split();
    let (sender, mut receiver) = mpsc::channel(128);
    let close = Arc::new(Notify::new());
    let peer = Peer {
        role,
        sender,
        close: close.clone(),
    };
    let connection = Uuid::new_v4();
    let registered = registry.lock().unwrap().register(connection, peer.clone());
    if let Err(error) = registered {
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            write_frame(
                &mut writer,
                &ServerMessage::Error {
                    message: error.into(),
                },
            ),
        )
        .await;
        anyhow::bail!("{error}");
    }
    let writer_close = close.clone();
    let writer_task = tokio::spawn(async move {
        while let Some(message) = receiver.recv().await {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(3), write_frame(&mut writer, &message))
                    .await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
        writer_close.notify_one();
    });
    loop {
        let message = tokio::select! {
            _ = close.notified() => break,
            message = read_frame::<_, ClientMessage>(&mut reader) => match message { Ok(message) => message, Err(_) => break },
        };
        if matches!(message, ClientMessage::Unregister) {
            break;
        }
        if let Err(error) = registry.lock().unwrap().handle(connection, message) {
            peer.send(ServerMessage::Error {
                message: error.into(),
            });
        }
    }
    registry.lock().unwrap().disconnect(connection);
    writer_task.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn largest_registry_fits_a_frame() {
        let mut registry = Registry::default();
        for _ in 0..MAX_CLIENTS {
            let id = ClientId::new();
            registry.terminals.insert(
                id,
                (
                    Terminal {
                        id,
                        name: "\"".repeat(MAX_NAME),
                        shell: "bash".into(),
                        connected: true,
                        state: ExecutionState::Disconnected,
                        execution_id: Some(ExecutionId::new()),
                        last_result: Some(Outcome {
                            execution_id: ExecutionId::new(),
                            exit_code: Some(u32::MAX),
                            error: Some("\"".repeat(512)),
                        }),
                    },
                    Uuid::new_v4(),
                ),
            );
        }
        assert!(serde_json::to_vec(&registry.snapshot()).unwrap().len() <= MAX_FRAME);
    }
}
