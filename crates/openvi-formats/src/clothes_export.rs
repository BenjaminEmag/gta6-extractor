//! Every garment a player character can wear, each written as its own GLB: the pieces of the outfits the game gives
//! them, in each finish they come in, then whatever else is generic and hangs on the same body.
//!
//! `<out>/<who>/<drawable>[__<finish>].glb`, with one `<out>/<who>/textures` folder they share, and
//! `<out>/<who>/00_default_look.glb`: the person in their first outfit, with a whole body under it. Reads the game
//! folder, never writes to it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use sixng_core::{hairtone, peddeco, pedlook, ttpf};

use crate::hair::{Design, SURE, Style, Worn, design_glbs, style_glbs, styles};
use crate::outfits::{
    Candidate, Choice, Finish, Item, Palette, Wardrobe, barber_styles, candidates, copy_glb, items, outfit_glb_in,
    outfit_model, palettes, wardrobe,
};

/// The people of the story one plays: folder name, and name in the game's files.
pub const PLAYERS: [(&str, &str); 2] = [("jason", "player_story000_01"), ("lucia", "player_story000_00")];

/// How many garments are made at a time.
fn desks() -> usize {
    // Rayon's pool is as large as the machine has threads unless a caller set it smaller.
    rayon::current_num_threads().saturating_sub(2).clamp(2, 16)
}

/// What is not a garment: the person.
const PERSON: [&str; 11] = [
    "head",
    "eyes",
    "eyecaps",
    "teeth",
    "body upper",
    "body lower",
    "body hair",
    "hair",
    "beard",
    "brows",
    "lashes",
];

/// One file to write.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub file: String,
    pub slot: String,
    pub drawable: String,
    pub label: String,
    pub colour: Option<String>,
    /// Part of an outfit the game gives this person, or an item of its wardrobe; else only known to fit.
    pub wardrobe: bool,
    /// The id of its item in the wardrobe, and the way it is worn.
    pub item: Option<String>,
    pub state: Option<String>,
    pub choice: Choice,
}

/// Which garments to write.
#[derive(Debug, Default, Clone)]
pub struct Pick {
    /// Only those with this in their file name (lower case).
    pub name: Option<String>,
    /// Also those that fit, but that neither the wardrobe nor an outfit has: nobody can put them on in the game.
    pub unlisted: bool,
    /// Only the cut copies the game draws of a garment under another one, each once and in no colour of its own.
    pub cuts: bool,
    /// Only these items of the wardrobe (ids of 8 hex digits), whoever they are named after.
    pub items: Option<HashSet<String>>,
    /// Only these, which passers-by wear and the wardrobe does not list.
    pub found: Option<Vec<crate::outfits::Found>>,
    /// At most this many files, the first in the plan's order.
    pub limit: Option<usize>,
}

/// What an export did.
#[derive(Debug, Default)]
pub struct Report {
    pub written: usize,
    /// Already there from an earlier run.
    pub kept: usize,
    pub failed: Vec<String>,
}

fn is_garment(slot: &str) -> bool {
    let base = slot.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
    !PERSON.contains(&base)
}

/// The files to write for someone with `wardrobe` whose body also takes `fitting`. The order, and so the names, only
/// depend on the game's files.
fn plan(name: &str, wardrobe: &Wardrobe, items: &[Item], fitting: &[Candidate]) -> Vec<Job> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut seen: HashSet<Choice> = HashSet::new();
    let mut copies: HashMap<String, usize> = HashMap::new();
    let mut add = |slot: &str, drawable: &str, label: &str, colour: Option<&String>, wardrobe: bool, choice: Choice| {
        if !is_garment(slot) || !seen.insert(choice.clone()) {
            return;
        }
        let count = copies.entry(drawable.to_owned()).or_default();
        *count += 1;
        let mut file = drawable.to_owned();
        if *count > 1 || colour.is_some() {
            file.push_str("__");
            file.push_str(colour.map_or("finish", String::as_str));
            if *count > 1 {
                file.push_str(&format!("_{count}"));
            }
        }
        jobs.push(Job {
            file: crate::export::file_name(&file),
            slot: slot.to_owned(),
            drawable: drawable.to_owned(),
            label: label.to_owned(),
            colour: colour.cloned(),
            wardrobe,
            item: None,
            state: None,
            choice,
        });
    };
    for item in items {
        if item.owner.as_deref().is_none_or(|owner| owner == name) {
            let (colour, choice) = (item.colour.as_ref(), item.choice.clone());
            add(&item.slot, &item.name, &item.label, colour, true, choice);
        }
    }
    for piece in wardrobe.outfits.iter().flat_map(|outfit| &outfit.pieces) {
        let choice = Choice {
            offset: piece.offset,
            finish: piece.finish.clone(),
        };
        // A cut copy (worn under another garment) has holes.
        if !piece.name.contains("_cull") {
            let slot = pedlook::slot_of(&piece.name);
            add(&slot, &piece.name, &piece.label, piece.colour.as_ref(), true, choice);
        }
    }
    let worn: HashSet<u64> = wardrobe
        .outfits
        .iter()
        .flat_map(|outfit| &outfit.pieces)
        .map(|piece| piece.offset)
        .chain(items.iter().map(|item| item.choice.offset))
        .collect();
    for item in fitting {
        let own = item.owner.as_deref().is_none_or(|owner| owner == name);
        if own && !worn.contains(&item.offset) {
            let choice = Choice {
                offset: item.offset,
                finish: Finish::default(),
            };
            add(&item.slot, &item.name, &item.label, None, false, choice);
        }
    }
    let known: HashMap<&Choice, &Item> = items.iter().rev().map(|item| (&item.choice, item)).collect();
    for job in &mut jobs {
        if let Some(item) = known.get(&job.choice) {
            job.item = Some(item.id.clone());
            job.state = item.state.clone();
        }
    }
    jobs
}

/// The first outfit of `wardrobe`, its skin whole: a cut body fits the clothes it came with only.
/// The `nude_cull` one is whole, and the only one that says which patch of skin each point is on, for clothes to hide.
fn default_look(wardrobe: &Wardrobe, fitting: &[Candidate]) -> Vec<Choice> {
    let Some(outfit) = wardrobe.outfits.first() else {
        return Vec::new();
    };
    outfit
        .pieces
        .iter()
        .map(|piece| {
            let slot = pedlook::slot_of(&piece.name);
            let whole = (matches!(slot.as_str(), "body upper" | "body lower")
                && piece.name.contains("_cull")
                && !piece.name.ends_with("_nude_cull"))
            .then(|| {
                fitting
                    .iter()
                    .find(|item| item.slot == slot && item.name.ends_with("_000_full"))
                    .map(|item| item.offset)
            })
            .flatten();
            Choice {
                offset: whole.unwrap_or(piece.offset),
                finish: piece.finish.clone(),
            }
        })
        .collect()
}

/// The JSON of a GLB, and where what follows it starts.
pub(crate) fn glb_json(glb: &[u8]) -> Result<(serde_json::Value, usize)> {
    ensure!(glb.get(..4) == Some(b"glTF"), "this is not a GLB");
    let bytes = glb.get(12..16).context("this GLB is cut short")?;
    let end = 20 + u32::from_le_bytes(bytes.try_into()?) as usize;
    let json = serde_json::from_slice(glb.get(20..end).context("this GLB is cut short")?)?;
    Ok((json, end))
}

/// `glb` with the JSON `json` in place of its own, which ends at `end`.
pub(crate) fn with_json(glb: &[u8], json: &serde_json::Value, end: usize) -> Result<Vec<u8>> {
    let mut text = serde_json::to_vec(json)?;
    text.resize(text.len().next_multiple_of(4), b' ');
    let rest = &glb[end..];
    let mut out = Vec::with_capacity(20 + text.len() + rest.len());
    out.extend_from_slice(&glb[..8]);
    out.extend_from_slice(&u32::try_from(20 + text.len() + rest.len())?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(text.len())?.to_le_bytes());
    out.extend_from_slice(&glb[16..20]);
    out.extend_from_slice(&text);
    out.extend_from_slice(rest);
    Ok(out)
}

