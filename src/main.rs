use std::io::{self, Write};
use std::process;

use anyhow::Result;
use clap::Parser;
use niri_display_manager::cli::{print_error, run_command, Cli, Command};
use niri_display_manager::core::Core;
use niri_display_manager::tui::{App, ColorChoice, Palette, PaletteKind};

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        print_error(&e);
        process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let color = cli.color;
    let palette = cli.palette;
    match cli.command {
        None | Some(Command::Tui) => run_tui(color, palette),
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

fn run_tui(color: Option<ColorChoice>, palette: Option<PaletteKind>) -> Result<()> {
    // Forced color must also clear NO_COLOR before any crossterm output:
    // crossterm memoizes its own NO_COLOR gate on first use and would
    // silently strip fg/bg codes the palette asked for.
    let choice = color.unwrap_or(ColorChoice::Auto);
    let env: std::collections::HashMap<String, String> = std::env::vars().collect();
    if choice.is_always(&env) {
        std::env::remove_var("NO_COLOR");
    }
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

    let mut app = App::new(core, Palette::detect_with(color, palette))?;
    app.run()
}
