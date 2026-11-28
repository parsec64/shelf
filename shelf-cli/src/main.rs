// Shelf's interactive CLI: control messages use TCP; terminal output stays local.

mod execution;
mod network;
mod prompt;
mod terminal;

use anyhow::ensure;
use execution::Execution;
use network::SessionConnection;
use prompt::{backspace, draw_prompt, prompt_prefix};
use shelf_session::{ClientId, ClientMessage, Outcome, Role, ServerMessage};
use std::{
    env,
    io::{self, IsTerminal, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use terminal::{RawTerminal, color};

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

    let client_id = ClientId::new();
    let cwd = env::current_dir()?;
    let prefix = prompt_prefix(&name, &cwd);
    let connection = SessionConnection::connect(Role::Terminal {
        id: client_id,
        name: name.clone(),
        shell: "bash".into(),
    })?;

    let quit = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        signal_hook::flag::register(signal, quit.clone())?;
    }

    println!(
        r#"{accent}  __  __     __________
 |  ||  |   | >_       |   S H E L F
 |  ||  |   |__________|   terminal client
 |__||__|      _|__|_
========================{reset}
 Window: {name}  /  Shell: bash
"#,
        accent = color::ACCENT,
        reset = color::DEFAULT,
    );
    let raw_terminal = RawTerminal::new()?;

    // Declared after the terminal guard so children are killed before restoration.
    let mut active_execution: Option<Execution> = None;
    let mut line = Vec::new();
    let mut awaiting_reservation = false;
    draw_prompt(&prefix, &line)?;

    while !quit.load(Ordering::SeqCst) {
        if connection.closed.load(Ordering::SeqCst) {
            anyhow::bail!("Session manager disconnected; active command terminated");
        }

        // Both typed and dashboard commands start here once the manager reserves this terminal.
        while let Ok(message) = connection.incoming.try_recv() {
            match message {
                ServerMessage::Execute {
                    execution_id,
                    command,
                } => {
                    ensure!(
                        active_execution.is_none(),
                        "Manager sent overlapping executions"
                    );
                    awaiting_reservation = false;
                    print!(
                        "\r\n{}[Shelf]{} {}\r\n",
                        color::ACCENT,
                        color::DEFAULT,
                        command
                            .chars()
                            .filter(|c| !c.is_control())
                            .collect::<String>()
                    );
                    io::stdout().flush()?;

                    match Execution::spawn(execution_id, &command, &cwd) {
                        Ok(execution) => {
                            active_execution = Some(execution);
                            connection.send(ClientMessage::Started { execution_id })?;
                        }
                        Err(error) => {
                            let error = execution_error_message(&error);
                            eprint!(
                                "{}Could not start command:{} {error}\r\n",
                                color::ERROR,
                                color::DEFAULT
                            );
                            connection.send(ClientMessage::Finished {
                                outcome: Outcome {
                                    execution_id,
                                    exit_code: None,
                                    error: Some(error),
                                },
                            })?;
                            draw_prompt(&prefix, &line)?;
                        }
                    }
                }
                ServerMessage::Stop { execution_id } => {
                    if let Some(execution) = &mut active_execution
                        && execution.id == execution_id
                    {
                        execution.kill_process_group();
                    }
                }
                ServerMessage::Error { message } => {
                    awaiting_reservation = false;
                    eprint!("\r\n{}Shelf:{} {message}\r\n", color::ERROR, color::DEFAULT);
                    if active_execution.is_none() {
                        draw_prompt(&prefix, &line)?;
                    }
                }
                _ => (),
            }
        }

        if let Some(execution) = &mut active_execution {
            let result = execution.poll_io();
            if !matches!(result, Ok(None)) {
                let execution_id = execution.id;
                let (exit_code, error) = match result {
                    Ok(code) => (code, None),
                    Err(error) => (None, Some(execution_error_message(&error))),
                };

                drop(active_execution.take());
                // Restore terminal modes even when a program failed or was stopped.
                raw_terminal.restore();
                raw_terminal.enable()?;
                let status_color = if exit_code == Some(0) {
                    color::SUCCESS
                } else {
                    color::ERROR
                };
                print!(
                    "\x1b[0m\x1b[?25h\r\n{status_color}[exit: {}]{}\r\n",
                    exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "failed".into()),
                    color::DEFAULT
                );
                connection.send(ClientMessage::Finished {
                    outcome: Outcome {
                        execution_id,
                        exit_code,
                        error,
                    },
                })?;
                draw_prompt(&prefix, &line)?;
            }
        }

        // Bound the stdin wait so manager events and child output are serviced while the user is idle.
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

            // A running child handles its own keystrokes. The idle prompt handles line editing.
            if let Some(execution) = &mut active_execution {
                execution.queue_input(&bytes[..count as usize]);
            } else if !awaiting_reservation {
                for byte in &bytes[..count as usize] {
                    match *byte {
                        3 => {
                            // Ctrl-C
                            line.clear();
                            print!("^C\r\n");
                            draw_prompt(&prefix, &line)?;
                        }
                        4 if line.is_empty() => {
                            // Ctrl-D
                            quit.store(true, Ordering::SeqCst);
                            break;
                        }
                        8 | 127 => {
                            // Backspace or DEL
                            backspace(
                                &mut io::stdout().lock(),
                                &prefix,
                                &mut line,
                                terminal::terminal_size(),
                            )?;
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
                                draw_prompt(&prefix, &line)?;
                                break;
                            }
                            if !command.trim().is_empty() {
                                connection.send(ClientMessage::Execute {
                                    terminal_id: client_id,
                                    command,
                                })?;
                                awaiting_reservation = true;
                            } else {
                                draw_prompt(&prefix, &line)?;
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

    drop(active_execution);
    connection.send(ClientMessage::Unregister)?;
    Ok(())
}

// Execution failures are displayed in the CLI and forwarded to the manager.
fn execution_error_message(error: &anyhow::Error) -> String {
    error
        .to_string()
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}