/// Writes `bytes` to `target` in one go: what is there is whole, whoever else writes the same file.
fn put(target: &Path, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let part = target.with_extension(format!("part{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&part, bytes).with_context(|| format!("cannot write {}", part.display()))?;
    if let Err(error) = std::fs::rename(&part, target) {
        let _ = std::fs::remove_file(&part);
        ensure!(target.is_file(), "cannot write {}: {error}", target.display());
    }
    Ok(())
}

/// The picture `source` for an export, its short side at most `limit` (0: any), and the ending of its name: a JPEG,
/// or a PNG when some of it is and may be (`see_through`) see-through.
fn small_picture(source: &Path, limit: u32, see_through: bool) -> Result<(Vec<u8>, &'static str)> {
    let mut picture = image::open(source).with_context(|| format!("cannot read {}", source.display()))?;
    let short = picture.width().min(picture.height());
    if limit > 0 && short > limit {
        let scale = |side: u32| (u64::from(side) * u64::from(limit) / u64::from(short)).max(1) as u32;
        picture = picture.resize_exact(
            scale(picture.width()),
            scale(picture.height()),
            image::imageops::FilterType::Triangle,
        );
    }
    let mut out = std::io::Cursor::new(Vec::new());
    let solid =
        !see_through || !picture.color().has_alpha() || picture.to_rgba8().pixels().all(|pixel| pixel[3] == 255);
    if solid {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, if limit == 0 { 96 } else { 93 });
        picture.to_rgb8().write_with_encoder(encoder)?;
        Ok((out.into_inner(), "jpg"))
    } else {
        picture.write_to(&mut out, image::ImageFormat::Png)?;
        Ok((out.into_inner(), "png"))
    }
}

/// Puts the GLB `glb` into `dest` as `<name>.glb`, with the pictures it names made small ([`small_picture`]).
/// `colour` goes to its materials that have none ([`paint`]).
pub fn pack(glb: &Path, dest: &Path, name: &str, limit: u32, colour: Option<[u8; 3]>) -> Result<()> {
    let bytes = std::fs::read(glb)?;
    let bytes = match colour {
        Some(colour) => paint(&bytes, colour)?.unwrap_or(bytes),
        None => bytes,
    };
    let (mut json, end) = glb_json(&bytes)?;
    let from = glb.parent().context("the export has no folder")?;
    let textures = dest.join("textures");
    std::fs::create_dir_all(&textures)?;
    for picture in json
        .get_mut("images")
        .and_then(|images| images.as_array_mut())
        .into_iter()
        .flatten()
    {
        let Some(uri) = picture["uri"].as_str().filter(|uri| !uri.starts_with("data:")) else {
            continue;
        };
        let path = uri.replace('\\', "/").replace("%20", " ");
        let parts: Vec<&str> = path
            .split('/')
            .filter(|part| !matches!(*part, "" | "." | ".."))
            .collect();
        // Read where the URI points (a model export's pictures can be in a folder above it).
        let source = from.join(
            path.split('/')
                .filter(|part| !matches!(*part, "" | "."))
                .collect::<PathBuf>(),
        );
        if !source.is_file() {
            // A picture SixNG could not decode: a grey one stands in, so the model still loads.
            let missing = textures.join("missing.png");
            if !missing.is_file() {
                let mut grey = std::io::Cursor::new(Vec::new());
                image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 128, 128, 255]))
                    .write_to(&mut grey, image::ImageFormat::Png)?;
                put(&missing, &grey.into_inner())?;
            }
            picture["uri"] = "textures/missing.png".into();
            continue;
        }
        // One folder for all, the names of the inner ones in front.
        let inner = parts
            .iter()
            .skip(usize::from(parts.first() == Some(&"textures")))
            .copied()
            .collect::<Vec<_>>()
            .join("_");
        let stem = inner
            .rsplit_once('.')
            .map_or(inner.as_str(), |(stem, _)| stem)
            .to_owned();
        let there = ["jpg", "png"]
            .into_iter()
            .find(|end| textures.join(format!("{stem}.{end}")).is_file());
        let ending = match there {
            Some(ending) => ending,
            None => {
                // The fourth channel of these holds other numbers, if any.
                let data = stem.ends_with("_nrm") || stem.ends_with("_mr");
                // Four tiles in one picture (`_x4`) keep the detail of one that has a tile a picture.
                let limit = if stem.contains("_x4") { limit * 2 } else { limit };
                let (small, ending) = small_picture(&source, limit, !data)?;
                put(&textures.join(format!("{stem}.{ending}")), &small)?;
                ending
            }
        };
        picture["uri"] = format!("textures/{stem}.{ending}").replace(' ', "%20").into();
        if let Some(told) = picture.as_object_mut() {
            told.remove("mimeType");
        }
    }
    put(
        &dest.join(format!("{}.glb", crate::export::file_name(name))),
        &with_json(&bytes, &json, end)?,
    )
}

