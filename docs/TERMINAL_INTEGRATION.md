# Shelf terminal integration — prototype v0.1

Shelf can send a command to a manually started CLI terminal. Output stays in
that terminal emulator; the GUI only shows terminal selection and execution status.
Saved dashboard commands use the selected managed terminal. Library, search,
editing, grouping, favourites, and navigation remain unchanged.

## Run

Use stable Rust and Linux with Bash. Start the manager in one terminal:

```bash
cargo run -p shelf-session
```

In another terminal, from the directory in which commands should run:

```bash
cargo run --manifest-path /absolute/path/to/shelf/Cargo.toml -p shelf-cli -- --name Development
```

Start Shelf with `cargo run -p shelf-gui`. Open the dashboard, select Development
in the terminal panel, and click Run on a saved command (for example,
`cargo --version`). Output appears in the CLI terminal. A green Phosphor circle
means Idle; a red pause icon terminates the current command when clicked.
Starting/Stopping show a busy icon and keep Run disabled. This control terminates
commands; it does not suspend or resume them.
The panel automatically reconnects if the manager starts later or restarts.
Restart CLI instances after a manager restart.

You can also type commands at the CLI prompt. Enter submits; Backspace edits;
Ctrl-C cancels an input line or interrupts a running foreground program;
Typing `exit` at the Shelf prompt or pressing Ctrl-D at an empty prompt closes
the CLI and returns to the parent shell. An `exit` sent from the GUI still only
exits that command's Bash process. While a program runs, keyboard bytes
are forwarded to its PTY. Basic interactive programs, including nano, work.

The terminal panel contains a single shared selection and status/termination
icon, with errors when needed. It has no command input or separate Run/Stop
buttons. Saved-card Run no longer launches a new emulator window. Legacy
terminal/run-mode/keep-open settings do not affect managed execution.

## Components and data flow

- **shelf-session library** defines the shared message types, framed JSON I/O,
  authenticated connection helper, and endpoint discovery. The GUI and CLI
  depend on this library, not on its executable.
- **shelf-session executable** owns a localhost TCP listener and an in-memory
  terminal registry. Each connection authenticates before it can register or
  send commands. The manager routes commands and broadcasts registry snapshots
  to connected GUIs.
- **shelf-cli** registers a fresh terminal ID and user-defined name. Both local
  and GUI commands must obtain a reservation from the manager. The CLI uses
  portable-pty to start `bash --noprofile --norc -c COMMAND` in its launch directory.
  A nonblocking loop copies PTY bytes straight to stdout, forwards keyboard
  bytes, polls child status, and propagates terminal dimensions. ANSI sequences
  are preserved. Output does not travel over TCP or accumulate in memory.
- **shelf-gui** adds a small panel below the existing dashboard. A background
  connection receives pushed snapshots; an iced subscription delivers them to
  the UI every 100 ms. Socket I/O does not block the GUI. Run is disabled while
  disconnected, busy, or waiting for a reservation response. Stop is available
  through the red pause icon while Running. Starting and Stopping remain busy.
  Last-exit information is in the status icon tooltip; errors appear below the
  selector. The parent App routes dashboard Run to this same connection and
  selection; the dashboard does not own a TCP client.

## State and lifecycle

Each terminal has a UUID, name, shell, connection flag, execution state, active
execution ID, and last result. Execution IDs are separate UUIDs with a distinct
Rust type. The manager changes Idle to Starting and dispatches under one lock.
Concurrent requests cannot both reserve the terminal, including local versus
GUI requests.

Normal execution is `Idle → Starting → Running → Finished → Idle`.
Stop changes Starting/Running to Stopping before forwarding the request. A late
Started report cannot undo Stopping. Spawn/I/O failures pass through Failed
before returning to Idle. A nonzero process exit is a finished command with its
exit code, rather than an infrastructure failure.

The manager only accepts status reports from the owning CLI and for its active
execution ID. Unexpected disconnection marks the outcome unknown in diagnostics
and removes that connection's terminals from the active registry. It never
emits Finished/Idle for a lost socket. Updated snapshots remove those entries
from the dropdown; selection falls back to another connected terminal or clears.
Busy connected terminals remain selectable and execute independently.

The manager replies with ExecutionAccepted only to the submitting GUI, after
reserving and dispatching a command. App records the saved item as used only on
that acknowledgement, without waiting for completion or success. Busy snapshots
from another client cannot count as acceptance. Rejections update status without
recording usage. StopAccepted acknowledges a Stop request. The GUI serializes
outstanding request/reply pairs so an old Stop error cannot be mistaken for a
new Run rejection. Commands already running in different terminals are independent.

## Local security and protocol

