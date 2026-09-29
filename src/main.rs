use anyhow::Result;
use std::process;

use niri_display_manager::config::NiriConfig;
use niri_display_manager::tui::App;

fn check_niri() -> bool {
    std::process::Command::new("niri")
        .args(["msg", "--json", "outputs"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e:#}");
        process::exit(1);
    }
}

fn run() -> Result<()> {
    if !check_niri() {
        eprintln!("niri is not running or 'niri msg --json outputs' failed.");
        eprintln!("Make sure niri is running and you're inside a niri session.");
        process::exit(1);
    }

    let config = NiriConfig::new();
    if !config.path().exists() {
        eprintln!("niri config not found at: {}", config.path().display());
        eprintln!("Set $NIRI_CONFIG to point to your config file.");
        process::exit(1);
    }

    let mut app = App::new()?;
    app.run()
}
