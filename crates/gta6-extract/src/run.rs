//! Listing and extracting each kind of thing.

use std::collections::BTreeSet;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use openvi_formats::characters::{CHARACTER_PARTS, prepare_outfits};
use openvi_formats::clothes_export::{self, PLAYERS, Pick, Report};
use openvi_formats::hair::COLOUR_ARCHIVE;
use openvi_formats::model::VEHICLE_MODELS;
use openvi_formats::outfits::PALETTE_ARCHIVE;
use openvi_formats::{ScanPhase, scan_archive};

use crate::options::{Format, Options, What};

/// Status lines on one line of the terminal, or now and then when the output goes to a file.
#[derive(Clone)]
pub struct Progress {
    quiet: bool,
    terminal: bool,
    last: Arc<Mutex<Instant>>,
}

impl Progress {
    pub fn new(quiet: bool) -> Progress {
        Progress {
            quiet,
            terminal: std::io::stderr().is_terminal(),
            last: Arc::new(Mutex::new(Instant::now())),
        }
    }

    pub fn status(&self, text: &str) {
        if self.quiet {
            return;
        }
        let mut last = self.last.lock().unwrap_or_else(|poison| poison.into_inner());
        if self.terminal {
            let text: String = text.chars().take(78).collect();
            eprint!("\r{text:<78}");
            let _ = std::io::stderr().flush();
        } else if last.elapsed() > Duration::from_secs(10) {
            eprintln!("{text}");
            *last = Instant::now();
        }
    }

    pub fn line(&self, text: &str) {
        if self.quiet {
            return;
        }
        if self.terminal {
            eprint!("\r{:<78}\r", "");
        }
        eprintln!("{text}");
    }
}

/// What a run did, all kinds together.
#[derive(Default)]
pub struct Tally {
    pub written: usize,
    pub kept: usize,
    pub failed: Vec<String>,
}

impl Tally {
    fn add(&mut self, kind: &str, report: Report) {
        self.written += report.written;
        self.kept += report.kept;
        self.failed
            .extend(report.failed.into_iter().map(|line| format!("{kind}: {line}")));
    }
}

/// The archives each kind needs indexed first.
fn archives(what: What) -> &'static [&'static str] {
    match what {
        What::Clothes | What::Hair | What::Designs | What::Bodies => {
            &[CHARACTER_PARTS, PALETTE_ARCHIVE, COLOUR_ARCHIVE]
        }
        What::Weapons => &["data.rpf", CHARACTER_PARTS],
        What::Vehicles | What::Models => &[CHARACTER_PARTS, "data.rpf", VEHICLE_MODELS],
    }
}

pub struct Job<'a> {
    pub game: &'a Path,
    pub out: &'a Path,
    pub work: PathBuf,
    pub options: &'a Options,
    pub progress: &'a Progress,
}

