// Shared, bounded wire protocol and private endpoint discovery for Shelf.

pub mod discovery;
pub mod manager;
pub mod server;

use serde::{Deserialize, Serialize};
use std::{fmt, io};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

pub const MAX_FRAME: usize = 64 * 1024;
pub const MAX_COMMAND: usize = 16 * 1024;
pub const MAX_NAME: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ClientId(pub Uuid);

impl ClientId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ClientId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionId(pub Uuid);

impl ExecutionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ExecutionId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionState {
    Idle,
    Starting,
    Running,
    Stopping,
    Finished,
    Failed,
    Disconnected,
}

impl ExecutionState {
    pub fn is_busy(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub execution_id: ExecutionId,
    pub exit_code: Option<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    pub id: ClientId,
    pub name: String,
    pub shell: String,
    pub connected: bool,
    pub state: ExecutionState,
    pub execution_id: Option<ExecutionId>,
    pub last_result: Option<Outcome>,
}

impl fmt::Display for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}){}",
            self.name,
            &self.id.to_string()[..8],
            if self.connected {
                ""
            } else {
                " — disconnected"
            }
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Role {
    Gui,
    Terminal {
        id: ClientId,
        name: String,
        shell: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ClientMessage {
    Hello {
        token: String,
        role: Role,
    },
    List,
    Execute {
        terminal_id: ClientId,
        command: String,
    },
    Stop {
        terminal_id: ClientId,
        execution_id: ExecutionId,
    },
    Started {
        execution_id: ExecutionId,
    },
    Finished {
        outcome: Outcome,
    },
    Unregister,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ServerMessage {
    Welcome,
    Snapshot {
        terminals: Vec<Terminal>,
    },
    Execute {
        execution_id: ExecutionId,
        command: String,
    },
    Stop {
        execution_id: ExecutionId,
    },
    // Sent only to the GUI that submitted a successfully reserved command.
    ExecutionAccepted {
        terminal_id: ClientId,
        execution_id: ExecutionId,
    },
    StopAccepted {
        terminal_id: ClientId,
        execution_id: ExecutionId,
    },
    Error {
        message: String,
    },
}

pub async fn read_frame<R: AsyncRead + Unpin, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> io::Result<T> {
    let size = reader.read_u32().await? as usize;
    if size == 0 || size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid frame length",
        ));
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub async fn write_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Frame too large",
        ));
    }
    writer.write_u32(bytes.len() as u32).await?;
    writer.write_all(&bytes).await?;
    writer.flush().await
}

pub fn validate_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() || command.len() > MAX_COMMAND || command.contains('\0') {
        Err("Command must be nonempty, contain no NUL, and be at most 16384 bytes")
    } else {
        Ok(())
    }
}

pub async fn connect(endpoint: &discovery::Endpoint, role: Role) -> anyhow::Result<TcpStream> {
    anyhow::ensure!(
        endpoint.address.ip().is_loopback(),
        "Endpoint must be loopback"
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let mut stream = TcpStream::connect(endpoint.address).await?;
        stream.set_nodelay(true)?;
        write_frame(
            &mut stream,
            &ClientMessage::Hello {
                token: endpoint.token.clone(),
                role,
            },
        )
        .await?;
        match read_frame(&mut stream).await? {
            ServerMessage::Welcome => Ok(stream),
            ServerMessage::Error { message } => anyhow::bail!("{message}"),
            _ => anyhow::bail!("Invalid authentication response"),
        }
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn framing_rejects_oversize_and_truncated_frames() {
        let mut oversized = &((MAX_FRAME as u32 + 1).to_be_bytes())[..];
        assert!(
            read_frame::<_, ClientMessage>(&mut oversized)
                .await
                .is_err()
        );
        let mut truncated = &[0, 0, 0, 10, b'{'][..];
        assert!(
            read_frame::<_, ClientMessage>(&mut truncated)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn frames_round_trip_and_remain_separate() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &ClientMessage::List).await.unwrap();
        write_frame(&mut bytes, &ClientMessage::Unregister)
            .await
            .unwrap();
        let mut reader = bytes.as_slice();
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            ClientMessage::List
        ));
        assert!(matches!(
            read_frame(&mut reader).await.unwrap(),
            ClientMessage::Unregister
        ));
    }

    #[test]
    fn command_limits() {
        assert!(validate_command("echo hello").is_ok());
        for command in [
            " ".to_string(),
            "a\0b".to_string(),
            "x".repeat(MAX_COMMAND + 1),
        ] {
            assert!(validate_command(&command).is_err());
        }
    }
}