fn csv(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The one colour (sRGB) that says most about `finish`: the first of its garment preset, else its first tint at mid
/// shade. None when the game's files name no colour.
fn main_colour(finish: &Finish, palettes: &[Palette]) -> Option<[u8; 3]> {
    if let Some(colour) = finish.colours.iter().flatten().next().or(finish.flat.as_ref()) {
        return Some(*colour);
    }
    let tint = finish.tint.as_ref()?;
    let row = tint.rows[0];
    let palette = palettes
        .iter()
        .find(|palette| palette.hash.eq_ignore_ascii_case(&tint.palette))?;
    let hex = palette.rows.get(usize::from(row)).filter(|_| row != 255)?;
    let value = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    let [_, r, g, b] = value.to_be_bytes();
    Some([r, g, b])
}

/// Gives `colour` to the materials of a GLB that came out with neither texture nor colour (their textures are not in
/// the install), which would show plain white. None when there is nothing to change.
fn paint(glb: &[u8], colour: [u8; 3]) -> Result<Option<Vec<u8>>> {
    let (mut json, end) = glb_json(glb)?;
    // Colours held per vertex are colours too.
    let tinted: HashSet<u64> = json["meshes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mesh| mesh["primitives"].as_array())
        .flatten()
        .filter(|part| !part["attributes"]["COLOR_0"].is_null())
        .filter_map(|part| part["material"].as_u64())
        .collect();
    let linear = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let mut changed = false;
    for (index, material) in json["materials"].as_array_mut().into_iter().flatten().enumerate() {
        let look = &material["pbrMetallicRoughness"];
        let has_colour = !look["baseColorTexture"].is_null() || !look["baseColorFactor"].is_null();
        // See-through parts (lenses) are not what the colour is of.
        let solid = material["alphaMode"].as_str().is_none_or(|mode| mode == "OPAQUE");
        if has_colour || !solid || tinted.contains(&(index as u64)) {
            continue;
        }
        material["pbrMetallicRoughness"]["baseColorFactor"] =
            serde_json::json!([linear(colour[0]), linear(colour[1]), linear(colour[2]), 1.0]);
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    with_json(glb, &json, end).map(Some)
}

/// Deletes the full-size copies a person's garments left in the work folder.
fn clean(work_dir: &Path, name: &str) {
    for folder in std::fs::read_dir(work_dir.join("characters"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let _ = std::fs::remove_dir_all(folder.path().join(name));
    }
}

/// What [`export_player`] would write, without writing anything.
struct Planned {
    clothes: Wardrobe,
    fit: String,
    fitting: Vec<Candidate>,
    jobs: Vec<Job>,
}

/// The files [`export_player`] would write for `player` with `pick`, in order.
pub fn player_jobs(game_root: &Path, work_dir: &Path, player: (&str, &str), pick: &Pick) -> Result<Vec<Job>> {
    Ok(planned(game_root, work_dir, player, pick)?.jobs)
}

fn planned(game_root: &Path, work_dir: &Path, player: (&str, &str), pick: &Pick) -> Result<Planned> {
    let (who, name) = player;
    let clothes = wardrobe(game_root, work_dir, name).with_context(|| format!("cannot read what {who} wears"))?;
    let fit = clothes
        .fit
        .clone()
        .with_context(|| format!("the body of {who} is not known"))?;
    let fitting = candidates(game_root, work_dir, &fit, false)?;
    let mut listed = match &pick.found {
        Some(found) => crate::outfits::found_items(game_root, work_dir, &fit, found)?,
        None => items(game_root, work_dir, &fit, pick.items.as_ref())?,
    };
    if pick.items.is_some() {
        listed.iter_mut().for_each(|item| item.owner = None);
    }
    let mut jobs = plan(name, &clothes, &listed, &fitting);
    let ids = pick
        .found
        .as_ref()
        .map(|found| found.iter().map(|item| item.id.clone()).collect());
    if let Some(wanted) = pick.items.as_ref().or(ids.as_ref()) {
        jobs.retain(|job| job.item.as_ref().is_some_and(|id| wanted.contains(id)));
        for job in &mut jobs {
            job.file = crate::export::file_name(&format!(
                "{}__item_{}",
                job.drawable,
                job.item.as_deref().unwrap_or_default()
            ));
        }
    }
    jobs.retain(|job| {
        (job.wardrobe || pick.unlisted)
            && pick
                .name
                .as_ref()
                .is_none_or(|text| job.file.to_lowercase().contains(text))
    });
    if pick.cuts {
        jobs = candidates(game_root, work_dir, &fit, true)?
            .into_iter()
            .filter(|cut| pick.name.as_ref().is_none_or(|text| cut.name.contains(text)))
            .map(|cut| Job {
                file: crate::export::file_name(&cut.name),
                drawable: cut.name,
                slot: cut.slot,
                label: cut.label,
                colour: None,
                wardrobe: false,
                item: None,
                state: None,
                choice: Choice {
                    offset: cut.offset,
                    finish: Finish::default(),
                },
            })
            .collect();
    }
    if let Some(limit) = pick.limit {
        jobs.truncate(limit);
    }
    Ok(Planned {
        clothes,
        fit,
        fitting,
        jobs,
    })
}

/// Exports every garment of `player` (one of [`PLAYERS`]) into `out/<folder>`, textures at most `limit` pixels a side
/// (0: as they are). The archives must have been scanned. Files already there are kept: a stopped export goes on.
pub fn export_player(
    game_root: &Path,
    work_dir: &Path,
    out: &Path,
    player: (&str, &str),
    limit: u32,
    pick: &Pick,
    progress: impl Fn(usize, usize, &str) + Sync,
) -> Result<Report> {
    let (who, name) = player;
    let Planned {
        clothes,
        fit,
        fitting,
        jobs,
    } = planned(game_root, work_dir, player, pick)?;
    let folder = out.join(who);
    std::fs::create_dir_all(&folder)?;
    let mut report = Report::default();

    // What the workers leave in the work folder is read once.
    sixng_core::texture::PASSING.store(true, std::sync::atomic::Ordering::Relaxed);
    // Each takes some 400 MB; one at a time the workers would wait for each other.
    sixng_core::export::HIGH_RES_BAKES.store(desks().min(10) as u32, std::sync::atomic::Ordering::Relaxed);
    progress(0, jobs.len(), "default look");
    let person = || -> Result<()> {
        let hair: Vec<Worn> = clothes
            .outfits
            .first()
            .into_iter()
            .flat_map(|outfit| &outfit.hair)
            .map(|hair| {
                serde_json::from_value(serde_json::json!({ "name": hair.name, "preset": hair.preset, "colour": null }))
            })
            .collect::<std::result::Result<_, _>>()?;
        let look = default_look(&clothes, &fitting);
        let model = outfit_model(game_root, work_dir, name, &look, &[], Some(&fit), &hair)?;
        for (index, file) in model.hair.iter().enumerate() {
            copy_glb(file, &folder, &format!("00_default_look_hair_{}", index + 1))?;
        }
        pack(&model.glb, &folder, "00_default_look", limit, None)
    };
    if !pick.cuts
        && !folder.join("00_default_look.glb").is_file()
        && let Err(error) = person()
    {
        report.failed.push(format!("default look: {error:#}"));
    }

    // Without them only the preset colours are known.
    let palettes = palettes(game_root, work_dir).unwrap_or_default();
    // The looks of one drawable share textures: they stay together.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_of: HashMap<u64, usize> = HashMap::new();
    for (index, job) in jobs.iter().enumerate() {
        let group = *group_of.entry(job.choice.offset).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(index);
    }
    let make = |desk: &str, job: &Job| -> Result<bool> {
        if folder.join(format!("{}.glb", job.file)).is_file() {
            return Ok(false);
        }
        let glb = outfit_glb_in(game_root, work_dir, name, desk, std::slice::from_ref(&job.choice), &[])?;
        pack(
            &glb,
            &folder,
            &job.file,
            limit,
            main_colour(&job.choice.finish, &palettes),
        )?;
        Ok(true)
    };
    let (next, started) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let mut outcomes: Vec<(usize, Result<bool>)> = std::thread::scope(|scope| {
        let desks: Vec<_> = (0..desks())
            .map(|desk| {
                let (next, started, groups, jobs, make, progress) = (&next, &started, &groups, &jobs, &make, &progress);
                scope.spawn(move || {
                    let desk = format!("_desk{desk}");
                    let mut done = Vec::new();
                    while let Some(group) = groups.get(next.fetch_add(1, Ordering::Relaxed)) {
                        for &index in group {
                            progress(started.fetch_add(1, Ordering::Relaxed), jobs.len(), &jobs[index].file);
                            done.push((index, make(&desk, &jobs[index])));
                        }
                        clean(work_dir, &format!("{name}{desk}"));
                    }
                    done
                })
            })
            .collect();
        desks
            .into_iter()
            .flat_map(|desk| desk.join().expect("an export thread stopped"))
            .collect()
    });
    outcomes.sort_by_key(|(index, _)| *index);
    let mut table = String::from("file,slot,label,colour,in_wardrobe,item,worn\n");
    for (index, outcome) in outcomes {
        let job = &jobs[index];
        match outcome {
            Ok(new) => {
                report.written += usize::from(new);
                report.kept += usize::from(!new);
                table.push_str(&format!(
                    "{},{},{},{},{},{},{}\n",
                    csv(&format!("{}.glb", job.file)),
                    csv(&job.slot),
                    csv(&job.label),
                    csv(job.colour.as_deref().unwrap_or_default()),
                    job.wardrobe,
                    csv(job.item.as_deref().unwrap_or_default()),
                    csv(job.state.as_deref().unwrap_or_default())
                ));
            }
            Err(error) => report.failed.push(format!("{}: {error:#}", job.file)),
        }
    }
    clean(work_dir, name);
    // A part of the list would replace the whole one.
    if pick.name.is_none() && pick.limit.is_none() {
        std::fs::write(folder.join("clothes.csv"), table)?;
    }
    Ok(report)
}

/// Whether the style `style` is for anyone, or is `player`'s own: not another character's.
fn is_open_style(style: &str, player: &str) -> bool {
    let fit = style.split('_').position(sixng_core::outfit::is_fit);
    style.starts_with(player) || fit.is_some_and(|at| at <= 1)
}

/// The start of the names of the files of `style`.
fn style_stem(style: &Style) -> String {
    let guess = if style.confidence < SURE { "guess_" } else { "" };
    format!("style_{}__{guess}{}", style.part, crate::export::file_name(&style.name))
}

/// The hairstyles, beards, brows and lashes [`export_styles`] would write for `player`: those the barbershop has (with
/// `pick.unlisted`, also those that only fit), with `pick.name` in their name or label, at most `pick.limit`.
pub fn player_styles(game_root: &Path, work_dir: &Path, player: (&str, &str), pick: &Pick) -> Result<Vec<Style>> {
    let (who, name) = player;
    let clothes = wardrobe(game_root, work_dir, name).with_context(|| format!("cannot read what {who} wears"))?;
    let fit = clothes
        .fit
        .clone()
        .with_context(|| format!("the body of {who} is not known"))?;
    let sold = barber_styles(game_root, work_dir)?;
    let mut styles: Vec<Style> = styles(game_root, work_dir, &fit)?
        .into_iter()
        .filter(|style| matches!(style.part.as_str(), "hair" | "beard" | "brows" | "lashes"))
        .filter(|style| {
            sold.contains(&style.name.to_ascii_lowercase()) || (pick.unlisted && is_open_style(&style.name, name))
        })
        .filter(|style| {
            pick.name.as_ref().is_none_or(|text| {
                style.name.to_lowercase().contains(text) || style.label.to_lowercase().contains(text)
            })
        })
        .collect();
    if let Some(limit) = pick.limit {
        styles.truncate(limit);
    }
    Ok(styles)
}

/// Exports the styles [`player_styles`] lists into `out/<folder>`, in the colour of their first outfit, as
/// `style_<part>__<style>__<n>.glb` (a style can take several files). Those whose strands are a guess have
/// `guess_` before the style. Files already there are kept.
pub fn export_styles(
    game_root: &Path,
    work_dir: &Path,
    out: &Path,
    player: (&str, &str),
    pick: &Pick,
    progress: impl Fn(usize, usize, &str),
) -> Result<Report> {
    let (who, name) = player;
    let clothes = wardrobe(game_root, work_dir, name).with_context(|| format!("cannot read what {who} wears"))?;
    let fit = clothes
        .fit
        .clone()
        .with_context(|| format!("the body of {who} is not known"))?;
    let preset = clothes
        .outfits
        .first()
        .and_then(|outfit| outfit.hair.iter().find_map(|hair| hair.preset.clone()));
    let folder = out.join(who);
    std::fs::create_dir_all(&folder)?;
    let styles = player_styles(game_root, work_dir, player, pick)?;
    let mut report = Report::default();
    for (done, style) in styles.iter().enumerate() {
        progress(done, styles.len(), &style.label);
        let stem = style_stem(style);
        if folder.join(format!("{stem}__1.glb")).is_file() {
            report.kept += 1;
            continue;
        }
        let worn = Worn {
            name: style.name.clone(),
            preset: preset.clone(),
            colour: None,
        };
        let grow = || -> Result<()> {
            let files = style_glbs(game_root, work_dir, Some(&fit), &worn)?;
            // The first file last: once it is there, the style is whole.
            for (index, file) in files.iter().enumerate().rev() {
                copy_glb(file, &folder, &format!("{stem}__{}", index + 1))?;
            }
            for file in &files {
                let _ = std::fs::remove_file(file);
            }
            Ok(())
        };
        match grow() {
            Ok(()) => report.written += 1,
            Err(error) => report.failed.push(format!("{}: {error:#}", style.name)),
        }
    }
    Ok(report)
}

/// Exports the barber's designs `list` names for `player`, as `style_hair__<file>__<n>.glb`. A line of the list is
/// `who style file length colour preset`: texture hashes for the length and the colour and the hash of the hair colour,
/// each `-` when there is none. The colour can also be one dye, `#rrggbb`, or two from root to tip, `#rrggbb>#rrggbb`; a `*` after it dyes the short sides too. Files already there are kept.
pub fn export_hair_designs(
    game_root: &Path,
    work_dir: &Path,
    out: &Path,
    player: (&str, &str),
    list: &str,
    progress: impl Fn(usize, usize, &str),
) -> Result<Report> {
    let (who, name) = player;
    let rows: Vec<Vec<&str>> = list
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|row| row.first() == Some(&who))
        .collect();
    let mut report = Report::default();
    if rows.is_empty() {
        return Ok(report);
    }
    let fit = wardrobe(game_root, work_dir, name)?.fit;
    let folder = out.join(who);
    std::fs::create_dir_all(&folder)?;
    let hash = |text: &str| -> Result<Option<u64>> {
        if text == "-" {
            return Ok(None);
        }
        Ok(Some(
            u64::from_str_radix(text, 16).with_context(|| format!("{text} is not a hash"))?,
        ))
    };
    for (done, row) in rows.iter().enumerate() {
        let &[_, style, file, length, colour, preset] = row.as_slice() else {
            report.failed.push(format!("not 6 words: {}", row.join(" ")));
            continue;
        };
        progress(done, rows.len(), file);
        let stem = format!("style_hair__{}", crate::export::file_name(file));
        if folder.join(format!("{stem}__1.glb")).is_file() {
            report.kept += 1;
            continue;
        }
        let grow = || -> Result<()> {
            let worn = Worn {
                name: style.into(),
                preset: (preset != "-").then(|| preset.into()),
                colour: None,
            };
            let dyes = colour.trim_end_matches('*');
            let one = |text: &str| -> Result<[u8; 3]> {
                let [_, r, g, b] = u32::from_str_radix(text.trim_start_matches('#'), 16)
                    .with_context(|| format!("{colour} is not a color"))?
                    .to_be_bytes();
                Ok([r, g, b])
            };
            let (dye, tip) = match dyes
                .strip_prefix('#')
                .map(|dye| dye.split_once('>').unwrap_or((dye, "")))
            {
                Some((dye, "")) => (Some(one(dye)?), None),
                Some((dye, tip)) => (Some(one(dye)?), Some(one(tip)?)),
                None => (None, None),
            };
            let design = Design {
                length: hash(length)?,
                colour: if dye.is_some() { None } else { hash(colour)? },
                dye,
                tip,
                all: colour.ends_with('*'),
            };
            let files = design_glbs(game_root, work_dir, fit.as_deref(), &worn, &design)?;
            for (index, file) in files.iter().enumerate().rev() {
                copy_glb(file, &folder, &format!("{stem}__{}", index + 1))?;
            }
            for file in &files {
                let _ = std::fs::remove_file(file);
            }
            Ok(())
        };
        match grow() {
            Ok(()) => report.written += 1,
            Err(error) => report.failed.push(format!("{file}: {error:#}")),
        }
    }
    Ok(report)
}

/// Whether a texture is a tattoo or makeup by its name, and the folder it goes in.
fn skin_folder(name: &str) -> Option<&'static str> {
    const MAKEUP: [&str; 9] = [
        "makeup",
        "make_up",
        "lipstick",
        "eyeshadow",
        "eyeliner",
        "mascara",
        "blusher",
        "facepaint",
        "contour",
    ];
    let name = name.to_ascii_lowercase();
    if name.contains("tattoo") {
        Some("tattoos")
    } else {
        MAKEUP.iter().any(|word| name.contains(word)).then_some("makeup")
    }
}

/// Writes the pictures of the texture dictionaries of `archives` (scanned) whose name, or whose dictionary's name, says
/// tattoo or makeup, into `<out>/skin/tattoos` and `<out>/skin/makeup`. Textures that only have a hash are not found.
pub fn export_skin(
    game_root: &Path,
    work_dir: &Path,
    out: &Path,
    archives: &[&str],
    count: Option<usize>,
    progress: impl Fn(usize, usize),
) -> Result<Report> {
    let mut report = Report::default();
    let cache = work_dir.join("index");
    let mut found: Vec<(PathBuf, &str, u64, String)> = Vec::new();
    for id in archives {
        let path = game_root.join(id);
        if !path.is_file() {
            continue;
        }
        let index = crate::index_cache::load(&cache, id)?;
        found.extend(
            index
                .entries
                .iter()
                .filter(|entry| matches!(entry.rtype.as_deref(), Some("td" | "txd")))
                .map(|entry| (path.clone(), *id, entry.off, entry.name.clone().unwrap_or_default())),
        );
    }
    let total = found.len();
    for (done, (path, id, offset, dictionary)) in found.into_iter().enumerate() {
        if count.is_some_and(|count| report.written + report.kept + report.failed.len() >= count) {
            break;
        }
        progress(done, total);
        let read = || -> Result<Vec<sixng_core::texture::TexInfo>> {
            let entry = crate::cached_entry(id, &cache, offset)?;
            Ok(sixng_core::texture::find_textures(
                &sixng_core::resource::Resource::load(&path, &entry)?,
            ))
        };
        // One that does not read holds nothing we could name.
        let Ok(textures) = read() else { continue };
        for (index, info) in textures.iter().enumerate() {
            let Some(kind) = skin_folder(&info.name).or_else(|| skin_folder(&dictionary)) else {
                continue;
            };
            let folder = out.join("skin").join(kind);
            std::fs::create_dir_all(&folder)?;
            let name = if info.name.is_empty() {
                format!("{dictionary}_{index}")
            } else {
                info.name.clone()
            };
            let file = folder.join(format!("{}.png", crate::export::file_name(&name)));
            if file.is_file() {
                report.kept += 1;
                continue;
            }
            match crate::export::save_texture(&path, id, &cache, offset, index, &file) {
                Ok(()) => report.written += 1,
                Err(error) => report.failed.push(format!("{name}: {error:#}")),
            }
        }
    }
    Ok(report)
}

/// The folder for a decoration stored as `format` (DXGI): `colour` for finished pictures (sRGB), `mask` for those the
/// game tints (each channel is a tint, not a colour). None for normal maps and other data.
fn decoration_folder(format: u32) -> Option<&'static str> {
    match format {
        72 | 75 | 78 | 91 | 99 => Some("colour"),
        28 | 71 | 74 | 77 | 98 => Some("mask"),
        _ => None,
    }
}

/// Writes the pictures the game puts on skin and cloth (tattoos, makeup, prints, logos) into
/// `<out>/decorations/<colour|mask>/<hash>.png`, at most `limit` pixels a side (0: as they are). The files do not say
/// which is which. Pictures already there are kept.
pub fn export_decorations(
    game_root: &Path,
    out: &Path,
    limit: u32,
    count: Option<usize>,
    progress: impl Fn(usize, usize) + Sync,
) -> Result<Report> {
    let folder = game_root.join("data").join("ttdb").join("peds");
    let mut stores: Vec<PathBuf> = std::fs::read_dir(&folder)
        .with_context(|| format!("cannot read {}", folder.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            name.starts_with("decorations") && name.ends_with(".ttpf")
        })
        .collect();
    stores.sort();
    ensure!(!stores.is_empty(), "no decorations in {}", folder.display());
    let out = out.join("decorations");
    for kind in ["colour", "mask"] {
        std::fs::create_dir_all(out.join(kind))?;
    }
    let mut report = Report::default();
    for (at, path) in stores.iter().enumerate() {
        progress(at, stores.len());
        let store = ttpf::Ttpf::open(path)?;
        let left = count.map_or(usize::MAX, |count| {
            count.saturating_sub(report.written + report.kept + report.failed.len())
        });
        let wanted: Vec<_> = store
            .textures
            .iter()
            // Smaller ones are blanks.
            .filter(|texture| texture.width.min(texture.height) >= 64)
            .filter_map(|texture| Some((texture, decoration_folder(texture.dxgi_format)?)))
            .take(left)
            .collect();
        let done: Vec<Result<bool, String>> = wanted
            .into_par_iter()
            .map(|(texture, kind)| {
                let file = out.join(kind).join(format!("{:016x}.png", texture.hash));
                if file.is_file() {
                    return Ok(false);
                }
                let write = || -> Result<()> {
                    let (pixels, width, height) = ttpf::decode_rgba(texture, &store.data(texture)?, 0)?;
                    let picture = image::RgbaImage::from_raw(width, height, pixels).context("its size is wrong")?;
                    let mut picture = image::DynamicImage::ImageRgba8(picture);
                    if limit > 0 && width.max(height) > limit {
                        picture = picture.resize(limit, limit, image::imageops::FilterType::Triangle);
                    }
                    // Whole or not at all: a stopped export goes on.
                    let part = file.with_extension("part");
                    picture.save_with_format(&part, image::ImageFormat::Png)?;
                    Ok(std::fs::rename(&part, &file)?)
                };
                write()
                    .map(|()| true)
                    .map_err(|error| format!("{:016x}: {error:#}", texture.hash))
            })
            .collect();
        for one in done {
            match one {
                Ok(true) => report.written += 1,
                Ok(false) => report.kept += 1,
                Err(error) => report.failed.push(error),
            }
        }
    }
    Ok(report)
}

/// A design's kind (its folder) and the part of the body it is for.
fn design_kind(design: &peddeco::Decoration) -> (&'static str, &'static str) {
    let area = peddeco::skin_slot(design.category);
    let under_skin = design.layers.iter().any(|layer| layer.skin_blend > 0.0);
    // A whole face, not something put on a spot of it: paint.
    let whole = !design.layers.is_empty() && design.layers.iter().all(peddeco::Layer::is_sheet);
    let inked = design.layers.iter().any(peddeco::Layer::uses_ink);
    let kind = match area {
        None => "prints",
        Some(_) if design.layers.iter().any(peddeco::Layer::is_makeup) => "makeup",
        Some("head") if under_skin && !whole => "tattoos",
        Some("head") if inked || whole => "makeup",
        Some("head") => "skin-marks",
        Some(_) if under_skin || inked => "tattoos",
        Some(_) => "skin-marks",
    };
    (kind, area.unwrap_or("clothes"))
}

/// The box (left, top, right, bottom) of what can be seen of a clear picture `size` pixels a side, with a small margin.
fn seen_box(rgba: &[u8], size: u32) -> Option<[u32; 4]> {
    let mut found: Option<[u32; 4]> = None;
    for (at, _) in rgba.chunks_exact(4).enumerate().filter(|(_, pixel)| pixel[3] >= 4) {
        let (x, y) = (at as u32 % size, at as u32 / size);
        let b = found.get_or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    found.map(|b| {
        [
            b[0].saturating_sub(4),
            b[1].saturating_sub(4),
            (b[2] + 5).min(size),
            (b[3] + 5).min(size),
        ]
    })
}

/// Pixels a side that show the finest layer of a design as it is stored: a power of two, 128 to `limit`.
fn design_size(layers: &[peddeco::Layer], width: impl Fn(u64) -> Option<u32>, limit: u32) -> u32 {
    let need = layers
        .iter()
        .filter_map(|layer| {
            let across = layer.uv[0][0].hypot(layer.uv[1][0]);
            Some(width(layer.diffuse_texture()?)? as f32 * across)
        })
        .fold(0.0, f32::max);
    let limit = if limit == 0 { 4096 } else { limit };
    (need.clamp(1.0, 4096.0) as u32)
        .next_power_of_two()
        .clamp(128.min(limit), limit)
}

/// The square (left, top, side) around all pictures of a design, when some of them reach out of its own, which is 0 to 1.
/// None when they do not, or when none has edges (it repeats, or is folded about the middle).
fn square_of(layers: &[peddeco::Layer]) -> Option<[f32; 3]> {
    if layers.iter().any(|layer| layer.flags & (0x400 | 0x800) != 0) {
        return None;
    }
    let endless = |layer: &peddeco::Layer| layer.flags & (peddeco::WRAP_U | peddeco::WRAP_V) != 0;
    let mut found = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for layer in layers
        .iter()
        .filter(|layer| !layer.masks_previous() && !endless(layer) && layer.opacity > 0.0)
    {
        // From the picture back to the design: the matrix turned around, up to a factor.
        let m = layer.uv;
        let cross = |p: [f32; 3], q: [f32; 3]| {
            [
                p[1] * q[2] - p[2] * q[1],
                p[2] * q[0] - p[0] * q[2],
                p[0] * q[1] - p[1] * q[0],
            ]
        };
        let back = [cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1])];
        let at = |x: f32, y: f32| back.map(|row| x * row[0] + y * row[1] + row[2]);
        let corners = [at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)];
        // Flat, or part of it lies behind the eye.
        if !corners.iter().all(|c| c[2] > 1e-6) && !corners.iter().all(|c| c[2] < -1e-6) {
            continue;
        }
        for [u, v, w] in corners {
            let (u, v) = (u / w, v / w);
            found = [found[0].min(u), found[1].min(v), found[2].max(u), found[3].max(v)];
        }
    }
    let [left, top, right, bottom] = found;
    if left > right || (left >= -0.02 && top >= -0.02 && right <= 1.02 && bottom <= 1.02) {
        return None;
    }
    let side = (right - left).max(bottom - top) * 1.02;
    Some([(left + right - side) / 2.0, (top + bottom - side) / 2.0, side])
}

