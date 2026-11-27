//! One authenticated connection to the session manager.
//! A dedicated thread bridges async socket I/O and the synchronous PTY loop.
use anyhow::Context;
use shelf_session::{
    ClientMessage, Role, ServerMessage, connect, discovery, read_frame, write_frame,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::mpsc as async_mpsc;

pub(crate) struct Network {
    outgoing: async_mpsc::Sender<ClientMessage>,
    pub(crate) incoming: mpsc::Receiver<ServerMessage>,
    pub(crate) closed: Arc<AtomicBool>,
}
impl Network {
    pub(crate) fn start(role: Role) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let stream = runtime.block_on(connect(&discovery::load()?, role))?;
        let (outgoing, mut requests) = async_mpsc::channel(32);
        let (events, incoming) = mpsc::sync_channel(128);
        let closed = Arc::new(AtomicBool::new(false));
        let thread_closed = closed.clone();
        std::thread::spawn(move || {
            runtime.block_on(async move {
                let (mut reader, mut writer) = stream.into_split();
                let read = async {
                    while let Ok(message) = read_frame(&mut reader).await {
                        if events.try_send(message).is_err() {
                            break;
                        }
                    }
                };
                let write = async {
                    while let Some(message) = requests.recv().await {
                        if !matches!(
                            tokio::time::timeout(
                                Duration::from_secs(3),
                                write_frame(&mut writer, &message)
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                };
                tokio::select! { _ = read => (), _ = write => () }
            });
            thread_closed.store(true, Ordering::SeqCst);
        });
        Ok(Self {
            outgoing,
            incoming,
            closed,
        })
    }
    pub(crate) fn send(&self, message: ClientMessage) -> anyhow::Result<()> {
        self.outgoing
            .try_send(message)
            .context("Session manager connection is unavailable")?;
        Ok(())
    }
}
