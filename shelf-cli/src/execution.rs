// One command execution: owns its PTY and child process.

use crate::terminal::{AlternateScreen, terminal_size};
use anyhow::{Context, ensure};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use shelf_session::ExecutionId;
use std::{
    env,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

enum PtyRead {
    Closed,
    Drained,
    BatchLimit,
}

pub(crate) struct Execution {
    pub(crate) id: ExecutionId,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    pending_input: Vec<u8>,
    child_exit: Option<(u32, Instant)>,
    size: PtySize,
    parser: vte::Parser,
    alternate_screen: AlternateScreen,
}

impl Execution {
    pub(crate) fn spawn(id: ExecutionId, command: &str, cwd: &Path) -> anyhow::Result<Self> {
        let size = terminal_size();
        let pair = native_pty_system().openpty(size)?;
        let fd = pair
            .master
            .as_raw_fd()
            .context("PTY has no Linux file descriptor")?;

        // Nonblocking I/O lets one loop forward bytes, resize, stop and reap.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        ensure!(
            flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
            "Cannot configure PTY"
        );

        let mut shell = CommandBuilder::new("bash");
        shell.args(["--noprofile", "--norc", "-c", command]);
        shell.cwd(cwd);
        if env::var_os("TERM").is_none() {
            shell.env("TERM", "xterm-256color");
        }
        let child = pair.slave.spawn_command(shell)?;

        // Closing our copy lets the master report EOF when the child releases its slave.
        drop(pair.slave);

        Ok(Self {
            id,
            master: pair.master,
            child,
            pending_input: Vec::new(),
            child_exit: None,
            size,
            parser: vte::Parser::new(),
            alternate_screen: AlternateScreen::default(),
        })
    }

    pub(crate) fn kill_process_group(&mut self) {
        // Bash starts a new session in portable-pty; ordinary descendants share
        // this process group. Deliberately detached descendants are out of scope.
        if let Some(pid) = self.child.process_id() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        if self.child_exit.is_none() {
            let _ = self.child.kill();
        }
    }

    pub(crate) fn queue_input(&mut self, bytes: &[u8]) {
        if self.pending_input.len() + bytes.len() <= 64 * 1024 {
            self.pending_input.extend_from_slice(bytes);
        }
    }

    pub(crate) fn poll_io(&mut self) -> anyhow::Result<Option<u32>> {
        let fd = self.master.as_raw_fd().context("Missing PTY descriptor")?;
        let size = terminal_size();
        if size != self.size {
            self.master.resize(size)?;
            self.size = size;
        }

        // Keep unwritten bytes queued across partial writes to the nonblocking PTY.
        if !self.pending_input.is_empty() {
            let written = unsafe {
                libc::write(
                    fd,
                    self.pending_input.as_ptr().cast(),
                    self.pending_input.len(),
                )
            };
            if written > 0 {
                self.pending_input.drain(..written as usize);
            } else if written < 0
                && !matches!(
                    io::Error::last_os_error().kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                )
            {
                self.pending_input.clear();
            }
        }

        let read = self.read_output(fd)?;
        io::stdout().flush()?;

        if self.child_exit.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.child_exit = Some((status.exit_code(), Instant::now()));
            self.kill_process_group(); // Background jobs are not persistent sessions.
        }

        // A descendant can hold the slave open after Bash exits. Allow a drained PTY to finish after the grace period.
        let Some((code, exited_at)) = self.child_exit else {
            return Ok(None);
        };
        match read {
            PtyRead::Closed => Ok(Some(code)),
            PtyRead::Drained if exited_at.elapsed() > Duration::from_secs(1) => Ok(Some(code)),
            _ => Ok(None),
        }
    }

    fn read_output(&mut self, fd: std::os::fd::RawFd) -> io::Result<PtyRead> {
        // Limit each read batch so continuous output still leaves time for Stop and keyboard input.
        let mut buffer = [0u8; 8192];

        for _ in 0..16 {
            let count = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            if count > 0 {
                let bytes = &buffer[..count as usize];
                io::stdout().write_all(bytes)?;
                self.parser.advance(&mut self.alternate_screen, bytes);
                continue;
            }
            if count == 0 {
                return Ok(PtyRead::Closed);
            }

            let error = io::Error::last_os_error();
            // Linux PTY masters report EIO when the last slave descriptor closes.
            if error.raw_os_error() == Some(libc::EIO) {
                return Ok(PtyRead::Closed);
            }
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if error.kind() == io::ErrorKind::WouldBlock {
                return Ok(PtyRead::Drained);
            }
            return Err(error);
        }
        Ok(PtyRead::BatchLimit)
    }
}

impl Drop for Execution {
    fn drop(&mut self) {
        self.kill_process_group();
        let _ = self.child.wait();
        let _ = self.alternate_screen.restore(&mut io::stdout().lock());
    }
}
