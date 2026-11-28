//! One command execution: owns its PTY and child process.
use crate::terminal::{AlternateScreen, terminal_size};
use anyhow::{Context, ensure};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use shelf_session::ExecutionId;
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

pub(crate) struct Execution {
    pub(crate) id: ExecutionId,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    input: Vec<u8>,
    exit: Option<(u32, Instant)>,
    size: PtySize,
    parser: vte::Parser,
    alternate_screen: AlternateScreen,
}
impl Execution {
    pub(crate) fn spawn(id: ExecutionId, command: &str, cwd: &PathBuf) -> anyhow::Result<Self> {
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
        let mut cmd = CommandBuilder::new("bash");
        cmd.args(["--noprofile", "--norc", "-c", command]);
        cmd.cwd(cwd);
        if env::var_os("TERM").is_none() {
            cmd.env("TERM", "xterm-256color");
        }
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        Ok(Self {
            id,
            master: pair.master,
            child,
            input: Vec::new(),
            exit: None,
            size,
            parser: vte::Parser::new(),
            alternate_screen: AlternateScreen::default(),
        })
    }
    pub(crate) fn kill_group(&mut self) {
        // Bash starts a new session in portable-pty; ordinary descendants share
        // this process group. Deliberately detached descendants are out of scope.
        if let Some(pid) = self.child.process_id() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        if self.exit.is_none() {
            let _ = self.child.kill();
        }
    }
    pub(crate) fn input(&mut self, bytes: &[u8]) {
        if self.input.len() + bytes.len() <= 64 * 1024 {
            self.input.extend_from_slice(bytes);
        }
    }
    pub(crate) fn pump(&mut self) -> anyhow::Result<Option<u32>> {
        let fd = self.master.as_raw_fd().context("Missing PTY descriptor")?;
        let size = terminal_size();
        if size != self.size {
            self.master.resize(size)?;
            self.size = size;
        }
        if !self.input.is_empty() {
            let written = unsafe { libc::write(fd, self.input.as_ptr().cast(), self.input.len()) };
            if written > 0 {
                self.input.drain(..written as usize);
            } else if written < 0
                && !matches!(
                    io::Error::last_os_error().kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                )
            {
                self.input.clear();
            }
        }
        let mut eof = false;
        let mut drained = false;
        let mut buffer = [0u8; 8192];
        for _ in 0..16 {
            let count = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            if count > 0 {
                let bytes = &buffer[..count as usize];
                io::stdout().write_all(bytes)?;
                self.parser.advance(&mut self.alternate_screen, bytes);
            } else if count == 0 {
                eof = true;
                break;
            } else {
                let error = io::Error::last_os_error();
                // Linux PTYs return EIO when the slave closes.
                if error.raw_os_error() == Some(libc::EIO) {
                    eof = true;
                    break;
                }
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if error.kind() == io::ErrorKind::WouldBlock {
                    drained = true;
                    break;
                }
                return Err(error.into());
            }
        }
        io::stdout().flush()?;
        if self.exit.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.exit = Some((status.exit_code(), Instant::now()));
            self.kill_group(); // Background jobs are not persistent sessions.
        }
        if let Some((code, when)) = self.exit
            && (eof || (drained && when.elapsed() > Duration::from_secs(1)))
        {
            return Ok(Some(code));
        }
        Ok(None)
    }
}
impl Drop for Execution {
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.child.wait();
        let _ = self.alternate_screen.restore(&mut io::stdout().lock());
    }
}
