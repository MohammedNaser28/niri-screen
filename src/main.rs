use std::io::{self, Write};
use std::process;

use anyhow::Result;
use clap::Parser;
use niri_display_manager::cli::{print_error, run_command, Cli, Command};
use niri_display_manager::core::Core;
use niri_display_manager::tui::{App, Palette};

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        print_error(&e);
        process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        None | Some(Command::Tui) => run_tui(),
        Some(command) => {
            let mut core = Core::load_default().map_err(|e| {
                anyhow::anyhow!("niri is not running or failed to report outputs: {e:#}")
            })?;
            let stdout = io::stdout();
            let mut handle = stdout.lock();
            run_command(command, &mut core, &mut handle)?;
            handle.flush()?;
            Ok(())
        }
    }
}

fn run_tui() -> Result<()> {
    let core = match Core::load_default() {
        Ok(core) => core,
        Err(e) => {
            eprintln!("error: niri is not running or failed to report outputs: {e:#}");
            eprintln!("Make sure niri is running and you're inside a niri session.");
            process::exit(1);
        }
    };

    if !core.store().root().exists() {
        eprintln!(
            "error: niri config not found at: {}",
            core.store().root().display()
        );
        eprintln!("Set $NIRI_CONFIG to point to your config file.");
        process::exit(1);
    }

    let mut app = App::new(core, Palette::detect())?;
    app.run()
}
