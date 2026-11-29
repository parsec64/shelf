fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--name"), Some(name), None) => shelf_cli::run(name),
        (Some("--help"), None, None) => {
            println!(
                "Usage: shelf-cli --name Development\nLinux / Bash. Start shelf-session first. Type exit or press Ctrl-D at an empty prompt to quit."
            );
            Ok(())
        }
        _ => anyhow::bail!("Usage: shelf-cli --name Development"),
    }
}
