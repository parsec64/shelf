// Linux user-private discovery. Never log the authentication token.

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::SocketAddr,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub address: SocketAddr,
    pub token: String,
}

pub fn directory() -> anyhow::Result<PathBuf> {
    if let Some(path) = env::var_os("SHELF_RUNTIME_DIR") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(path).join("shelf"));
    }
    Ok(PathBuf::from(env::var_os("HOME").context("HOME is not set")?).join(".shelf-terminal"))
}

fn check_private_directory(path: &Path) -> anyhow::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_dir(), "Unsafe discovery path: {}", path.display());
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "Discovery path must be owned by you and private (0700 directory / 0600 file): {}",
        path.display()
    );
    Ok(())
}

fn private_file(path: &Path, create: bool) -> anyhow::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "Unsafe discovery file permissions"
    );
    Ok(file)
}

pub fn load() -> anyhow::Result<Endpoint> {
    load_from(&directory()?)
}

pub fn load_from(dir: &Path) -> anyhow::Result<Endpoint> {
    check_private_directory(dir)
        .context("Start shelf-session first (private discovery directory unavailable)")?;
    let mut data = String::new();
    let path = dir.join("endpoint.json");
    private_file(&path, false)
        .with_context(|| format!("Could not read the session manager endpoint at {}. Start `cargo run -p shelf-session` first.", path.display()))?
        .take(4097)
        .read_to_string(&mut data)?;
    ensure!(data.len() <= 4096, "Discovery file too large");
    let endpoint: Endpoint = serde_json::from_str(&data)?;
    ensure!(
        endpoint.address.ip().is_loopback() && endpoint.token.len() == 64,
        "Invalid endpoint"
    );
    Ok(endpoint)
}

// Holding the lock prevents a second manager from overwriting live discovery.
pub struct Discovery {
    dir: PathBuf,
    _lock: File,
}

impl Discovery {
    pub fn acquire() -> anyhow::Result<Self> {
        let dir = directory()?;
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        check_private_directory(&dir)?;

        let lock = private_file(&dir.join("manager.lock"), true)?;
        ensure!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            "A Shelf session manager is already running"
        );
        Ok(Self { dir, _lock: lock })
    }

    pub fn publish(&self, address: SocketAddr) -> anyhow::Result<Endpoint> {
        let endpoint = Endpoint {
            address,
            token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
        };

        // Readers opening endpoint.json during publication must see a complete record.
        let temp = self.dir.join(format!("endpoint-{}.tmp", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&serde_json::to_vec(&endpoint)?)?;
        file.sync_all()?;

        fs::rename(temp, self.dir.join("endpoint.json"))?;
        Ok(endpoint)
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.dir.join("endpoint.json"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn rejects_insecure_paths_and_symlinks() {
        let dir = std::env::temp_dir().join(format!("shelf-discovery-test-{}", Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        assert!(check_private_directory(&dir).is_ok());
        let file = dir.join("endpoint");
        private_file(&file, true).unwrap();
        assert!(private_file(&file, false).is_ok());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(private_file(&file, false).is_err());
        let link = dir.join("link");
        symlink(&file, &link).unwrap();
        assert!(private_file(&link, false).is_err());
        assert!(check_private_directory(&link).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check_private_directory(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