/// Moves the layers so that `square` of their design becomes 0 to 1; gives `zone`, the way from the skin to the design, moved
/// the same way.
fn into_square(layers: &mut [peddeco::Layer], zone: [[f32; 3]; 3], [left, top, side]: [f32; 3]) -> [[f32; 3]; 3] {
    for layer in layers {
        let [a, b, c] = layer.uv;
        let at = |i: usize| left * a[i] + top * b[i] + c[i];
        layer.uv = [a.map(|v| v * side), b.map(|v| v * side), [at(0), at(1), at(2)]];
        // There is no seam any more to go on across.
        layer.flags &= !peddeco::SEAM_WRAP;
        for edge in layer.clip.iter_mut().filter(|edge| edge.iter().all(|v| v.abs() < 1e30)) {
            *edge = [
                (edge[0] - left) / side,
                (edge[1] - top) / side,
                (edge[2] - left) / side,
                (edge[3] - top) / side,
            ];
        }
    }
    zone.map(|[x, y, w]| [(x - left * w) / side, (y - top * w) / side, w])
}

/// Pixels a side of the skin a design is drawn on by [`on_skin`].
const SKIN: u32 = 2048;

/// What a layer reads at each texel of the skin, by projection mesh, layout of the skin and set of the layer.
type SkinMaps = HashMap<(u64, usize, usize), peddeco::UvMap>;

