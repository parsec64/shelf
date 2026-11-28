# Shelf terminal subsystem (Linux prototype)

This document describes the implementation, not features planned for later.

## Three processes

| Program | Owns | Does not own |
| --- | --- | --- |
| `shelf-gui` | iced terminal selection, dashboard Run routing | child shell, PTY |
| `shelf-session` | authenticated TCP server, client registry, execution reservations | terminal output, child shell |
| `shelf-cli` | fake prompt, PTY, child Bash, keyboard forwarding, live output | GUI widgets, global registry |

## Decision: one manager per Shelf instance

A **Shelf instance** is one running GUI process. Its **session manager** is the
child process that registers its **managed terminals**, each a named interactive
`shelf-cli` process. Terminal names are display labels; UUIDs identify clients.

The GUI creates a private directory and launches its manager with a parent-owned
pipe. Only that directory is used for GUI discovery. Opening a terminal passes
the directory explicitly to the CLI inside the emulator. Two Shelf instances
can use identical terminal names and still have independent registries.

The manager exits when its parent pipe closes, including when the GUI process
exits unexpectedly. Its CLIs detect the lost connection and terminate active
commands. The standalone manager retains its existing manual lifecycle.

## Code reading order

1. `shelf-session/src/lib.rs`: the protocol's types and messages.
2. `shelf-session/src/server.rs`: register clients, reserve idle terminals, route Run/Stop, broadcast snapshots.
3. `shelf-gui/src/app/dashboard/terminal_panel/terminal_panel.rs`: terminal creation, selection, Run/Stop and connection updates.
4. `shelf-cli/src/main.rs`: coordinates CLI events and the active execution.
5. `shelf-cli/src/execution.rs`: PTY, Bash child, raw output streaming, resizing and termination.
6. `shelf-cli/src/network.rs`: TCP connection and message bridge.
7. `shelf-cli/src/terminal.rs`: raw terminal mode and terminal dimensions.
8. `shelf-cli/src/prompt.rs`: the idle prompt.
9. `shelf-session/src/discovery.rs`: single-manager lock and private authentication endpoint.

## A GUI-initiated command

```text
dashboard Run -> TerminalPanel
shelf-gui --Execute--> shelf-session --Execute--> shelf-cli
                      reserves window             spawns bash -c in PTY
shelf-gui <--ExecutionAccepted--+ (records usage)
                                                  |
                      <--Started------------------+
                                                  |
                                   terminal emulator <-- raw PTY bytes
                                                  |
                      <--Finished-----------------+
shelf-gui <--Snapshot(Idle)-- shelf-session
```

The registry is authoritative for whether a managed window is busy. Each execution has an ID so outdated completion/stop messages cannot act on a different execution.

When the user types at the CLI prompt, the CLI sends the *same Execute request* to the manager, then receives it back after reservation. When the command is running, keyboard bytes are forwarded to its PTY.

## Dashboard selection and usage

Dashboard owns the TerminalPanel and selected-client value. Dashboard Run looks up
the saved content by item ID and delegates to TerminalPanel. The panel
shows connected clients (including busy ones), a green idle circle, a red pause
termination button while Running, or a disabled busy/disconnected indicator.
There is no separate command input or Run button in the panel. Dashboard Run
is disabled until the selected client is explicitly Idle and no request is pending.

ExecutionAccepted is sent only to the submitting GUI after reservation/dispatch;
only this reply records item usage. A snapshot alone is not acceptance. StopAccepted
acknowledges termination requests. Failed requests display errors without recording
usage. Outstanding request/reply pairs are serialized; running commands in separate
terminals remain independent. Disconnected clients are removed from the manager's
active registry without reporting a successful completion. The GUI switches to
another connected client or clears its selection.

## What is intentionally not implemented yet

- Commands run in **separate Bash processes**: `cd`, `export`, aliases, and shell state do not persist between commands.
- The CLI currently supports Bash on Linux; it uses Linux/POSIX system calls.
- The manager tracks **Shelf-managed** clients, not arbitrary external terminal windows.
- Stop currently uses forceful process termination. A graceful stop policy would be a behavior change, not a code-organization refactor.

## Safety-related design not to remove casually

- Local TCP is bound to loopback, and clients authenticate using a private discovery token.
- The manager reserves execution slots before dispatch: overlapping requests for the same terminal are rejected.
- The CLI maintains a PTY to preserve terminal escape sequences and interactive input.
- A disconnected client is not reported as having completed a command.
- Maximum frame/command lengths and private discovery-file permissions limit accidental or hostile misuse.

## Testing

From the workspace root:

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo build -p shelf-session -p shelf-cli
python3 tests/terminal_integration.py
```

The Python integration test exercises real processes and interactive PTY behavior. Follow with manual testing in a real terminal emulator and the iced GUI. Do not treat source review alone as proof that these tests pass.
