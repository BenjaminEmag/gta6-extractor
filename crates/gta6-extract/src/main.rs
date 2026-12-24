//! gta6-extract: extracts clothes, hair, designs and models from your own copy of GTA VI.
//!
//! Without arguments it asks what to do in a numbered menu (for a double-click); with them it is a plain command
//! line tool. The game folder is only read, and nothing encrypted is read at all.

mod game;
mod menu;
mod obj;
mod options;
mod run;

use std::io::{BufRead, IsTerminal};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use options::{Command, Options};
use run::{Job, Progress, Tally};

/// Exit codes.
const STOPPED: i32 = 1;
const USAGE: i32 = 2;
const SOME_FAILED: i32 = 3;

/// Runs `options`: lists, counts or exports. Returns the exit code.
pub fn execute(options: &Options, menu: bool) -> Result<i32> {
    if let Some(threads) = options.threads {
        let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global();
    }
    let progress = Progress::new(options.quiet);
    let game = match &options.game {
        Some(given) => game::resolve(given)?,
        None => {
            progress.line("Looking for the game...");
            match game::search() {
                Some(found) => found,
                None => bail!("the game was not found in the usual places: give its folder with --game <folder>"),
            }
        }
    };
    let out = std::path::absolute(options.out.clone().unwrap_or_else(|| PathBuf::from("gta6-export")))?;
    game::check_out(&game, &out)?;
    progress.line(&format!("Game:   {}\nOutput: {}", game.display(), out.display()));
    std::fs::create_dir_all(out.join("work").join("index"))?;
    let job = Job {
        game: &game,
        out: &out,
        work: out.join("work"),
        options,
        progress: &progress,
    };
    job.prepare()?;

    if options.list || options.dry_run {
        let (mut megabytes, mut seconds) = (0.0, 0.0);
        for &what in &options.what {
            match job.list(what) {
                Ok(names) => {
                    if options.list {
                        println!("# {} ({})", what.name(), names.len());
                        for name in &names {
                            println!("{name}");
                        }
                    } else {
                        let (size, time) = run::estimate(names.len(), what, options.textures);
                        megabytes += size;
                        seconds += time;
                        println!(
                            "{:<10} {:>6} items, {}",
                            what.name(),
                            names.len(),
                            run::words(size, time)
                        );
                    }
                }
                Err(error) => println!("{:<10} cannot be listed: {error:#}", what.name()),
            }
        }
        if options.dry_run {
            println!(
                "All together {}. Nothing was written but the index in {}.",
                run::words(megabytes, seconds),
                out.join("work").display()
            );
        }
        return Ok(0);
    }

    let started = std::time::Instant::now();
    let mut tally = Tally::default();
    for &what in &options.what {
        if let Err(error) = job.export(what, &mut tally) {
            tally.failed.push(format!("{}: {error:#}", what.name()));
            progress.line(&format!("{} stopped: {error:#}", what.name()));
        }
    }
    let log = out.join("failed.txt");
    if tally.failed.is_empty() {
        let _ = std::fs::remove_file(&log);
    } else {
        std::fs::write(&log, tally.failed.join("\n"))?;
    }
    println!(
        "Done in {:.0} minutes: {} written, {} already there, {} problems{}.",
        started.elapsed().as_secs_f64() / 60.0,
        tally.written,
        tally.kept,
        tally.failed.len(),
        if tally.failed.is_empty() {
            String::new()
        } else {
            format!(" (listed in {})", log.display())
        }
    );
    if menu {
        println!("Your files are in {}", out.display());
    }
    if tally.written + tally.kept == 0 {
        bail!("nothing was extracted");
    }
    Ok(if tally.failed.is_empty() { 0 } else { SOME_FAILED })
}

fn wait_for_enter() {
    println!("\nPress Enter to close.");
    let _ = std::io::stdin().lock().read_line(&mut String::new());
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // No arguments: probably a double-click; the window must stay open to be read.
    if args.is_empty() {
        let code = if std::io::stdin().is_terminal() {
            match menu::run() {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("\nStopped: {error:#}");
                    STOPPED
                }
            }
        } else {
            eprintln!("{}", options::help());
            USAGE
        };
        if std::io::stdin().is_terminal() {
            wait_for_enter();
        }
        std::process::exit(code);
    }
    let code = match options::parse(args) {
        Ok(Command::Help) => {
            print!("{}", options::help());
            0
        }
        Ok(Command::Version) => {
            println!("gta6-extract {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Ok(Command::Run(options)) => match execute(&options, false) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("\nStopped: {error:#}");
                STOPPED
            }
        },
        Err(error) => {
            eprintln!("{error:#}\nSee gta6-extract --help.");
            USAGE
        }
    };
    std::process::exit(code);
}

/// The folder a default export goes to when run from the menu: beside the program.
pub fn beside_program(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(name)
}