impl Job<'_> {
    fn people(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        PLAYERS
            .into_iter()
            .filter(|(who, _)| self.options.only.as_deref().is_none_or(|only| only == *who))
    }

    fn pick(&self) -> Pick {
        Pick {
            name: self.options.name.clone(),
            limit: self.options.limit,
            ..Pick::default()
        }
    }

    fn wanted(&self, name: &str) -> bool {
        self.options
            .name
            .as_ref()
            .is_none_or(|text| name.to_lowercase().contains(text))
    }

    /// Indexes the archives the kinds asked for need (minutes the first time; then read back).
    pub fn prepare(&self) -> Result<()> {
        let mut done = BTreeSet::new();
        for what in &self.options.what {
            for id in archives(*what) {
                if !done.insert(*id) {
                    continue;
                }
                let path = self.game.join(id);
                if !path.is_file() {
                    self.progress
                        .line(&format!("{id} is not in the game folder: some things will be missing."));
                    continue;
                }
                let progress = self.progress.clone();
                let id_text = id.to_string();
                scan_archive(&path, id, &self.work.join("index"), move |phase, done, total| {
                    let step = match phase {
                        ScanPhase::Carving => "reading",
                        ScanPhase::Naming => "naming",
                    };
                    progress.status(&format!(
                        "Indexing {id_text}: {step} {:.0}%",
                        done as f64 * 100.0 / total.max(1) as f64
                    ));
                })
                .with_context(|| format!("cannot index {id}"))?;
            }
        }
        if self
            .options
            .what
            .iter()
            .any(|what| matches!(what, What::Clothes | What::Hair | What::Designs | What::Bodies))
        {
            let progress = self.progress.clone();
            prepare_outfits(self.game, &self.work, move |done, total| {
                progress.status(&format!("Finding which textures clothes use: {done} of {total}"))
            })?;
        }
        self.progress.line("The game is indexed.");
        Ok(())
    }

    /// The names of what `what` would write, without writing it.
    pub fn list(&self, what: What) -> Result<Vec<String>> {
        let limit = |mut names: Vec<String>| {
            names.retain(|name| self.wanted(name));
            if let Some(limit) = self.options.limit {
                names.truncate(limit);
            }
            names
        };
        Ok(match what {
            What::Clothes => {
                let mut names = Vec::new();
                for player in self.people() {
                    let jobs = clothes_export::player_jobs(self.game, &self.work, player, &self.pick())?;
                    names.extend(jobs.into_iter().map(|job| format!("{}/{}.glb", player.0, job.file)));
                }
                names
            }
            What::Hair => {
                let mut names = Vec::new();
                for player in self.people() {
                    let styles = clothes_export::player_styles(self.game, &self.work, player, &self.pick())?;
                    names.extend(
                        styles
                            .into_iter()
                            .map(|style| format!("{}/{} ({})", player.0, style.name, style.part)),
                    );
                }
                names
            }
            What::Designs => {
                let mut names = clothes_export::design_list(self.game, &self.work)?;
                if let Some(limit) = self.options.limit {
                    names.truncate(limit);
                }
                names
            }
            What::Bodies => self
                .people()
                .map(|(who, _)| format!("{who}/00_default_look.glb"))
                .collect(),
            What::Weapons => limit(self.weapons()?),
            What::Vehicles => limit(self.vehicles()?),
            What::Models => limit(
                self.resources(&["dr", "ft", "dd"])?
                    .into_iter()
                    .map(|(name, ..)| name)
                    .collect(),
            ),
        })
    }

    fn weapons(&self) -> Result<Vec<String>> {
        let weapons = openvi_formats::weapons::weapon_list(self.game, &self.work, |_, _, _, _| {})?;
        Ok(weapons.into_iter().map(|weapon| weapon.name).collect())
    }

    fn vehicles(&self) -> Result<Vec<String>> {
        let catalog = openvi_formats::catalog::vehicle_catalog(self.game, &self.work, |_, _, _, _| {})?;
        let names: BTreeSet<String> = catalog
            .vehicles
            .into_iter()
            .filter_map(|vehicle| vehicle.model)
            .collect();
        Ok(names.into_iter().collect())
    }

    /// Named resources of the RAGE types `types` in the indexed archives: (name, archive, offset), each name once.
    fn resources(&self, types: &[&str]) -> Result<Vec<(String, &'static str, u64)>> {
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        for id in [CHARACTER_PARTS, "data.rpf", PALETTE_ARCHIVE, VEHICLE_MODELS] {
            let Ok(index) = openvi_formats::index_cache::load(&self.work.join("index"), id) else {
                continue;
            };
            for entry in &index.entries {
                let (Some(name), Some(kind)) = (&entry.name, &entry.rtype) else {
                    continue;
                };
                if types.contains(&kind.as_str()) && seen.insert(name.to_lowercase()) {
                    found.push((name.clone(), id, entry.off));
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// Writes what `what` covers into the output folder.
    pub fn export(&self, what: What, tally: &mut Tally) -> Result<()> {
        let options = self.options;
        let status = |text: String| self.progress.status(&text);
        match what {
            What::Clothes | What::Bodies => {
                let mut pick = self.pick();
                if what == What::Bodies {
                    // Only the person, in the first outfit: no garments.
                    pick = Pick {
                        limit: Some(0),
                        ..Pick::default()
                    };
                }
                for player in self.people() {
                    let who = player.0;
                    status(format!("{who}: reading the wardrobe (minutes, the first time)"));
                    let body = self.out.join(who).join("00_default_look.glb");
                    let had_body = body.is_file();
                    let mut report = clothes_export::export_player(
                        self.game,
                        &self.work,
                        self.out,
                        player,
                        options.textures,
                        &pick,
                        |done, total, name| status(format!("{who}: {} of {total} {name}", (done + 1).min(total))),
                    )?;
                    // The export does not count the person.
                    if what == What::Bodies && body.is_file() {
                        report.written += usize::from(!had_body);
                        report.kept += usize::from(had_body);
                    }
                    self.progress.line(&format!(
                        "{who} {}: {} written, {} already there, {} failed",
                        what.name(),
                        report.written,
                        report.kept,
                        report.failed.len()
                    ));
                    tally.add(&format!("{who} {}", what.name()), report);
                    self.obj(&self.out.join(who), tally);
                }
            }
            What::Hair => {
                for player in self.people() {
                    let who = player.0;
                    // The scalp is painted on the default look's head: it is written first when it is missing.
                    if !self.out.join(who).join("00_default_look.glb").is_file() {
                        status(format!("{who}: the default look, for the scalp"));
                        let body = Pick {
                            limit: Some(0),
                            ..Pick::default()
                        };
                        let report = clothes_export::export_player(
                            self.game,
                            &self.work,
                            self.out,
                            player,
                            options.textures,
                            &body,
                            |_, _, _| {},
                        )?;
                        tally.failed.extend(
                            report
                                .failed
                                .into_iter()
                                .map(|line| format!("{who} default look: {line}")),
                        );
                    }
                    status(format!("{who}: finding hairstyles (minutes, the first time)"));
                    let report = clothes_export::export_styles(
                        self.game,
                        &self.work,
                        self.out,
                        player,
                        &self.pick(),
                        |done, total, name| status(format!("{who}: hairstyle {} of {total} {name}", done + 1)),
                    )?;
                    self.progress.line(&format!(
                        "{who} hair: {} written, {} already there, {} failed",
                        report.written,
                        report.kept,
                        report.failed.len()
                    ));
                    tally.add(&format!("{who} hair"), report);
                    // The short hair painted on the scalp under the styles.
                    match clothes_export::export_scalps(self.game, &self.work, self.out, who) {
                        Ok(report) => tally.add(&format!("{who} scalp"), report),
                        Err(error) => tally.failed.push(format!("{who} scalp: {error:#}")),
                    }
                    self.obj(&self.out.join(who), tally);
                }
            }
            What::Designs => {
                let report = clothes_export::export_designs(
                    self.game,
                    &self.work,
                    self.out,
                    options.textures,
                    options.limit,
                    |done, total| {
                        if done % 25 == 0 {
                            status(format!("designs: {} of {total}", done + 1))
                        }
                    },
                )?;
                self.progress.line(&format!(
                    "designs: {} written, {} failed",
                    report.written,
                    report.failed.len()
                ));
                tally.add("designs", report);
                let report = clothes_export::export_skin(
                    self.game,
                    &self.work,
                    self.out,
                    &[CHARACTER_PARTS, PALETTE_ARCHIVE, COLOUR_ARCHIVE],
                    options.limit,
                    |done, total| {
                        status(format!(
                            "tattoo and makeup pictures: dictionary {} of {total}",
                            done + 1
                        ))
                    },
                )?;
                self.progress.line(&format!(
                    "tattoo and makeup pictures by name: {} written, {} already there",
                    report.written, report.kept
                ));
                tally.add("skin pictures", report);
                let report = clothes_export::export_decorations(
                    self.game,
                    self.out,
                    options.textures,
                    options.limit,
                    |done, total| status(format!("decoration pictures: file {} of {total}", done + 1)),
                )?;
                self.progress.line(&format!(
                    "decoration pictures: {} written, {} already there",
                    report.written, report.kept
                ));
                tally.add("decorations", report);
            }
            What::Weapons => {
                let names = self.list(What::Weapons)?;
                self.each(what, &names, tally, |name| {
                    openvi_formats::weapons::weapon_glb(self.game, &self.work, name)
                })?;
            }
            What::Vehicles => {
                let names = self.list(What::Vehicles)?;
                self.each(what, &names, tally, |name| {
                    openvi_formats::model::vehicle_glb(self.game, &self.work, name, 0, |_, _, _| {})
                })?;
            }
            What::Models => {
                let mut found = self.resources(&["dr", "ft", "dd"])?;
                found.retain(|(name, ..)| self.wanted(name));
                found.truncate(options.limit.unwrap_or(usize::MAX));
                let names: Vec<String> = found.iter().map(|(name, ..)| name.clone()).collect();
                self.each(what, &names, tally, |name| {
                    let (_, archive, offset) = found.iter().find(|(found, ..)| found == name).context("not found")?;
                    openvi_formats::model::model_glb(self.game, &self.work, archive, *offset)
                })?;
            }
        }
        Ok(())
    }

    /// Makes each of `names` with `make` (a GLB in the work folder) and packs it into `<out>/<what>`.
    fn each(
        &self,
        what: What,
        names: &[String],
        tally: &mut Tally,
        make: impl Fn(&str) -> Result<PathBuf>,
    ) -> Result<()> {
        let folder = self.out.join(what.name());
        std::fs::create_dir_all(&folder)?;
        let (mut written, mut kept, mut failed) = (0, 0, 0);
        for (at, name) in names.iter().enumerate() {
            self.progress
                .status(&format!("{}: {} of {} {name}", what.name(), at + 1, names.len()));
            let file = openvi_formats::export::file_name(name);
            if folder.join(format!("{file}.glb")).is_file() {
                kept += 1;
                continue;
            }
            match make(name).and_then(|glb| clothes_export::pack(&glb, &folder, &file, self.options.textures, None)) {
                Ok(()) => written += 1,
                Err(error) => {
                    failed += 1;
                    tally.failed.push(format!("{} {name}: {error:#}", what.name()));
                }
            }
        }
        tally.written += written;
        tally.kept += kept;
        self.progress.line(&format!(
            "{}: {written} written, {kept} already there, {failed} failed",
            what.name()
        ));
        self.obj(&folder, tally);
        Ok(())
    }

    /// With `--format obj`: an OBJ beside every GLB of `folder` that has none yet.
    fn obj(&self, folder: &Path, tally: &mut Tally) {
        if self.options.format != Format::Obj {
            return;
        }
        let Ok(files) = std::fs::read_dir(folder) else { return };
        for path in files.flatten().map(|entry| entry.path()) {
            if path.extension().is_some_and(|end| end == "glb")
                && !path.with_extension("obj").is_file()
                && let Err(error) = crate::obj::write_obj(&path)
            {
                tally.failed.push(format!("obj {}: {error:#}", path.display()));
            }
        }
    }
}

/// Rough megabytes per item at 1024-pixel pictures, and seconds per item, measured on one PC.
pub fn cost(what: What) -> (f64, f64) {
    match what {
        What::Clothes => (3.0, 3.0),
        What::Hair => (4.0, 6.0),
        What::Designs => (0.6, 0.2),
        What::Bodies => (25.0, 60.0),
        What::Weapons => (6.0, 10.0),
        What::Vehicles => (30.0, 30.0),
        What::Models => (2.0, 2.0),
    }
}

/// A size and a time in words.
pub fn estimate(items: usize, what: What, textures: u32) -> (f64, f64) {
    let (megabytes, seconds) = cost(what);
    // Pictures are most of the size; their area grows with the square of the side.
    let scale = match textures {
        0 => 4.0,
        pixels => (f64::from(pixels) / 1024.0).powi(2).clamp(0.1, 4.0),
    };
    (items as f64 * megabytes * scale, items as f64 * seconds)
}

pub fn words(megabytes: f64, seconds: f64) -> String {
    let size = if megabytes >= 1024.0 {
        format!("{:.1} GB", megabytes / 1024.0)
    } else {
        format!("{megabytes:.0} MB")
    };
    let time = if seconds >= 3600.0 {
        format!("{:.1} hours", seconds / 3600.0)
    } else if seconds >= 60.0 {
        format!("{:.0} minutes", seconds / 60.0)
    } else {
        "under a minute".into()
    };
    format!("about {size}, about {time}")
}
