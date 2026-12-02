// The outer terminal's raw mode and current dimensions.

use portable_pty::PtySize;
use std::io::{self, Write};

// Use the emulator's foreground palette so Shelf follows the active terminal profile.
pub(crate) mod color {
    pub(crate) const ACCENT: &str = "\x1b[36m";
    pub(crate) const SUCCESS: &str = "\x1b[32m";
    pub(crate) const ERROR: &str = "\x1b[31m";
    pub(crate) const DEFAULT: &str = "\x1b[39m";
}

// Remember which alternate-screen mode the child entered so cleanup can leave that mode.
#[derive(Default)]
pub(crate) struct AlternateScreen {
    active_mode: Option<u16>,
}

impl vte::Perform for AlternateScreen {
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore || intermediates != b"?" {
            return;
        }
        for param in params {
            if let [mode @ (47 | 1047 | 1049)] = param {
                match action {
                    'h' => self.active_mode = Some(*mode),
                    'l' => self.active_mode = None,
                    _ => (),
                }
            }
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if !ignore && intermediates.is_empty() && byte == b'c' {
            self.active_mode = None; // Full terminal reset.
        }
    }
}

impl AlternateScreen {
    pub(crate) fn restore(&mut self, output: &mut impl Write) -> io::Result<()> {
        if let Some(mode) = self.active_mode.take() {
            write!(output, "\x1b[?{mode}l")?;
        }
        Ok(())
    }
}

// Keep the original input settings for restoration on every exit path.
pub(crate) struct RawTerminal {
    original: libc::termios,
}

impl RawTerminal {
    pub(crate) fn new() -> io::Result<Self> {
        let mut original = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let guard = Self { original };
        guard.enable()?;
        Ok(guard)
    }

    pub(crate) fn enable(&self) -> io::Result<()> {
        let mut raw = self.original;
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
            libc::tcsetattr(0, libc::TCSANOW, &self.original);
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        self.restore();
        let _ = set_bracketed_paste(false);
        let _ = io::stdout().write_all(b"\x1b[0m\x1b[?25h\r\n");
    }
}

pub(crate) fn set_bracketed_paste(enabled: bool) -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(if enabled {
        b"\x1b[?2004h"
    } else {
        b"\x1b[?2004l"
    })?;
    output.flush()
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
