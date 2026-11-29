# Shelf

[![Rust](https://img.shields.io/badge/rust-1.88+-orange.svg?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![iced](https://img.shields.io/badge/gui-iced%200.14-blue.svg?style=flat-square)](https://iced.rs/)
[![SQLite](https://img.shields.io/badge/db-sqlite-003B57.svg?style=flat-square&logo=sqlite&logoColor=white)](https://sqlite.org/)
[![version](https://img.shields.io/badge/version-0.1.0-brightgreen.svg?style=flat-square)](Cargo.toml)
[![platform](https://img.shields.io/badge/platform-Linux-FCC624.svg?style=flat-square&logo=linux&logoColor=black)](<>)
[![license](https://img.shields.io/badge/license-Apache%202.0-blue.svg?style=flat-square)](LICENSE)

A local shelf for the commands you keep reaching for

**Shelf** is a desktop app for collecting, organizing, and running the shell commands and scripts you use all the time. Built for people who live in a terminal but still want a fast, searchable library with groups, tags, and favourites.

> Offline (Your data stays in `~/.shelf`)

> Currently Linux only

> Built with **Rust**

![Dashboard - Dark](screenshots/dashboard_dark.png)
![Dashboard - Light](screenshots/dashboard_light.png)
![Form](screenshots/form.png)
![Terminal](screenshots/terminal.png)

---

## What it does

| Capability              | Detail                                                                             |
| ----------------------- | ---------------------------------------------------------------------------------- |
| **Commands & scripts**  | Save one-liners or multi-line scripts with optional titles, descriptions, and tags |
| **Groups**              | Organize by project, tool, or habit; Default group for unsorted items              |
| **Recent & Favourites** | Jump back to what you actually use                                                 |
| **Search**              | Match on command body, script name, and tags                                       |
| **Copy**                | One click to clipboard                                                             |
| **Run**                 | Execute saved commands in the selected managed terminal                            |
| **Settings**            | Theme, default screen, text size, preferred shell / terminal                       |

---

## Install / run (dev)

```bash
git clone https://github.com/alien5516788/shelf.git shelf
cd shelf
cargo run --locked
```

For distribution, build with `cargo build --release --locked -p shelf-gui --bin shelf`
and ship `target/release/shelf`. Running `shelf` opens the GUI. It launches the same
executable with `session --parent-pipe` for its private manager and
`terminal --name NAME` inside the terminal emulator.

Requirements:

- Rust toolchain (edition 2024-compatible)
- Linux desktop with a terminal emulator available for Run

Data and config:

```bash
~/.shelf/
  shelf.db          # commands, groups, tags
  settings.json     # theme, shell, terminal, ...
```

---

## Usage (quick)

1. Create a group (or use Default)
2. Add a command or script
3. Tag it if you want it findable later
4. Copy or Run from the card
5. Find it again via search, Recent, or Favourites

---

## Terminal integration prototype

Shelf starts a private session manager for each running GUI instance. In the
dashboard terminal panel, click **+**, enter a name such as `Development`,
and press Enter to open a CLI in GNOME Terminal. **×** cancels creation.
Select that client in the dashboard terminal panel, then Run a saved command.
The green circle indicates Idle; the red pause icon terminates the running
command. Output stays in its terminal window. Direct CLI commands also work.

Closing Shelf shuts down its manager and disconnects its CLI windows, ending any
commands still running in them. Other Shelf instances keep their own terminals.
See the [terminal integration guide](docs/TERMINAL_INTEGRATION.md).
Each execution uses a fresh Bash process; directory and environment changes do
not persist. Disconnected sessions disappear automatically.

---

## Configuration

Settings are stored in `~/.shelf/settings.json`:

```json
{
  "theme": "dark",
  "text_size": "normal",
  "shell": "bash",
  "terminal": "gnome",
  "screen": "dashboard"
}
```

Theme and text size apply in the UI. Saved-card Run uses the managed terminal selected on the dashboard.

---

## Roadmap

### Current

- [x] Local SQLite library of commands and scripts
- [x] Groups, tags, favourites, recent
- [x] Search and clipboard
- [x] Settings and theming
- [x] Run saved commands and scripts in a selected managed terminal

### Toward 1.0

- [x] Prototype one-job-at-a-time terminal session (busy / idle)
- [x] Reuse the same terminal window for successive runs
- [x] Session manager (`shelf-session`) and PTY client (`shelf-cli`)
- [ ] Updater for easier migrations and upgrades
- [ ] Search result → jump to group and highlight item
- [ ] Empty states, clearer errors in the status bar
- [ ] Packaging (distro-friendly binary or Flatpak later)

### Later ideas

- [ ] Confirm before running destructive-looking commands
- [ ] Export / import library
- [ ] Parameterized command cards and a composer
- [ ] Broader terminal / shell detection
- [ ] AI integration

---

> shelf — keep your sharpest commands within reach

---
