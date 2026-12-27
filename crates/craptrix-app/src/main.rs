mod clock;
mod editor;
mod engine;
mod monitor;
mod output;
mod show;

use std::{
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use craptrix_gpu::GpuContext;

use crate::show::{Overrides, Show, Watcher};

/// Maps live video onto light fixtures.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the Syphon and NDI senders that can be seen
    List,
    /// Check a project and show where every fixture is addressed
    Check {
        project: PathBuf,
        /// Print the addresses as CSV
        #[arg(long)]
        csv: bool,
    },
    /// Run a project, reloading it whenever it is saved
    Run {
        project: PathBuf,
        /// Replace every source with the built-in moving test pattern
        #[arg(long)]
        pattern: bool,
        /// Send everything to this address instead of the project's nodes
        #[arg(long)]
        to: Option<IpAddr>,
    },
    /// Open a project in the editor, with the show running, or start a new one
    Edit {
        project: PathBuf,
        /// Start with the output to the lights turned off
        #[arg(long)]
        offline: bool,
    },
    /// Show incoming Art-Net and sACN as colours in this terminal
    Monitor {
        /// Draw this project's fixtures in place, instead of raw RGB channels
        project: Option<PathBuf>,
        /// Expect what `run --to` sends, whatever the project's nodes are
        #[arg(long)]
        ignore_nodes: bool,
        /// Width of the drawing, in characters
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(10..=1000))]
        width: u16,
        /// This computer's address on the network to listen to; the default only
        /// hears this machine
        #[arg(long, default_value = "127.0.0.1")]
        listen: Ipv4Addr,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::List => list(),
        Command::Check { project, csv } => check(project, csv),
        Command::Run {
            project,
            pattern,
            to,
        } => run(project, Overrides { pattern, to }),
        Command::Edit { project, offline } => edit(&project, !offline),
        Command::Monitor {
            project,
            ignore_nodes,
            width,
            listen,
        } => {
            let overrides = Overrides {
                to: ignore_nodes.then_some(listen.into()),
                ..Default::default()
            };
            let patch = match project {
                None => None,
                Some(path) => Some(Watcher::new(path, overrides).load()?.patch),
            };
            monitor::run(listen, patch.as_deref(), width as usize)
        }
    }
}

fn check(project: PathBuf, csv: bool) -> Result<()> {
    let show = Watcher::new(project, Overrides::default()).load()?;
    if csv {
        show.print_csv();
    } else {
        show.print_table();
        println!();
        show.print_summary();
    }
    Ok(())
}

fn edit(project: &Path, output: bool) -> Result<()> {
    clock::keep_awake();
    start_discovery();
    let quit = Arc::new(AtomicBool::new(false));
    let signal = quit.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    editor::run(project, output, quit)
}

fn run(project: PathBuf, overrides: Overrides) -> Result<()> {
    let mut watcher = Watcher::new(project, overrides);
    let show = watcher.load()?;
    show.print_summary();
    println!("Save the project to update it. Ctrl-C to stop.");
    let fps = show.fps;

    let gpu = GpuContext::headless()?;
    clock::keep_awake();
    start_discovery();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let (updates, inbox) = mpsc::channel::<Show>();
    let engine = thread::Builder::new()
        .name("engine".into())
        .spawn(move || {
            let shared = engine::Shared::new(&show, false);
            engine::run(&gpu, show, &inbox, &shared, &stop)
        })?;

    // The main thread has to keep running the OS event loop for Syphon.
    while !engine.is_finished() {
        run_main_loop(Duration::from_millis(250));
        match watcher.reload_if_changed() {
            None => {}
            Some(Ok(show)) => {
                println!("Reloaded.");
                show.print_summary();
                if show.fps != fps {
                    println!("The new frame rate takes effect after a restart.");
                }
                // Fails only if the engine has stopped, which ends the loop.
                let _ = updates.send(show);
            }
            Some(Err(e)) => eprintln!("{e:#}\nStill running the previous version."),
        }
    }
    engine
        .join()
        .map_err(|_| anyhow::anyhow!("the engine crashed"))?
        .context("the engine stopped")
}

use craptrix_source::ndi;
#[cfg(target_os = "macos")]
use craptrix_source::syphon::run_main_loop;

#[cfg(not(target_os = "macos"))]
fn run_main_loop(duration: Duration) {
    thread::sleep(duration);
}

/// Starts looking for senders from the thread that will hear the replies.
fn start_discovery() {
    #[cfg(target_os = "macos")]
    craptrix_source::syphon::servers();
}

fn list() -> Result<()> {
    // Both kinds of sender take a moment to answer, NDI's rather longer.
    start_discovery();
    let ndi = ndi::senders();
    let wait = if ndi.is_ok() { 2000 } else { 500 };
    run_main_loop(Duration::from_millis(wait));

    #[cfg(target_os = "macos")]
    {
        let found = craptrix_source::syphon::servers();
        if found.is_empty() {
            println!("No Syphon senders are running.");
        }
        for server in found {
            println!("Syphon: {:?} from {:?}", server.name, server.app_name);
        }
    }
    match ndi.and_then(|_| ndi::senders()) {
        Ok(found) if found.is_empty() => println!("No NDI senders were found."),
        Ok(found) => found.iter().for_each(|name| println!("NDI: {name:?}")),
        Err(e) => println!("{e}"),
    }
    Ok(())
}
