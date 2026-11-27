//! The outer terminal's raw mode and current dimensions.
use portable_pty::PtySize;
use std::io::{self, Write};

pub(crate) struct RawTerminal(libc::termios);
impl RawTerminal {
    pub(crate) fn new() -> io::Result<Self> {
        let mut original = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let guard = Self(original);
        guard.enable()?;
        Ok(guard)
    }
    pub(crate) fn enable(&self) -> io::Result<()> {
        let mut raw = self.0;
        unsafe {
            libc::cfmakeraw(&mut raw);
        }
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub(crate) fn restore(&self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}
impl Drop for RawTerminal {
    fn drop(&mut self) {
        self.restore();
        let _ = io::stdout().write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l\r\n");
    }
}
pub(crate) fn terminal_size() -> PtySize {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(0, libc::TIOCGWINSZ, &mut size) } == 0
        && size.ws_row > 0
        && size.ws_col > 0
    {
        PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        }
    } else {
        PtySize::default()
    }
}
