//! The Shelf prompt shown between command executions.
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
};

pub(crate) fn prompt(name: &str, cwd: &std::path::Path, line: &[u8]) -> io::Result<()> {
    let user = env::var("USER").unwrap_or_else(|_| "user".into());
    let host =
        std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_else(|_| "localhost".into());
    let home = env::var_os("HOME").map(PathBuf::from);
    let path = home
        .and_then(|home| cwd.strip_prefix(home).ok())
        .map(|p| format!("~/{}", p.display()))
        .unwrap_or_else(|| cwd.display().to_string());
    // Environment/path strings are display data, not terminal escape sequences.
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    print!(
        "{}@{}:{} [bash] [{}] $ {}",
        clean(&user),
        clean(host.trim()),
        clean(&path),
        name,
        String::from_utf8_lossy(line)
    );
    io::stdout().flush()
}
