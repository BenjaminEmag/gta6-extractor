//! The command line: what to extract, and how.

use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};

/// One kind of thing the tool can extract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Clothes,
    Hair,
    Designs,
    Bodies,
    Weapons,
    Vehicles,
    Models,
}

impl What {
    pub const ALL: [What; 7] = [
        What::Clothes,
        What::Hair,
        What::Designs,
        What::Bodies,
        What::Weapons,
        What::Vehicles,
        What::Models,
    ];

    pub fn name(self) -> &'static str {
        match self {
            What::Clothes => "clothes",
            What::Hair => "hair",
            What::Designs => "designs",
            What::Bodies => "bodies",
            What::Weapons => "weapons",
            What::Vehicles => "vehicles",
            What::Models => "models",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            What::Clothes => "every garment Jason and Lucia can wear, one 3D model (.glb) each",
            What::Hair => "their hairstyles, beards, brows and lashes, as 3D models",
            What::Designs => "tattoos, makeup and clothing prints, as pictures (.png)",
            What::Bodies => "Jason and Lucia in their first outfit, with the whole body",
            What::Weapons => "weapons with their default parts, as 3D models",
            What::Vehicles => "vehicles with wheels, as 3D models",
            What::Models => "any other model by name: props, buildings, characters (use --match)",
        }
    }

    /// `true` when it was checked on the game and gives good files; `false` when it works but has known gaps.
    pub fn working(self) -> bool {
        matches!(self, What::Clothes | What::Hair | What::Designs | What::Bodies)
    }

    /// Whether `--only jason|lucia` means anything for it.
    pub fn per_person(self) -> bool {
        matches!(self, What::Clothes | What::Hair | What::Bodies)
    }

    pub fn parse(word: &str) -> Option<What> {
        What::ALL.into_iter().find(|what| {
            what.name() == word || (word.len() > 3 && what.name().trim_end_matches('s') == word.trim_end_matches('s'))
        })
    }
}

/// The 3D file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Glb,
    /// GLB, plus a Wavefront OBJ and MTL beside each one.
    Obj,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub list: bool,
    pub what: Vec<What>,
    pub game: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub dry_run: bool,
    pub name: Option<String>,
    pub limit: Option<usize>,
    pub only: Option<String>,
    /// Largest side of a picture in pixels; 0 keeps them as they are.
    pub textures: u32,
    pub format: Format,
    pub threads: Option<usize>,
    pub quiet: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            list: false,
            what: Vec::new(),
            game: None,
            out: None,
            dry_run: false,
            name: None,
            limit: None,
            only: None,
            textures: 1024,
            format: Format::Glb,
            threads: None,
            quiet: false,
        }
    }
}

pub enum Command {
    Run(Options),
    Help,
    Version,
}

pub fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Command> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let arg = arg
            .into_string()
            .map_err(|arg| anyhow::anyhow!("{} is not valid text", arg.to_string_lossy()))?;
        let mut value = || -> Result<String> {
            let value = args.next().with_context(|| format!("{arg} needs a value after it"))?;
            value
                .into_string()
                .map_err(|value| anyhow::anyhow!("{} is not valid text", value.to_string_lossy()))
        };
        let number = |text: String, what: &str| -> Result<usize> {
            text.trim()
                .parse()
                .with_context(|| format!("{what} needs a whole number, not \"{text}\""))
        };
        match arg.as_str() {
            "-h" | "--help" | "help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--game" | "-g" => options.game = Some(PathBuf::from(value()?)),
            "--out" | "-o" => options.out = Some(PathBuf::from(value()?)),
            "--dry-run" | "-n" => options.dry_run = true,
            "--match" | "-m" => options.name = Some(value()?.to_lowercase()),
            "--limit" => options.limit = Some(number(value()?, "--limit")?),
            "--only" => {
                let who = value()?.to_lowercase();
                ensure!(
                    matches!(who.as_str(), "jason" | "lucia"),
                    "--only takes jason or lucia, not \"{who}\""
                );
                options.only = Some(who);
            }
            "--textures" => {
                let pixels = number(value()?, "--textures")?;
                ensure!(
                    pixels == 0 || (16..=16384).contains(&pixels),
                    "--textures takes 0 (full size) or 16 to 16384"
                );
                options.textures = pixels as u32;
            }
            "--format" => {
                options.format = match value()?.to_lowercase().as_str() {
                    "glb" => Format::Glb,
                    "obj" => Format::Obj,
                    other => bail!("--format takes glb or obj, not \"{other}\""),
                }
            }
            "--threads" => {
                let threads = number(value()?, "--threads")?;
                ensure!(threads > 0, "--threads needs at least 1");
                options.threads = Some(threads);
            }
            "--quiet" | "-q" => options.quiet = true,
            "list" if options.what.is_empty() && !options.list => options.list = true,
            "all" => options.what.extend(What::ALL),
            flag if flag.starts_with('-') => bail!("unknown option {flag} (see gta6-extract --help)"),
            word => match What::parse(&word.to_lowercase()) {
                Some(what) => options.what.push(what),
                None => bail!(
                    "\"{word}\" is not something this tool extracts. Choose from: {}",
                    What::ALL.map(What::name).join(", ")
                ),
            },
        }
    }
    options.what.sort();
    options.what.dedup();
    if !options.list {
        ensure!(
            !options.what.is_empty(),
            "say what to extract, for example: gta6-extract clothes --out <folder>"
        );
    }
    if options.list && options.what.is_empty() {
        options.what = What::ALL.to_vec();
    }
    Ok(Command::Run(options))
}