/// The skin layout a design for `area` is drawn on: the second for the body where the game draws it on its projection mesh
/// (the first is shared by both arms), else the part's own.
fn skin_layout(area: &str, design: &peddeco::Decoration) -> usize {
    usize::from(area == "body upper" || (area == "body lower" && design.projection != 0))
}

/// The projection mesh and set `layer` of `design` is read from, None when it is placed on the skin's layout itself.
fn projected(design: &peddeco::Decoration, layer: &peddeco::Layer, layout: usize) -> Option<(u64, usize, usize)> {
    (design.projection != 0 && layer.record_uv as usize == layout && layer.mode < 6).then_some((
        design.projection,
        layout,
        layer.mode as usize,
    ))
}

/// The maps all designs for the skin need. A mesh that is not in the game files has none.
fn skin_maps(game_root: &Path, designs: &[peddeco::Decoration]) -> SkinMaps {
    let wanted: HashSet<(u64, usize, usize)> = designs
        .iter()
        .filter_map(|design| Some((design, peddeco::skin_slot(design.category)?)))
        .flat_map(|(design, area)| {
            let layout = skin_layout(area, design);
            design
                .layers
                .iter()
                .filter_map(move |layer| projected(design, layer, layout))
        })
        .filter(|(_, layout, set)| layout != set)
        .collect();
    wanted
        .into_par_iter()
        .filter_map(|(mesh, layout, set)| {
            let shape = sixng_core::tattooproj::get(game_root, mesh)?;
            let mut map = peddeco::UvMap::new(SKIN as usize, SKIN as usize, &shape.pairs(layout, set));
            map.dilate_gutters(&shape.at_tris(layout), 8);
            Some(((mesh, layout, set), map))
        })
        .collect()
}

/// `design` as it lies on the skin of its area, clear where there is none of it: `SKIN` pixels a side in the layout
/// [`skin_layout`] tells. None when nothing of it lies there.
fn on_skin(
    design: &peddeco::Decoration,
    area: &str,
    maps: &SkinMaps,
    read: &dyn Fn(u64) -> Option<Arc<peddeco::Image>>,
    tone: Option<u32>,
) -> Option<(Vec<u8>, [u32; 4])> {
    let layout = skin_layout(area, design);
    let layers = peddeco::masked(&design.layers);
    let none = peddeco::UvMap {
        w: SKIN as usize,
        h: SKIN as usize,
        uv: Vec::new(),
    };
    let mut lost = false;
    let from: Vec<peddeco::LayerUv> = layers
        .iter()
        .map(|(layer, _)| match projected(design, layer, layout) {
            Some((_, at, set)) if at == set => peddeco::LayerUv::Own,
            Some(key) => peddeco::LayerUv::Map(maps.get(&key).unwrap_or_else(|| {
                lost = true;
                &none
            })),
            None => peddeco::LayerUv::Space,
        })
        .collect();
    if lost {
        return None;
    }
    let mut skin = peddeco::Image {
        w: SKIN,
        h: SKIN,
        rgba: [198, 150, 125, 255].repeat((SKIN * SKIN) as usize),
        srgb: true,
    };
    let mut clear = vec![0u8; (SKIN * SKIN * 4) as usize];
    let space = if area == "body upper" {
        peddeco::Space::BodyUpper
    } else {
        peddeco::Space::Part
    };
    peddeco::bake_mapped_with_overlay(&mut skin, Some(&mut clear), &layers, &[], &from, read, tone, space);
    let seen = seen_box(&clear, SKIN)?;
    Some((clear, seen))
}

/// Writes the part `seen` of a picture `size` pixels a side as PNG.
fn write_part(file: &Path, rgba: Vec<u8>, size: u32, seen: [u32; 4]) -> Result<()> {
    let part = file.with_extension("part");
    let picture = image::RgbaImage::from_raw(size, size, rgba).context("its size is wrong")?;
    image::imageops::crop_imm(&picture, seen[0], seen[1], seen[2] - seen[0], seen[3] - seen[1])
        .to_image()
        .save_with_format(&part, image::ImageFormat::Png)?;
    Ok(std::fs::rename(&part, file)?)
}

/// The style whose painted short hair lends its fine lines to the masks made here.
const SHORT: &str = "hairflattop_mr1_000_straight_l03_f01_non_n";

/// Pixels a side of the picture of the hair painted on a scalp.
const SCALP: u32 = 1024;

/// The style a hair model `style_<part>__<style>__<n>.glb` is a piece of.
fn style_of(file: &str) -> Option<&str> {
    let (_, rest) = file.strip_prefix("style_")?.strip_suffix(".glb")?.split_once("__")?;
    Some(rest.rsplit_once("__")?.0)
}

/// Pixels a side of a mask made from the roots of strands.
const ROOTS: usize = 512;

/// Where on the scalp the strands of a hairstyle grow, as a mask of the kind the game paints short hair with. Next to the
/// game's own masks for whole scalps these agree well; they stand in where a style has none, as fewer strands are drawn than
/// the game draws. None for what is not hair of the scalp.
fn root_mask(game_root: &Path, work_dir: &Path, style: &str, scalp: &[bool]) -> Result<Option<hairtone::UnderTex>> {
    let links = crate::hair::links(game_root, work_dir)?;
    let link = links
        .links
        .values()
        .flatten()
        .filter(|link| link.part == "hair" && link.placeholder == style)
        .max_by(|a, b| a.confidence.total_cmp(&b.confidence));
    let Some(link) = link else { return Ok(None) };
    let (workspace, index) = crate::characters::parts_index(game_root, work_dir, |_, _, _| {})?;
    let archive = workspace.resolve(crate::characters::CHARACTER_PARTS)?;
    let mut rooted = vec![0f32; ROOTS * ROOTS];
    for piece in &link.grooms {
        let groom = sixng_core::groom::load(&archive, &index.entries, *piece)?;
        // Shaved hair is painted about half as solid as long hair.
        let solid = (0.1 + crate::hair::middle_length(&groom) * 50.0).min(1.0);
        for [u, v] in sixng_core::hairexport::coat_uvs(&groom, &groom.coat(0.5)) {
            if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                let root = &mut rooted[(v * ROOTS as f32) as usize * ROOTS + (u * ROOTS as f32) as usize];
                *root = root.max(solid);
            }
        }
    }
    // Some pieces are laid out on something else than the scalp: their roots would end up on the face.
    for (root, _) in rooted.iter_mut().zip(scalp).filter(|(_, scalp)| !**scalp) {
        *root = 0.0;
    }
    Ok(Some(hairtone::UnderTex {
        w: ROOTS,
        h: ROOTS,
        px: spread(&rooted, ROOTS),
    }))
}

