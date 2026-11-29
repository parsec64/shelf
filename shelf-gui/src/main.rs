pub mod app;
pub mod components;
pub mod constants;
pub mod data;
pub mod services;
pub mod utils;

use dotenv::dotenv;
use iced::{Font, application, window};
use iced_phosphor::{FONT_BOLD, FONT_FILL, FONT_REGULAR};

use app::App;

fn main() -> anyhow::Result<()> {
    const USAGE: &str = "Usage: shelf [terminal --name NAME | session [--parent-pipe]]";
    let mut args = std::env::args_os().skip(1);
    let Some(mode) = args.next() else {
        return Ok(run_gui()?);
    };
    match mode.to_str() {
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("terminal") => match (args.next(), args.next(), args.next()) {
            (Some(flag), Some(name), None) if flag == "--name" => {
                let name = name
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Terminal name must be valid UTF-8"))?;
                shelf_cli::run(name)
            }
            (Some(flag), None, None) if flag == "--help" => {
                println!("Usage: shelf terminal --name NAME");
                Ok(())
            }
            _ => anyhow::bail!("Usage: shelf terminal --name NAME"),
        },
        Some("session") => {
            let owned = match (args.next(), args.next()) {
                (None, None) => false,
                (Some(flag), None) if flag == "--parent-pipe" => true,
                _ => anyhow::bail!("Usage: shelf session [--parent-pipe]"),
            };
            tokio::runtime::Runtime::new()?.block_on(shelf_session::manager::run(owned))
        }
        _ => anyhow::bail!("{USAGE}"),
    }
}

fn run_gui() -> iced::Result {
    dotenv().ok();

    application(App::new, App::update, App::view)
        .window(window::Settings {
            size: iced::Size::new(1200.0, 800.0),
            minimizable: true,
            min_size: Some(iced::Size::new(700.0, 800.0)),
            ..Default::default()
        })
        .title(App::title)
        .theme(App::theme)
        .font(FONT_REGULAR)
        .font(FONT_BOLD)
        .font(FONT_FILL)
        .default_font(Font::MONOSPACE)
        .centered()
        .run()
}