The listener binds to `127.0.0.1:0`. Discovery contains the assigned address and
a random 64-character token. Every connection must supply that token in Hello.
Tokens are not printed in logs or passed on command lines.

Discovery is stored in `$XDG_RUNTIME_DIR/shelf`, or `$HOME/.shelf-terminal` when
XDG_RUNTIME_DIR is unset. `SHELF_RUNTIME_DIR` overrides this for isolated tests
or development; use the same value in all three processes. The directory must
be owned by the current user with mode 0700, and files with mode 0600. Unsafe
permissions and symlinks at the discovery directory/file are rejected. An
advisory lock prevents a second manager from replacing live discovery. The
endpoint is published with an atomic rename and removed on normal shutdown,
SIGINT, or SIGTERM. A crash can leave a stale endpoint; restarting the manager
replaces it with a fresh token.

Frames are a four-byte unsigned big-endian byte length followed by UTF-8 JSON.
The maximum frame is 64 KiB. Commands are limited to 16 KiB, names to 80 bytes,
and printable error messages to 512 bytes. Empty/NUL commands, invalid message
variants, wrong ownership, duplicate live terminal IDs, and stale execution
reports are rejected. There are at most 32 simultaneous connections and 32
registry entries. Queues are bounded, authentication has a three-second timeout,
and stalled writers/overflowing peers are disconnected. Registry limits keep
snapshots within the frame bound even with worst-case JSON escaping.

Client operations are Hello (GUI connection or terminal registration), List,
Execute, Stop, Started, Finished, and Unregister. Server operations are Welcome,
Snapshot, Execute, Stop, ExecutionAccepted, StopAccepted, and Error. The TCP channel carries control messages only.
Processes already running as the same user can read the token and are trusted.
This is not a sandbox for commands.

## Limits

- Linux and Bash only; CLI terminals are started manually.
- Each command starts a fresh Bash process. `cd`, exported variables, aliases,
  shell functions, and shell options do **not** persist across commands. The
  launch directory and inherited CLI environment are used each time.
- The prompt has basic line entry/backspace, without shell history, completion,
  multiline editing, or a readline-style editor. Submit one line at a time;
  multiline paste is unsupported. Unicode display-width editing is limited.
- Stop immediately kills the process group; it does not promise graceful saving.
  Ctrl-C uses the PTY's foreground-process handling. Background jobs are cleaned
  up at command completion; deliberately detached/reparented processes are not
  contained. Persistent/detached sessions and advanced process isolation are out
  of scope.
- On manager loss, the CLI terminates its active process group and exits. Commands
  are never automatically replayed after reconnect. A CLI that remains connected
  but hangs stays busy until stopped/disconnected; there is no heartbeat watchdog.
- Terminal modes are restored on normal exit, unwinding errors, and handled
  SIGINT/SIGTERM/SIGHUP. SIGKILL cannot run cleanup; use `stty sane` if an external
  force-kill leaves a terminal in raw mode. Full terminal-emulator compatibility,
  mouse interaction, and job control are not guaranteed.
- Signaled children use portable-pty's nonzero exit-status representation; signal
  exits are not promised to use Bash's `128 + signal` numeric convention.
- No graphical terminal renderer, automatic emulator detection, terminal tabs,
  shell selection UI, or persisted sessions were added.

## Verification

```bash
cargo fmt --all
cargo check --workspace
cargo test --workspace
cargo build -p shelf-session -p shelf-cli
python3 tests/terminal_integration.py
```

The Python harness needs Linux, Bash, Cargo on PATH, and nano. It creates private
temporary discovery, runs the real manager and CLI under an outer PTY, and
cleans up processes. It uses the same authenticated GUI protocol, without
launching an iced window. Tests require permission to bind localhost sockets.

Automated coverage includes framing/size limits, authentication, registration,
permission and symlink rejection, snapshot size, atomic competing reservations,
report ownership, stale reports, stop/start races, failures, disconnect state,
and GUI Run/Stop gating (including an old idle snapshot arriving after Run).
GUI tests drive the actual App/iced task routing and a temporary SQLite database
for acceptance-only usage, rejection status, groups, search, editing, deletion,
favourites, and navigation. Session tests check private acknowledgements,
independent execution, and removal on disconnect. Panel tests cover automatic
selection fallback, no sessions, busy state, and late Stop rejection.
The PTY harness checks remote `cargo --version`, timed streaming, ANSI bytes,
busy rejection, Stop, direct input, interactive reads, resizing, nano editing,
Ctrl-C, launch-directory semantics, terminal restoration, and manager loss.

The GUI compiles and its state logic is tested. Actual dropdown interaction,
layout, Phosphor icon colors, and rendered colors in a desktop terminal still
need a manual visual check; the automated tests verify protocol discovery and escape bytes, not pixels.