/// Where hair grows on a scalp: what at least a tenth of the game's own masks for `styles` paint.
fn scalp_area(game_root: &Path, table: &hairtone::Table, styles: &std::collections::BTreeSet<String>) -> Vec<bool> {
    let masks: HashSet<u64> = styles
        .iter()
        .flat_map(|style| table.under_layers(under_name(style)))
        .filter(|layer| layer.zone == 0 && layer.other_uv)
        .map(|layer| layer.mask)
        .collect();
    let mut painted = vec![0usize; ROOTS * ROOTS];
    let mut read = 0;
    for mask in masks {
        let Some((store, texture)) = ttpf::global(game_root).get(mask) else {
            continue;
        };
        let Some((px, w, h)) = store
            .data(texture)
            .ok()
            .and_then(|data| ttpf::decode_rgba(texture, &data, 0).ok())
        else {
            continue;
        };
        read += 1;
        for (at, count) in painted.iter_mut().enumerate() {
            let (x, y) = (at % ROOTS * w as usize / ROOTS, at / ROOTS * h as usize / ROOTS);
            *count += usize::from(px[(y * w as usize + x) * 4 + 1] > 90);
        }
    }
    painted.into_iter().map(|count| count * 10 >= read.max(1)).collect()
}

/// The name the short hair painted under a style goes by.
fn under_name(style: &str) -> u32 {
    sixng_core::meta7a::joaat(style.trim_start_matches("guess_").trim_end_matches("_full"))
}

/// Single roots, as solid as told, spread to an even cover with soft edges, as RGBA.
fn spread(rooted: &[f32], side: usize) -> Vec<u8> {
    let soften = |mut cover: Vec<f32>| {
        for across in [true, false, true, false] {
            let from = cover.clone();
            for (at, value) in cover.iter_mut().enumerate() {
                let (x, y) = (at % side, at / side);
                let place = if across { x } else { y };
                let near = place.saturating_sub(4)..=(place + 4).min(side - 1);
                *value = near
                    .map(|to| from[if across { y * side + to } else { to * side + x }])
                    .sum::<f32>()
                    / 9.0;
            }
        }
        cover
    };
    let solid = soften(rooted.to_vec());
    let there = soften(rooted.iter().map(|root| f32::from(*root > 0.0)).collect());
    let level = |(solid, there): (f32, f32)| {
        let cover = (there * 8.0).min(1.0) * solid / there.max(1e-6);
        (cover * 0.9 * 255.0) as u8
    };
    solid
        .into_iter()
        .zip(there)
        .map(level)
        .flat_map(|level| [level, level, level, 255])
        .collect()
}

