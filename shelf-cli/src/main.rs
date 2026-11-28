//! Shelf's interactive CLI: control messages use TCP; terminal output stays local.
mod execution;
mod network;
mod prompt;
mod terminal;

use anyhow::ensure;
use execution::Execution;
use network::Network;
use prompt::prompt;
use shelf_session::{ClientId, ClientMessage, Outcome, Role, ServerMessage};
use std::{
    env,
    io::{self, IsTerminal, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use terminal::RawTerminal;

fn main() -> anyhow::Result<()> {
    let mut args = env::args().skip(1);
    let name = match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--name"), Some(name), None) => name,
        (Some("--help"), None, None) => {
            println!(
                "Usage: shelf-cli --name Development\nLinux / Bash. Start shelf-session first. Type exit or press Ctrl-D at an empty prompt to quit."
            );
            return Ok(());
        }
        _ => anyhow::bail!("Usage: shelf-cli --name Development"),
    };
    ensure!(
        !name.trim().is_empty()
            && name.len() <= shelf_session::MAX_NAME
            && !name.chars().any(char::is_control),
        "Name must be printable and 1–80 bytes"
    );
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Run shelf-cli inside a terminal emulator"
    );
    let id = ClientId::new();
    let cwd = env::current_dir()?;
    let network = Network::start(Role::Terminal {
        id,
        name: name.clone(),
        shell: "bash".into(),
    })?;
    let quit = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        signal_hook::flag::register(signal, quit.clone())?;
    }
    println!("Shelf Terminal Client\n\nWindow: {name}\nShell: bash\n");
    let raw = RawTerminal::new()?;
    // Declared after the terminal guard so children are killed before restoration.
    let mut active: Option<Execution> = None;
    let mut line = Vec::new();
    let mut pending = false;
    prompt(&name, &cwd, &line)?;
    while !quit.load(Ordering::SeqCst) {
        if network.closed.load(Ordering::SeqCst) {
            anyhow::bail!("Session manager disconnected; active command terminated");
        }
        while let Ok(message) = network.incoming.try_recv() {
            match message {
                ServerMessage::Execute {
                    execution_id,
                    command,
                } => {
                    ensure!(active.is_none(), "Manager sent overlapping executions");
                    pending = false;
                    print!(
                        "\r\n[Shelf] {}\r\n",
                        command
                            .chars()
                            .filter(|c| !c.is_control())
                            .collect::<String>()
                    );
                    io::stdout().flush()?;
                    match Execution::spawn(execution_id, &command, &cwd) {
                        Ok(execution) => {
                            active = Some(execution);
                            network.send(ClientMessage::Started { execution_id })?;
                        }
                        Err(error) => {
                            let error: String = error
                                .to_string()
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(120)
                                .collect();
                            eprint!("Could not start command: {error}\r\n");
                            network.send(ClientMessage::Finished {
                                outcome: Outcome {
                                    execution_id,
                                    exit_code: None,
                                    error: Some(error),
                                },
                            })?;
                            prompt(&name, &cwd, &line)?;
                        }
                    }
                }
                ServerMessage::Stop { execution_id } => {
                    if let Some(execution) = &mut active
                        && execution.id == execution_id
                    {
                        execution.kill_group();
                    }
                }
                ServerMessage::Error { message } => {
                    pending = false;
                    eprint!("\r\nShelf: {message}\r\n");
                    if active.is_none() {
                        prompt(&name, &cwd, &line)?;
                    }
                }
                _ => (),
            }
        }
        if let Some(execution) = &mut active {
            let result = execution.pump();
            if !matches!(result, Ok(None)) {
                let execution_id = execution.id;
                let (exit_code, error) = match result {
                    Ok(code) => (code, None),
                    Err(error) => (
                        None,
                        Some(
                            error
                                .to_string()
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(120)
                                .collect(),
                        ),
                    ),
                };
                drop(active.take());
                // Restore terminal modes even when a program failed or was stopped.
                raw.restore();
                raw.enable()?;
                print!(
                    "\x1b[0m\x1b[?25h\x1b[?1049l\r\n[exit: {}]\r\n",
                    exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "failed".into())
                );
                network.send(ClientMessage::Finished {
                    outcome: Outcome {
                        execution_id,
                        exit_code,
                        error,
                    },
                })?;
                prompt(&name, &cwd, &line)?;
            }
        }
        let mut poll = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll, 1, 20) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(io::Error::last_os_error().into());
        }
        if poll.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            break;
        }
        if ready > 0 && poll.revents & libc::POLLIN != 0 {
            let mut bytes = [0u8; 4096];
            let count = unsafe { libc::read(0, bytes.as_mut_ptr().cast(), bytes.len()) };
            if count == 0 {
                break;
            }
            if count < 0 {
                continue;
            }
            if let Some(execution) = &mut active {
                execution.input(&bytes[..count as usize]);
            } else if !pending {
                for byte in &bytes[..count as usize] {
                    match *byte {
                        3 => {
                            line.clear();
                            print!("^C\r\n");
                            prompt(&name, &cwd, &line)?;
                        }
                        4 if line.is_empty() => {
                            quit.store(true, Ordering::SeqCst);
                            break;
                        }
                        8 | 127 => {
                            if line.pop().is_some() {
                                while !line.is_empty() && std::str::from_utf8(&line).is_err() {
                                    line.pop();
                                }
                                print!("\x08 \x08");
                            }
                        }
                        b'\r' | b'\n' => {
                            print!("\r\n");
                            let command = String::from_utf8_lossy(&line).into_owned();
                            line.clear();
                            // Exit the frontend itself, using the same cleanup as Ctrl-D.
                            // Sending this to a fresh Bash would only exit that command.
                            if command.trim() == "exit" {
                                quit.store(true, Ordering::SeqCst);
                                break;
                            }
                            if command.trim() == "clear" {
                                // Erase the screen and scrollback, then home the cursor.
                                print!("\x1b[2J\x1b[3J\x1b[H");
                                prompt(&name, &cwd, &line)?;
                                break;
                            }
                            if !command.trim().is_empty() {
                                network.send(ClientMessage::Execute {
                                    terminal_id: id,
                                    command,
                                })?;
                                pending = true;
                            } else {
                                prompt(&name, &cwd, &line)?;
                            }
                            break;
                        }
                        byte if byte >= 32 && line.len() < shelf_session::MAX_COMMAND => {
                            line.push(byte);
                            io::stdout().write_all(&[byte])?;
                        }
                        _ => (),
                    }
                }
                io::stdout().flush()?;
            }
        }
    }
    drop(active);
    network.send(ClientMessage::Unregister)?;
    Ok(())
}
