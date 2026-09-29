use anyhow::Result;
use std::process;

use niri_display_manager::core::Core;
use niri_display_manager::tui::App;

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e:#}");
        process::exit(1);
    }
}

fn run() -> Result<()> {
    let core = match Core::load_default() {
        Ok(core) => core,
        Err(e) => {
            eprintln!("niri is not running or failed to report outputs: {e:#}");
            eprintln!("Make sure niri is running and you're inside a niri session.");
            process::exit(1);
        }
    };

    if !core.store().root().exists() {
        eprintln!(
            "niri config not found at: {}",
            core.store().root().display()
        );
        eprintln!("Set $NIRI_CONFIG to point to your config file.");
        process::exit(1);
    }

    let mut app = App::new(core)?;
    app.run()
}