/// Draws the short hair the game paints on the skin under the strands of every style in `<out>/<who>`, as it lies on the
/// skin of the head of that folder's default look: `<out>/scalp/<who>/<style>.png`, white, as solid as the hair is dense.
/// Styles without any have no picture. All are drawn anew.
pub fn export_scalps(game_root: &Path, work_dir: &Path, out: &Path, who: &str) -> Result<Report> {
    let workspace = sixng_core::export::Workspace::new(game_root, work_dir);
    let table = hairtone::Table::load_or_build(&workspace).map_err(|error| anyhow!(error))?;
    let from = out.join(who);
    let bytes = std::fs::read(from.join("00_default_look.glb")).context("the default look is not exported yet")?;
    let glb = crate::bake::Glb::read(&bytes)?;
    let set = |primitive: &serde_json::Value, name: &str| -> Vec<[f32; 2]> {
        let found = glb
            .floats(&primitive["attributes"][name])
            .filter(|(_, width)| *width == 2);
        found.map_or(Vec::new(), |(values, _)| {
            values.chunks_exact(2).map(|uv| [uv[0], uv[1]]).collect()
        })
    };
    let head: Vec<_> = glb.json["meshes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mesh| mesh["name"].as_str().is_some_and(|name| name.contains("_head_")))
        .flat_map(|mesh| mesh["primitives"].as_array().into_iter().flatten())
        .filter(|primitive| primitive["attributes"]["TEXCOORD_3"].is_u64())
        .filter_map(|primitive| {
            let sets = ["TEXCOORD_0", "TEXCOORD_2", "TEXCOORD_3"].map(|name| set(primitive, name));
            Some((sets, glb.indices(&primitive["indices"])?))
        })
        .collect();
    ensure!(!head.is_empty(), "the default look has no head with a scalp layout");
    let styles: std::collections::BTreeSet<String> = std::fs::read_dir(&from)?
        .filter_map(|entry| style_of(entry.ok()?.file_name().to_str()?).map(str::to_owned))
        .collect();
    let to = out.join("scalp").join(who);
    std::fs::create_dir_all(&to)?;
    let scalp = scalp_area(game_root, &table, &styles);
    let done: Vec<Result<bool>> = styles
        .into_par_iter()
        .map(|style| {
            let layers: Vec<hairtone::UnderPaint> = table
                .under_layers(under_name(&style))
                .iter()
                .filter(|layer| layer.zone == 0)
                .map(|layer| hairtone::UnderPaint {
                    slot_name: String::new(),
                    layer: layer.clone(),
                    a: [1.0; 3],
                    b: [1.0; 3],
                })
                .collect();
            let mut layers = layers;
            let mut made = None;
            if layers.is_empty() {
                made = root_mask(game_root, work_dir, style.trim_start_matches("guess_"), &scalp)
                    .with_context(|| style.clone())?;
                let like = table.under_layers(sixng_core::meta7a::joaat(SHORT)).last();
                if let (Some(_), Some(like)) = (&made, like) {
                    let layer = hairtone::UnderLayer {
                        mask: 0,
                        other_uv: true,
                        opacity: 1.7,
                        ..like.clone()
                    };
                    layers.push(hairtone::UnderPaint {
                        slot_name: String::new(),
                        layer,
                        a: [1.0; 3],
                        b: [1.0; 3],
                    });
                }
            }
            let side = SCALP as usize;
            let mut skin = vec![0u8; side * side * 4];
            let mut clear = skin.clone();
            for ([own, face, crown], indices) in &head {
                hairtone::bake_under_rgba_with(
                    &mut skin,
                    Some(&mut clear),
                    side,
                    side,
                    true,
                    own,
                    face,
                    crown,
                    indices,
                    &layers,
                    |hash| {
                        if hash == 0 {
                            return made.as_ref().map(|mask| hairtone::UnderTex {
                                w: mask.w,
                                h: mask.h,
                                px: mask.px.clone(),
                            });
                        }
                        let (store, texture) = ttpf::global(game_root).get(hash)?;
                        let (px, w, h) = ttpf::decode_rgba(texture, &store.data(texture).ok()?, 0).ok()?;
                        Some(hairtone::UnderTex {
                            w: w as usize,
                            h: h as usize,
                            px,
                        })
                    },
                );
            }
            if seen_box(&clear, SCALP).is_none() {
                return Ok(false);
            }
            write_part(&to.join(format!("{style}.png")), clear, SCALP, [0, 0, SCALP, SCALP])
                .with_context(|| style.clone())?;
            Ok(true)
        })
        .collect();
    let mut report = Report::default();
    for one in done {
        match one {
            Ok(true) => report.written += 1,
            Ok(false) => report.kept += 1,
            Err(error) => report.failed.push(format!("{error:#}")),
        }
    }
    Ok(report)
}

/// A box in pixels as shares of `size`, for a table.
fn shares(seen: [u32; 4], size: u32) -> String {
    seen.map(|v| (v as f32 / size as f32).to_string()).join(" ")
}

/// The designs [`export_designs`] draws, as `<kind>/<hash>.png` (kinds without the weapon skins, which are told
/// apart only while drawing).
pub fn design_list(game_root: &Path, work_dir: &Path) -> Result<Vec<String>> {
    let workspace = sixng_core::export::Workspace::new(game_root, work_dir);
    let list = peddeco::Catalogue::load_or_build(&workspace).map_err(|error| anyhow!(error))?;
    Ok(list
        .decorations
        .iter()
        .map(|design| format!("{}/{:08x}.png", design_kind(design).0, design.name))
        .collect())
}

/// Draws every tattoo, makeup and print of the game's list as the game does (its layers, inks and masks) into
/// `<out>/designs/<tattoos|makeup|skin-marks|prints|weapon-skins>/<hash>.png`, clear where there is nothing, and lists them in
/// `designs.csv` with the area they are for and which of the two wears them. Makeup and marks on the head are as large as
/// the skin of the head they lie on; the others are cut to what can be seen, `cut` saying where that was in the design's
/// square (0 to 1) and `place` how the skin's coordinates become the square's (3 rows of 3). Those for the skin are also drawn as they lie on it, into
/// `<out>/designs/on-skin/<hash>.png`: `on` is the part of the skin that picture covers (0 to 1), `uv` the set of texture
/// coordinates of the skin's model that is in (0 or 1). All are drawn anew.
pub fn export_designs(
    game_root: &Path,
    work_dir: &Path,
    out: &Path,
    limit: u32,
    count: Option<usize>,
    progress: impl Fn(usize, usize) + Sync,
) -> Result<Report> {
    let workspace = sixng_core::export::Workspace::new(game_root, work_dir);
    let mut list = peddeco::Catalogue::load_or_build(&workspace).map_err(|error| anyhow!(error))?;
    if let Some(count) = count {
        list.decorations.truncate(count);
    }
    // Every store of the game: some designs use the pictures of the weapons or of a content pack, and a picture that is the
    // same as another is kept once, under the other's number.
    let pictures = ttpf::global(game_root);
    if pictures.dupes().is_none() {
        eprintln!("the game's list of pictures kept once could not be read: some designs will be missing");
    }
    let worn: Vec<(&str, HashSet<String>)> = PLAYERS
        .iter()
        .map(|(who, name)| Ok((*who, crate::outfits::designs_worn(game_root, work_dir, name)?)))
        .collect::<Result<_>>()?;
    let out = out.join("designs");
    for kind in ["tattoos", "makeup", "skin-marks", "prints", "weapon-skins", "on-skin"] {
        std::fs::create_dir_all(out.join(kind))?;
    }
    let tone = list.skin_tone_word(peddeco::DEFAULT_SKIN_TONE);
    let maps = skin_maps(game_root, &list.decorations);
    let count = std::sync::atomic::AtomicUsize::new(0);
    let done: Vec<(Option<bool>, String, Option<String>)> = list
        .decorations
        .par_iter()
        .map(|design| {
            progress(
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                list.decorations.len(),
            );
            let (mut kind, mut area) = design_kind(design);
            let of_weapons = |hash| {
                pictures
                    .get(hash)
                    .is_some_and(|(store, _)| store.path.parent().is_some_and(|at| at.ends_with("weapons")))
            };
            if kind == "prints"
                && design
                    .layers
                    .iter()
                    .filter_map(peddeco::Layer::diffuse_texture)
                    .any(of_weapons)
            {
                (kind, area) = ("weapon-skins", "weapon");
            }
            let name = format!("{kind}/{:08x}.png", design.name);
            let file = out.join(&name);
            let id = format!("{:08x}", design.name);
            let who: Vec<&str> = worn
                .iter()
                .filter(|(_, has)| has.contains(&id))
                .map(|(who, _)| *who)
                .collect();
            let set = list
                .sets
                .iter()
                .find(|(_, of)| of.contains(&design.name))
                .map_or(String::new(), |(set, _)| format!("{set:08x}"));
            let on_face = area == "head" && kind != "tattoos";
            // Drawn in the design's own square, where the game puts its layers.
            let mut layers = design.layers.clone();
            for layer in layers.iter_mut().filter(|_| !on_face) {
                layer.zone = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            }
            // What is for the other arm, leg or side lies in the squares beside it.
            let mut place = design.layers.first().map(|layer| layer.zone);
            if !on_face && !matches!(area, "clothes" | "weapon") {
                if let Some(square) = square_of(&layers) {
                    place = place.map(|zone| into_square(&mut layers, zone, square));
                }
            }
            let place = place.map_or(String::new(), |zone| {
                zone.iter()
                    .flatten()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            let row = format!(
                "{name},{kind},{area},{},{set},{:08x},{place}",
                who.join(" "),
                design.category
            );
            let read = |hash: u64| -> Option<Arc<peddeco::Image>> {
                let (store, texture) = pictures.get(hash)?;
                let (rgba, w, h) = ttpf::decode_rgba(texture, &store.data(texture).ok()?, 0).ok()?;
                let srgb = peddeco::dxgi_is_srgb(texture.dxgi_format);
                Some(Arc::new(peddeco::Image { w, h, rgba, srgb }))
            };
            let width = |hash: u64| pictures.get(hash).map(|(_, texture)| texture.width);
            let missing = layers
                .iter()
                .filter_map(peddeco::Layer::diffuse_texture)
                .any(|hash| pictures.get(hash).is_none());
            let mut size = design_size(&layers, width, limit);
            if on_face {
                size = size.max(if limit == 0 { 1024 } else { limit.min(1024) });
            }
            let mut skin = peddeco::Image {
                w: size,
                h: size,
                rgba: [198, 150, 125, 255].repeat((size * size) as usize),
                srgb: true,
            };
            let mut clear = vec![0u8; (size * size * 4) as usize];
            peddeco::bake_mapped_with_overlay(
                &mut skin,
                Some(&mut clear),
                &peddeco::masked(&layers),
                &[],
                &[],
                &read,
                tone,
                peddeco::Space::Part,
            );
            let Some(mut seen) = seen_box(&clear, size) else {
                // Only bumps or shine, or its picture is not in the game files.
                return (
                    None,
                    row,
                    missing.then(|| format!("{name}: its picture is not in the game files")),
                );
            };
            if on_face {
                seen = [0, 0, size, size];
            }
            let mut row = format!("{row},{}", shares(seen, size));
            let skin_part = peddeco::skin_slot(design.category);
            let worn = skin_part.and_then(|area| on_skin(design, area, &maps, &read, tone));
            let write = || -> Result<()> {
                match (worn, skin_part) {
                    (Some((picture, seen)), Some(area)) => {
                        write_part(&out.join(format!("on-skin/{id}.png")), picture, SKIN, seen)?;
                        row.push_str(&format!(",{},{}", skin_layout(area, design), shares(seen, SKIN)));
                    }
                    _ => row.push_str(",,"),
                }
                write_part(&file, clear, size, seen)
            };
            let wrote = write();
            match wrote {
                Ok(()) => (Some(true), row, None),
                Err(error) => (None, row, Some(format!("{name}: {error:#}"))),
            }
        })
        .collect();
    let mut report = Report::default();
    let mut table = String::from("file,kind,area,worn_by,set,category,place,cut,uv,on\n");
    for (written, row, error) in done {
        match written {
            Some(true) => report.written += 1,
            Some(false) => report.kept += 1,
            None => {}
        }
        if written.is_some() {
            table.push_str(&row);
            table.push('\n');
        }
        report.failed.extend(error);
    }
    std::fs::write(out.join("designs.csv"), table)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_spread_near_them_only() {
        let mut rooted = vec![0.0; 64 * 64];
        for y in 20..30 {
            for x in 20..30 {
                rooted[y * 64 + x] = 1.0;
            }
        }
        let mask = spread(&rooted, 64);
        assert_eq!(mask.len(), 64 * 64 * 4);
        assert!(mask[(25 * 64 + 25) * 4] > 200);
        assert_eq!([mask[(25 * 64 + 50) * 4], mask[(50 * 64 + 25) * 4]], [0, 0]);
    }

    #[test]
    fn a_hair_file_tells_its_style() {
        assert_eq!(
            style_of("style_hair__guess_hairbun_fr1_024_full__5.glb"),
            Some("guess_hairbun_fr1_024_full")
        );
        assert_eq!(style_of("hatcap_mr1_000_full.glb"), None);
    }
    use crate::outfits::{Dressed, Piece};

    fn piece(name: &str, offset: u64, colour: Option<&str>, row: u8) -> Piece {
        Piece {
            slot: "any".into(),
            offset,
            name: name.into(),
            label: "label".into(),
            finish: Finish {
                colours: vec![Some([row, 0, 0])],
                ..Finish::default()
            },
            colour: colour.map(str::to_owned),
        }
    }

    fn closet(pieces: Vec<Vec<Piece>>) -> Wardrobe {
        let outfits = pieces
            .into_iter()
            .map(|pieces| Dressed {
                id: "0".into(),
                label: String::new(),
                body_shape: None,
                pieces,
                hair: Vec::new(),
                strands: 0,
                unresolved: 0,
            })
            .collect();
        Wardrobe {
            fit: Some("mr1".into()),
            outfits,
            note: None,
        }
    }

    fn item(name: &str, offset: u64, owner: Option<&str>) -> Candidate {
        Candidate {
            slot: pedlook::slot_of(name),
            offset,
            name: name.into(),
            label: "label".into(),
            owner: owner.map(str::to_owned),
        }
    }

    #[test]
    fn plans_each_finish_once_and_nothing_of_the_person() {
        let tee = "tshirtcrewneck_mr1_004_full";
        let clothes = closet(vec![
            vec![piece(tee, 1, Some("black"), 1), piece("hand_mr1_000_cull", 9, None, 0)],
            vec![
                piece(tee, 1, Some("black"), 1),
                piece(tee, 1, Some("red"), 2),
                piece("jacket_mr1_001_cull", 8, None, 0),
            ],
        ]);
        let fitting = [
            item(tee, 1, None),
            item("pants_mr1_002_full", 2, None),
            item("hand_mr1_000_full", 3, None),
            item("cs_other_top_mr1_000_full", 4, Some("cs_other")),
        ];
        let jobs = plan("me", &clothes, &[], &fitting);
        let files: Vec<&str> = jobs.iter().map(|job| job.file.as_str()).collect();
        assert_eq!(
            files,
            [&format!("{tee}__black"), &format!("{tee}__red_2"), "pants_mr1_002_full"]
        );
        assert!(jobs[0].wardrobe && !jobs[2].wardrobe);
        // A cut body becomes the whole one.
        assert_eq!(
            default_look(&clothes, &fitting)
                .iter()
                .map(|choice| choice.offset)
                .collect::<Vec<_>>(),
            [1, 3]
        );
    }

    #[test]
    fn plans_what_the_wardrobe_lists() {
        let look = |name: &str, offset: u64, row: u8, state: Option<&str>, owner: Option<&str>| Item {
            id: format!("{row:08x}"),
            slot: pedlook::slot_of(name),
            name: name.into(),
            label: "label".into(),
            colour: Some("black".into()),
            state: state.map(str::to_owned),
            owner: owner.map(str::to_owned),
            choice: Choice {
                offset,
                finish: Finish {
                    colours: vec![Some([row, 0, 0])],
                    ..Finish::default()
                },
            },
        };
        let (cap, back) = (
            "hatcapcasual_mr1_000_forwards_full",
            "hatcapcasual_mr1_000_backwards_full",
        );
        let items = [
            look(cap, 1, 1, Some("Forwards"), None),
            look(cap, 1, 2, Some("Forwards"), None),
            look("cs_other_tshirtcrewneck_mr1_000_full", 4, 3, None, Some("cs_other")),
            look(back, 2, 1, Some("Backwards"), None),
        ];
        // The first look is also in an outfit, and no plain copy of a listed drawable is made.
        let clothes = closet(vec![vec![piece(cap, 1, Some("black"), 1)]]);
        let fitting = [
            item(cap, 1, None),
            item(back, 2, None),
            item("pants_mr1_002_full", 3, None),
        ];
        let jobs = plan("me", &clothes, &items, &fitting);
        let told: Vec<_> = jobs
            .iter()
            .map(|job| (job.choice.offset, job.item.as_deref(), job.state.as_deref()))
            .collect();
        assert_eq!(
            told,
            [
                (1, Some("00000001"), Some("Forwards")),
                (1, Some("00000002"), Some("Forwards")),
                (2, Some("00000001"), Some("Backwards")),
                (3, None, None)
            ]
        );
        assert!(jobs[..3].iter().all(|job| job.wardrobe) && !jobs[3].wardrobe);
    }

    #[test]
    fn paints_only_what_has_no_colour() {
        let json = serde_json::json!({
            "materials": [
                { "alphaMode": "OPAQUE" },
                { "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } },
                { "alphaMode": "BLEND" },
                {},
            ],
            "meshes": [{ "primitives": [{ "material": 3, "attributes": { "COLOR_0": 1 } }] }],
        });
        let mut text = serde_json::to_vec(&json).unwrap();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF\x02\0\0\0".to_vec();
        glb.extend(u32::try_from(20 + text.len() + 4).unwrap().to_le_bytes());
        glb.extend(u32::try_from(text.len()).unwrap().to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(&text);
        glb.extend(b"tail");

        let out = paint(&glb, [255, 0, 0]).unwrap().unwrap();
        assert_eq!(u32::from_le_bytes(out[8..12].try_into().unwrap()) as usize, out.len());
        assert!(out.ends_with(b"tail"));
        let length = u32::from_le_bytes(out[12..16].try_into().unwrap()) as usize;
        let told: serde_json::Value = serde_json::from_slice(&out[20..20 + length]).unwrap();
        let factor = |at: usize| told["materials"][at]["pbrMetallicRoughness"]["baseColorFactor"].clone();
        assert_eq!(factor(0), serde_json::json!([1.0, 0.0, 0.0, 1.0]));
        assert!((1..4).all(|at| factor(at).is_null()));
        // Done once, there is nothing left to do.
        assert!(paint(&out, [0, 255, 0]).unwrap().is_none());
    }

    #[test]
    fn leaves_out_styles_of_other_characters() {
        assert!(is_open_style("hairlob_fr1_018_wavy_l08_full", "me"));
        assert!(is_open_style("me_hairlob_fr1_018_wavy_l08_full", "me"));
        assert!(!is_open_style("cs_other_hairlob_fr1_018_full", "me"));
        assert!(!is_open_style("odd", "me"));
    }

    #[test]
    fn finds_skin_pictures_by_name() {
        assert_eq!(skin_folder("MP_Tattoo_012"), Some("tattoos"));
        assert_eq!(skin_folder("lipstick_red"), Some("makeup"));
        assert_eq!(skin_folder("tshirt_d"), None);
        // An archive with a dictionary, none of whose names is one.
        let root = std::env::temp_dir().join(format!("openvi-skin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("textures.rpf"), crate::fixtures::archive().0).unwrap();
        let work = root.join("work");
        std::fs::create_dir_all(work.join("index")).unwrap();
        crate::scan_archive(
            &root.join("textures.rpf"),
            "textures.rpf",
            &work.join("index"),
            |_, _, _| {},
        )
        .unwrap();
        let report = export_skin(
            &root,
            &work,
            &root.join("out"),
            &["textures.rpf", "gone.rpf"],
            None,
            |_, _| {},
        );
        std::fs::remove_dir_all(&root).unwrap();
        let report = report.unwrap();
        assert!(report.written == 0 && report.failed.is_empty());
    }

    #[test]
    fn draws_what_lies_beside_its_square() {
        let layer: peddeco::Layer = serde_json::from_value(serde_json::json!({
            "textures": [1], "colours": [0, 0, 0], "clip": [[1.0, 0.0, 2.0, 0.0], [1.0, 0.0, 2.0, 0.0], [1.0, 0.0, 2.0, 0.0], [1.0, 0.0, 2.0, 0.0]], "flags": 0,
            "opacity": 1.0, "saturation": 1.0, "mode": 4, "uv": [[4.0, 0.0, 0.0], [0.0, 4.0, 0.0], [-6.0, -1.0, 1.0]]
        }))
        .unwrap();
        // The picture lies at 1.5 to 1.75 and 0.25 to 0.5.
        let mut layers = vec![layer.clone()];
        let square = square_of(&layers).unwrap();
        assert!(
            (square[0] - 1.4975).abs() < 1e-4 && (square[1] - 0.2475).abs() < 1e-4 && (square[2] - 0.255).abs() < 1e-4
        );
        let zone = [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let place = into_square(&mut layers, zone, square);
        // The same spot of the skin leads to the same spot of the picture.
        let (u, v) = peddeco::decal_uv(&zone, 0.8, 0.3).unwrap();
        let old = peddeco::decal_uv(&layer.uv, u, v).unwrap();
        let (u, v) = peddeco::decal_uv(&place, 0.8, 0.3).unwrap();
        let new = peddeco::decal_uv(&layers[0].uv, u, v).unwrap();
        assert!((old.0 - new.0).abs() < 1e-4 && (old.1 - new.1).abs() < 1e-4);
        assert!(square_of(&layers).is_none());
        // One in perspective: all of it lies in its square, and still in the same place.
        let bent = peddeco::Layer {
            uv: [[3.44, 0.126, 0.02], [-0.129, 3.738, 0.31], [-1.682, -4.495, 0.63]],
            ..layer
        };
        let mut layers = vec![bent.clone()];
        let place = into_square(&mut layers, zone, square_of(&[bent.clone()]).unwrap());
        assert!(square_of(&layers).is_none());
        let through = |zone: &[[f32; 3]; 3], uv: &[[f32; 3]; 3]| {
            let (u, v) = peddeco::decal_uv(zone, 0.34, 1.3).unwrap();
            peddeco::decal_uv(uv, u, v).unwrap()
        };
        let (old, new) = (through(&zone, &bent.uv), through(&place, &layers[0].uv));
        assert!((old.0 - new.0).abs() < 1e-3 && (old.1 - new.1).abs() < 1e-3);
    }

    #[test]
    fn finds_what_can_be_seen_of_a_design() {
        let mut clear = vec![0u8; 32 * 32 * 4];
        assert_eq!(seen_box(&clear, 32), None);
        clear[(10 * 32 + 20) * 4 + 3] = 255;
        assert_eq!(seen_box(&clear, 32), Some([16, 6, 25, 15]));
    }

    #[test]
    fn marks_styles_that_are_a_guess() {
        let style = |confidence| Style {
            part: "hair".into(),
            name: "hairbun_fr1_003".into(),
            label: "bun".into(),
            confidence,
        };
        assert_eq!(style_stem(&style(0.9)), "style_hair__hairbun_fr1_003");
        assert_eq!(style_stem(&style(0.2)), "style_hair__guess_hairbun_fr1_003");
    }

    #[test]
    fn tells_pictures_from_masks_and_data() {
        assert_eq!(decoration_folder(99), Some("colour"));
        assert_eq!(decoration_folder(98), Some("mask"));
        // BC5 normals.
        assert_eq!(decoration_folder(83), None);
    }

    #[test]
    fn packs_small_pictures_and_names_them() {
        let dir = std::env::temp_dir().join(format!("openvi-pack-{}", std::process::id()));
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::create_dir_all(from.join("textures/ttpf")).unwrap();
        let picture = |alpha: u8| image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 100, 50, alpha]));
        picture(255).save(from.join("textures/ttpf/solid.png")).unwrap();
        picture(90).save(from.join("textures/ttpf/lace.png")).unwrap();
        picture(90).save(from.join("textures/bump_nrm.png")).unwrap();
        let json = serde_json::json!({ "images": [
            { "uri": "textures/ttpf/solid.png", "mimeType": "image/png" },
            { "uri": "textures/ttpf/lace.png" },
            { "uri": "textures/bump_nrm.png" },
        ] });
        let empty = b"glTF\x02\0\0\0\x18\0\0\0\x04\0\0\0JSON{}  tail";
        std::fs::write(from.join("a.glb"), with_json(empty, &json, 24).unwrap()).unwrap();
        pack(&from.join("a.glb"), &to, "tee", 16, None).unwrap();
        let glb = std::fs::read(to.join("tee.glb")).unwrap();
        std::fs::write(from.join("b.glb"), empty).unwrap();
        pack(&from.join("b.glb"), &to, "bare", 16, None).unwrap();
        let bare = glb_json(&std::fs::read(to.join("bare.glb")).unwrap()).unwrap().0;
        let (told, end) = glb_json(&glb).unwrap();
        let sizes = ["ttpf_solid.jpg", "ttpf_lace.png", "bump_nrm.jpg"]
            .map(|file| image::image_dimensions(to.join("textures").join(file)).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(sizes, [(32, 16); 3]);
        assert_eq!(
            told["images"][0],
            serde_json::json!({ "uri": "textures/ttpf_solid.jpg" })
        );
        assert_eq!(told["images"][1]["uri"], "textures/ttpf_lace.png");
        assert_eq!(&glb[end..], b"tail");
        assert_eq!(bare, serde_json::json!({}));
    }
}
