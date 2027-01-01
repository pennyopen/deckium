// SPDX-License-Identifier: MPL-2.0
mod action;
mod config;
mod device;
mod engine;
mod infobar;
mod jellyfin;
mod kwin;
mod lyrics;
mod media;
mod motion;
mod next_up;
mod plugins;
mod renderer;
mod startup;
mod update;
mod wikipedia;

use anyhow::{Result, ensure};
use std::path::Path;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|a| a == "--autostart").is_some() {
        let op = args.next().unwrap_or_default();
        let layout = args.next();
        ensure!(args.next().is_none(), "Too many arguments");
        return startup::configure(&op.to_string_lossy(), layout.as_deref().map(Path::new));
    }
    update::dispatch()?;
    if args.next_if(|a| a == "--version").is_some() {
        println!("Deckium {}", update::VERSION);
        return Ok(());
    }
    if args.next_if(|a| a == "--plugins").is_some() {
        return plugins::catalog::manage(
            &args
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        );
    }
    let probe = args.next_if(|a| a == "--probe").is_some();
    let check = args.next_if(|a| a == "--check").is_some();
    let pair = !check && args.next_if(|a| a == "--pair-jellyfin").is_some();
    let path = args.next();
    ensure!(
        args.next().is_none(),
        "Usage: deck-controller [--check | --pair-jellyfin] [panels.json]"
    );
    let panels = config::load(path.as_deref().map(Path::new))?;
    let renderer = renderer::Renderer::new(&panels)?;
    if check {
        println!(
            "Validated and rendered {} panels for Stream Deck Neo",
            panels.len()
        );
        return Ok(());
    }
    let layout = path.as_deref().map(Path::new);
    let updates = if probe || pair {
        update::Updates::default()
    } else {
        update::Updates::start(layout)
    };
    device::run(&panels, &renderer, pair, probe, &updates)?;
    let ready = updates.state.lock().unwrap().ready.take();
    if let Some(v) = ready {
        update::restart(&v, layout)?;
    }
    Ok(())
}
