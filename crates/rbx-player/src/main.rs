use anyhow::{bail, Result};
use rook_client::{place_name, Setup, Start};
use rook_content::Resolver;
use rook_engine::settings;
use rook_scene::Installed;
use std::path::PathBuf;
use std::sync::Arc;
use rook_client::window::winit::event_loop::EventLoop;

fn main() -> Result<()> {
    let mut place = None;
    let mut run_mode = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--run" => run_mode = true,
            "--help" | "-h" => {
                println!("Rustblox Player (Rook engine)\nUsage: rustblox-player [--run] [PLACE.rbxl|PLACE.rbxlx]");
                return Ok(());
            }
            _ if arg.starts_with('-') => bail!("unknown argument: {arg}"),
            _ if place.is_none() => place = Some(PathBuf::from(arg)),
            _ => bail!("only one place file may be opened"),
        }
    }
    let place = place.unwrap_or_else(|| PathBuf::from("game.rbxl"));
    let content = Arc::new(Resolver::new(settings::content_config(true)));
    let install = Installed::find(&content);
    let setup = Setup {
        play: !run_mode,
        content,
        script: None,
        client_script: None,
        wait_for_sounds: false,
        // The game viewport intentionally omits Roblox's in-game topbar overlay.
        core_scripts: None,
        user_settings: None,
    };
    let options = rook_client::window::Options {
        place: place.clone(),
        start: Start::default(),
        framerate_cap: None,
        frame_times: false,
        volume: None,
    };

    println!("Opening {} with the Rook engine", place_name(&place));
    rook_client::window::run(EventLoop::new()?, options, setup, install)?;
    Ok(())
}