pub fn help() -> String {
    let mut text = String::from(
        "gta6-extract: extracts things from your own copy of GTA VI. It only reads the game folder and never
decrypts anything: what the game keeps encrypted is skipped.

Run it without anything after it (or double-click it) for a simple menu.

Usage:
  gta6-extract <what...> [--game <folder>] [--out <folder>] [options]
  gta6-extract list [<what...>] [--game <folder>] [options]

What (several can be given; \"all\" means all of them):
",
    );
    for what in What::ALL {
        let state = if what.working() { "working" } else { "experimental" };
        text.push_str(&format!("  {:<10} {:<13} {}\n", what.name(), state, what.about()));
    }
    text.push_str(
        "
Options:
  --game <folder>     the game folder (the one with packs.rpf); looked for in the usual places when left out
  --out <folder>      where to save (default: gta6-export in the current folder); never inside the game folder
  --match <text>      only items whose name contains this text
  --limit <n>         at most n items of each kind (and of each person)
  --only jason|lucia  clothes, hair and bodies of one person only
  --textures <pixels> largest side of a picture, 0 for full size (default 1024)
  --format glb|obj    3D format; obj also writes a .obj and .mtl beside each .glb (default glb)
  --threads <n>       how many threads to use (default: all)
  --dry-run           show what would be extracted and how much, without writing it
  --quiet             print only problems and the summary
  --help, --version

Examples:
  gta6-extract clothes --game \"E:\\Games\\GTA VI\" --out E:\\gta6-export
  gta6-extract clothes hair --only lucia --match jacket --limit 5
  gta6-extract designs --textures 0
  gta6-extract weapons --match pistol --format obj
  gta6-extract list vehicles
  gta6-extract all --dry-run

A first run reads the game's archives into an index in <out>/work, which takes minutes (levels.rpf, which
holds vehicles and most models, takes the longest). Later runs reuse it. A stopped run goes on where it
stopped when started again with the same --out.

Exit codes: 0 done, 1 stopped by an error, 2 wrong command line, 3 done but some items failed (listed in
<out>/failed.txt).

What you extract stays yours to look at: do not share it. See README.md.
",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Options> {
        match parse(line.split_whitespace().map(Into::into))? {
            Command::Run(options) => Ok(options),
            _ => bail!("not a run"),
        }
    }

    #[test]
    fn reads_categories_and_options() {
        let options = run("hair clothes --only Lucia --match JACKET --limit 3 --textures 0 --format obj").unwrap();
        assert_eq!(options.what, vec![What::Clothes, What::Hair]);
        assert_eq!(options.only.as_deref(), Some("lucia"));
        assert_eq!(options.name.as_deref(), Some("jacket"));
        assert_eq!(
            (options.limit, options.textures, options.format),
            (Some(3), 0, Format::Obj)
        );
    }

    #[test]
    fn list_without_categories_means_all() {
        let options = run("list").unwrap();
        assert!(options.list);
        assert_eq!(options.what.len(), What::ALL.len());
    }

    #[test]
    fn singular_names_are_understood() {
        assert_eq!(What::parse("vehicle"), Some(What::Vehicles));
        assert_eq!(What::parse("model"), Some(What::Models));
        assert_eq!(What::parse("scripts"), None);
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        assert!(run("music").is_err());
        assert!(run("clothes --only franklin").is_err());
        assert!(run("clothes --textures 3").is_err());
        assert!(run("clothes --bogus").is_err());
        assert!(run("--limit 2").is_err());
    }
}
