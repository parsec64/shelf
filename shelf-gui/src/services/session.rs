use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::data::settings::{ShellKind, TerminalKind};
use tempfile::TempDir;

#[derive(Debug)]
pub struct SessionManager {
    directory: TempDir,
    child: Child,
}

fn companion(name: &str) -> Result<PathBuf, String> {
    let path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "Missing {}. Build or install all three Shelf binaries together.",
            path.display()
        ))
    }
}

impl SessionManager {
    pub fn start() -> Result<Self, String> {
        let directory = tempfile::Builder::new()
            .prefix("shelf-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .map_err(|e| format!("Could not create a private session directory: {e}"))?;
        let child = Command::new(companion("shelf-session")?)
            .arg("--parent-pipe")
            .env("SHELF_RUNTIME_DIR", directory.path())
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start shelf-session: {e}"))?;
        Ok(Self { directory, child })
    }

    pub fn directory(&self) -> &Path {
        self.directory.path()
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

pub async fn open_terminal(
    directory: PathBuf,
    name: String,
    shell: ShellKind,
    terminal: TerminalKind,
) -> Result<(), String> {
    let emulator = match (terminal, shell) {
        (TerminalKind::Gnome, ShellKind::Bash) => "gnome-terminal",
    };
    let cli = companion("shelf-cli")?;
    let mut runtime = OsString::from("SHELF_RUNTIME_DIR=");
    runtime.push(directory);
    let output = tokio::process::Command::new(emulator)
        .args(["--window", "--", "/usr/bin/env"])
        .arg(runtime)
        .arg(cli)
        .arg("--name")
        .arg(name)
        .output()
        .await
        .map_err(|e| format!("Could not open {emulator}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{emulator} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}
