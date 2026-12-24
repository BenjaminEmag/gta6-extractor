//! Hair on people: strands, which the game grows from guides. Which strands are whose is stored nowhere: SixNG places
//! them by names, order and shape, with a confidence. A style is grown whole (as the game's own program grows it) into
//! ribbons, in the two colours of a hair preset or in one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use sixng_core::export::Workspace;
use sixng_core::groom::{self, Groom};
use sixng_core::{hairlink, hairtone, pedlook};

use crate::characters::{CHARACTER_PARTS, parts_index};
use crate::model::{stores_version, version};

/// The archive holding the hair colours.
pub const COLOUR_ARCHIVE: &str = "data.rpf";

/// Under this, which strands a style is made of is a guess.
pub const SURE: f32 = 0.8;

/// Most strands grown for one style: more is not seen, and weighs on the view.
const STRANDS: f32 = 45_000.0;

/// Most points of one style's ribbons.
const POINTS: f32 = 350_000.0;

/// A hair style (or beard, brows, lashes) one can wear.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Style {
    /// Its marker's drawable: the handle [`style_glbs`] takes.
    pub name: String,
    /// `hair`, `beard`, `brows`, `lashes` or `body`.
    pub part: String,
    pub label: String,
    /// How sure its strands are its own, from 0 to 1.
    pub confidence: f32,
}

/// A hair colour of the game, and its two colours as shown (`#rrggbb`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HairColour {
    /// Hash of its name, 8 hex digits.
    pub hash: String,
    pub name: String,
    pub colours: [String; 2],
}

/// A style as it is to be worn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Worn {
    pub name: String,
    /// A hair colour of the game (its hash).
    pub preset: Option<String>,
    /// A colour of one's own, which wins.
    pub colour: Option<[u8; 3]>,
}

/// The words of a marker's name around its fit, as a label: `cs_ali_hairlob_fr1_018_wavy_l08_…` is
/// `hairlob wavy 018, ali`.
fn label_of(name: &str) -> String {
    let words: Vec<&str> = name.trim_end_matches("_full").split('_').collect();
    let at = words.iter().position(|word| sixng_core::outfit::is_fit(word));
    let Some(at) = at else { return name.to_owned() };
    let style = pedlook::item_word(name);
    let rest: Vec<&str> = words[at + 1..].iter().copied().take(2).collect();
    let label = match rest.as_slice() {
        [number, look] => format!("{style} {look} {number}"),
        _ => [&[style], rest.as_slice()].concat().join(" "),
    };
    let owner: Vec<&str> = words[..at.saturating_sub(1)]
        .iter()
        .copied()
        .filter(|word| *word != "cs")
        .collect();
    if owner.is_empty() {
        label
    } else {
        format!("{label}, {}", owner.join(" "))
    }
}

/// Every style placed for the body `fit`, the sure ones first; under [`SURE`], the strands are a guess. The first call works for a minute or
/// more; then it is kept in the work folder.
pub fn styles(game_root: &Path, work_dir: &Path, fit: &str) -> Result<Vec<Style>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    let links = hairlink::get(&workspace.work, &archive, &index.entries).map_err(|error| anyhow!(error))?;
    let mut best: BTreeMap<(String, String), f32> = BTreeMap::new();
    for link in links.links.values().flatten() {
        if link.fit != fit || links.uncontested(link).is_empty() {
            continue;
        }
        let known = best.entry((link.part.clone(), link.placeholder.clone())).or_default();
        *known = known.max(link.confidence);
    }
    let mut styles: Vec<Style> = best
        .into_iter()
        .map(|((part, name), confidence)| Style {
            label: label_of(&name),
            part,
            name,
            confidence,
        })
        .collect();
    styles.sort_by(|a, b| {
        let key = |style: &Style| (style.confidence < SURE, style.label.clone(), style.name.clone());
        key(a).cmp(&key(b))
    });
    Ok(styles)
}

/// The marker a strand part of an outfit stands for: by its hair asset for the body `fit`, else by its own marker.
pub(crate) fn marker_of(
    links: &hairlink::HairLinks,
    part: &pedlook::LookPart,
    fit: Option<&str>,
) -> Option<(String, f32)> {
    let guid = part.guid.as_deref().and_then(|guid| u64::from_str_radix(guid, 16).ok());
    let link = match guid {
        Some(guid) => links.resolve(guid, fit)?,
        None => links.by_placeholder(&part.drawable)?,
    };
    Some((link.placeholder.clone(), link.confidence))
}

/// The links between styles and strands (a minute or more the first time).
pub(crate) fn links(game_root: &Path, work_dir: &Path) -> Result<&'static hairlink::HairLinks> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    hairlink::get(&workspace.work, &archive, &index.entries).map_err(|error| anyhow!(error))
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The hair colours of the game (`data.rpf` must have been scanned), by colour, dark to light.
pub fn colours(game_root: &Path, work_dir: &Path) -> Result<Vec<HairColour>> {
    let workspace = Workspace::new(game_root, work_dir);
    let table = hairtone::Table::load_or_build(&workspace).map_err(|error| anyhow!(error))?;
    let mut list: Vec<(u32, HairColour)> = table
        .presets
        .iter()
        // Presets marked so hold no hair colour.
        .filter(|(_, preset)| !preset.flag)
        .map(|(hash, preset)| {
            let shown = [hairtone::display(preset.a), hairtone::display(preset.b)];
            let name = u32::from_str_radix(hash, 16)
                .ok()
                .and_then(|value| crate::names::lookup(game_root, work_dir, value).into_iter().next())
                .map_or_else(|| hash.clone(), |found| found.name);
            let light = shown[0].iter().map(|value| u32::from(*value)).sum();
            (
                light,
                HairColour {
                    hash: hash.clone(),
                    name,
                    colours: shown.map(hex),
                },
            )
        })
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.hash.cmp(&b.1.hash)));
    Ok(list.into_iter().map(|(_, colour)| colour).collect())
}

/// sRGB byte to linear byte: what a GLB's vertex colours hold. The byte 255 stands for `tone`.
fn linear(value: u8, tone: f32) -> u8 {
    ((f32::from(value) / 255.0).powf(2.2) / tone * 255.0).round() as u8
}

/// What the byte 255 should stand for, so that the brightest of `colours` (sRGB) uses it: dark hair would otherwise
/// have a few steps only, and its shades turn red or green.
fn tone(colours: impl IntoIterator<Item = [u8; 3]>) -> f32 {
    let most = colours.into_iter().flatten().max().unwrap_or(0);
    if most == 0 {
        1.0
    } else {
        (f32::from(most) / 255.0).powf(2.2)
    }
}

/// The colour of each guide strand of `groom`, sRGB.
fn strand_colours(
    groom: &Groom,
    worn: &Worn,
    preset: Option<&hairtone::Preset>,
    noise: Option<&hairtone::Noise>,
) -> Vec<[u8; 3]> {
    let one = |colour: [u8; 3]| vec![colour; groom.strands];
    if let Some(colour) = worn.colour {
        return one(colour);
    }
    let Some(preset) = preset else {
        // No colour is known: a dark brown.
        return one([58, 42, 34]);
    };
    let tiling = preset
        .values
        .get(hairtone::TILING)
        .copied()
        .filter(|tiling| *tiling > 0.0)
        .unwrap_or(1.0);
    (0..groom.strands)
        .map(|strand| {
            let mix = match (noise, groom.root_uv.get(strand)) {
                (Some(noise), Some([u, v])) => noise.at([u * tiling, v * tiling]),
                _ => hairtone::scatter(strand),
            };
            hairtone::strand(preset, mix)
        })
        .collect()
}

/// Move `colour` towards `tip` by how far along its strand (0 to 1) a point is, mostly near the end.
fn fade(colour: &mut [u8; 4], tip: [u8; 3], along: f32) {
    let along = along.clamp(0.0, 1.0).powi(2);
    for (value, tip) in colour.iter_mut().zip(tip) {
        *value = (f32::from(*value) + (f32::from(tip) - f32::from(*value)) * along + 0.5) as u8;
    }
}

/// How many strands each piece of a style may have, so that all have `budget` together: thin layers, often the long hair
/// on top, keep all of theirs, and the dense ones share what is left.
fn most_strands(stored: &[usize], budget: f32) -> f32 {
    let mut sorted = stored.to_vec();
    sorted.sort_unstable();
    let mut left = budget;
    for (at, &count) in sorted.iter().enumerate() {
        let fair = left / (sorted.len() - at) as f32;
        if count as f32 > fair {
            return fair;
        }
        left -= count as f32;
    }
    f32::MAX
}

/// How much of a groom's strands to grow, and how wide: fewer are drawn wider, for the same cover.
/// `most` is what a piece may have at most, from [`most_strands`].
fn density(stored: usize, most: f32, points: usize, width: f32, finer: f32) -> (f32, f32) {
    let share = (most / stored.max(1) as f32)
        .min(finer * POINTS / (stored * points).max(1) as f32)
        .min(1.0);
    let base = if width > 0.0 { width } else { 0.0003 };
    (share, base * (1.0 / share.max(0.01)).sqrt().clamp(1.0, 4.0))
}

/// The style `worn` for the body `fit`, grown, as GLBs (one a piece) in the place the game keeps them on the head.
/// Kept in `<work>/characters`.
pub fn style_glbs(game_root: &Path, work_dir: &Path, fit: Option<&str>, worn: &Worn) -> Result<Vec<PathBuf>> {
    design_glbs(game_root, work_dir, fit, worn, &Design::default())
}

/// A barber's design on a style: pictures laid over the scalp by the strands' root UVs, as texture hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Design {
    /// How long the hair is left (white: whole, black: shaved).
    pub length: Option<u64>,
    /// What colour the hair is dyed.
    pub colour: Option<u64>,
    /// One dye (sRGB) for the long hair of the style, or for all of it when it is all short.
    pub dye: Option<[u8; 3]>,
    /// The colour (sRGB) `dye` fades to at the tips.
    pub tip: Option<[u8; 3]>,
    /// The dye is on the short hair too.
    pub all: bool,
}

/// Strands longer than this (metres) are the long hair of a style, not its shaved sides.
const LONG: f32 = 0.012;

/// How long the middle strand of a groom is.
pub(crate) fn middle_length(groom: &Groom) -> f32 {
    let mut lengths = groom.lengths.clone();
    lengths.sort_by(f32::total_cmp);
    lengths.get(lengths.len() / 2).copied().unwrap_or(f32::MAX)
}

/// The picture `hash` of the game's texture stores.
fn picture(game_root: &Path, hash: Option<u64>) -> Result<Option<groom::MatMap>> {
    hash.map(|hash| groom::MatMap::load(game_root, hash).with_context(|| format!("no picture {hash:016x}")))
        .transpose()
}

/// Cuts a strand to `share` of its length, keeping its shape and its number of points.
fn cut(points: &mut [[f32; 3]], share: f32) {
    let whole = points.to_vec();
    let last = whole.len().saturating_sub(1);
    for (index, point) in points.iter_mut().enumerate().skip(1) {
        let at = index as f32 * share.clamp(0.0, 1.0);
        let from = (at as usize).min(last.saturating_sub(1));
        let part = at - from as f32;
        *point = std::array::from_fn(|axis| whole[from][axis] + (whole[from + 1][axis] - whole[from][axis]) * part);
    }
}

/// [`style_glbs`] with a barber's design on it.
pub fn design_glbs(
    game_root: &Path,
    work_dir: &Path,
    fit: Option<&str>,
    worn: &Worn,
    design: &Design,
) -> Result<Vec<PathBuf>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    let links = links(game_root, work_dir)?;
    let link = links
        .links
        .values()
        .flatten()
        .filter(|link| link.placeholder == worn.name && !link.grooms.is_empty())
        .max_by(|a, b| {
            let fits = |link: &hairlink::Link| fit.is_some_and(|fit| link.fit == fit);
            fits(a).cmp(&fits(b)).then(a.confidence.total_cmp(&b.confidence))
        })
        .with_context(|| format!("no strands are known for {}", worn.name))?;
    let mut grooms = links.uncontested(link);
    // Pieces the game lists for this style too, though they came with another: the shaved sides of a mohawk are a buzz cut's.
    let borrowed = link.shared.iter().filter(|piece| !link.grooms.contains(piece));
    if !grooms.is_empty() {
        grooms.extend(borrowed);
    }
    ensure!(
        !grooms.is_empty(),
        "the strands of {} are claimed by other styles",
        worn.name
    );

    let colour = match (worn.colour, &worn.preset) {
        (Some(colour), _) => hex(colour)[1..].to_owned(),
        (None, Some(preset)) => crate::export::file_name(preset),
        (None, None) => "plain".into(),
    };
    let folder = work_dir
        .join("characters")
        .join(format!(
            "{}_{}_still",
            version(&game_root.join(CHARACTER_PARTS)),
            stores_version(game_root)
        ))
        .join("hair")
        .join(crate::export::file_name(&worn.name));
    let folder = if *design == Design::default() {
        folder
    } else {
        folder.join(format!(
            "{:x}_{:x}_{}{}{}",
            design.length.unwrap_or(0),
            design.colour.unwrap_or(0),
            design.dye.map_or_else(String::new, |dye| hex(dye)[1..].to_owned()),
            design
                .tip
                .map_or_else(String::new, |tip| format!("_{}", &hex(tip)[1..])),
            if design.all { "_all" } else { "" }
        ))
    };
    let file = |offset: u64| folder.join(format!("{offset:x}_{colour}.glb"));
    if grooms.iter().all(|offset| file(*offset).is_file()) {
        return Ok(grooms.into_iter().map(file).collect());
    }
    let preset = match (&worn.preset, worn.colour) {
        (Some(hash), None) => hairtone::Table::load_or_build(&workspace)
            .ok()
            .and_then(|table| table.get(u32::from_str_radix(hash, 16).ok()?).cloned())
            .filter(|preset| !preset.flag),
        _ => None,
    };
    let noise = preset
        .as_ref()
        .filter(|preset| preset.texture != 0)
        .and_then(|preset| hairtone::Noise::load(game_root, preset.texture));
    let loaded: Vec<(u64, Groom)> = grooms
        .iter()
        .map(|offset| Ok((*offset, groom::load(&archive, &index.entries, *offset)?)))
        .collect::<Result<_>>()?;
    let lengths = picture(game_root, design.length)?.map(std::sync::Arc::new);
    let dye = picture(game_root, design.colour)?;
    // Thin shaved lines need more strands to be seen.
    let finer = if lengths.is_some() { 2.0 } else { 1.0 };
    let stored: Vec<usize> = loaded.iter().map(|(_, groom)| groom.stored_strands()).collect();
    let most = most_strands(&stored, finer * STRANDS);
    let has_long = loaded.iter().any(|(_, groom)| middle_length(groom) > LONG);
    std::fs::create_dir_all(&folder)?;
    let mut files = Vec::new();
    for (offset, mut groom) in loaded {
        // The design takes the place of the piece's own length picture; a piece without lengths is cut by hand below.
        let limited = groom.limit.hi < f32::MAX && groom.lengths.len() == groom.strands;
        if let Some(lengths) = lengths.as_ref().filter(|_| limited) {
            groom.limit.map = Some(lengths.clone());
        }
        let dyed = design.all || !has_long || middle_length(&groom) > LONG;
        let tip = design.tip.filter(|_| dyed);
        let colours = match design.dye {
            Some(dye) if dyed => vec![dye; groom.strands],
            _ => strand_colours(&groom, worn, preset.as_ref(), noise.as_ref()),
        };
        // A dye picture can hold any colour.
        let tone = if dye.is_some() {
            1.0
        } else {
            tone(colours.iter().copied().chain(tip))
        };
        let tip = tip.map(|tip| tip.map(|value| linear(value, tone)));
        let colours: Vec<[u8; 3]> = colours
            .into_iter()
            .map(|colour| colour.map(|value| linear(value, tone)))
            .collect();
        let stored = groom.stored_strands();
        let extras = serde_json::json!({ "style": worn.name, "confidence": link.confidence, "tone": tone });
        let bytes = if stored > 0 {
            let (share, width) = density(stored, most, groom.points_per_strand, groom.width, finer);
            let mut coat = groom.coat(share);
            if lengths.is_none() && dye.is_none() && tip.is_none() {
                groom.coat_glb(&worn.name, &coat, width, &colours, extras)
            } else {
                let roots = sixng_core::hairexport::coat_uvs(&groom, &coat);
                if let Some(lengths) = lengths.as_ref().filter(|_| !limited) {
                    for (strand, [u, v]) in coat.points.chunks_exact_mut(coat.k).zip(&roots) {
                        cut(strand, lengths.sample_rgba(*u, *v)[0]);
                    }
                }
                let shade = |strand: usize| -> [u8; 4] {
                    if let Some(dye) = &dye {
                        let [r, g, b, _] = dye.sample_rgba(roots[strand][0], roots[strand][1]);
                        let [r, g, b] = [r, g, b].map(|value| linear((value * 255.0 + 0.5) as u8, tone));
                        return [r, g, b, 255];
                    }
                    let guide = coat.guides[strand].0[0] as usize;
                    let [r, g, b] = colours.get(guide).copied().unwrap_or([255; 3]);
                    [r, g, b, 255]
                };
                let faded = |strand: usize, along: f32| -> [u8; 4] {
                    let mut colour = shade(strand);
                    if let Some(tip) = tip {
                        fade(&mut colour, tip, along);
                    }
                    colour
                };
                groom.coat_glb_with(&worn.name, &coat, width, &faded, extras)
            }
        } else {
            groom.ribbon_glb_coloured(&worn.name, 0.0008, &colours, extras)
        };
        let path = file(offset);
        std::fs::write(&path, bytes)?;
        files.push(path);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_hair_keeps_its_shades() {
        let hair = [[30, 22, 18], [26, 20, 17]];
        let tone = tone(hair);
        assert_eq!(linear(30, tone), 255);
        for value in hair.into_iter().flatten() {
            let back = (f32::from(linear(value, tone)) / 255.0 * tone).powf(1.0 / 2.2) * 255.0;
            assert!((back - f32::from(value)).abs() < 0.5, "{value} came back as {back}");
        }
        assert_eq!(super::tone([[0, 0, 0]]), 1.0);
    }

    #[test]
    fn dye_fades_from_root_to_tip() {
        let at = |along| {
            let mut colour = [10, 20, 30, 255];
            fade(&mut colour, [110, 20, 0], along);
            colour
        };
        assert_eq!(at(0.0), [10, 20, 30, 255]);
        assert_eq!(at(0.5), [35, 20, 23, 255]);
        assert_eq!(at(1.0), [110, 20, 0, 255]);
    }

    #[test]
    fn cut_strands_keep_their_root_and_shape() {
        let whole = [[0.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0.0, 2.0, 2.0]];
        let mut same = whole;
        cut(&mut same, 1.0);
        assert_eq!(same, whole);
        let mut half = whole;
        cut(&mut half, 0.5);
        assert_eq!(half, [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 2.0]]);
        let mut none = whole;
        cut(&mut none, 0.0);
        assert_eq!(none, [[0.0; 3]; 3]);
        let mut point = [[1.0; 3]];
        cut(&mut point, 0.5);
        assert_eq!(point, [[1.0; 3]]);
    }

    #[test]
    fn styles_are_called_by_their_words() {
        assert_eq!(label_of("hairlob_fr1_018_wavy_l08_non_sf_n_full"), "hairlob wavy 018");
        assert_eq!(
            label_of("cs_ali_hairdreadlocks_fr1_000_curly_l05_full"),
            "hairdreadlocks curly 000, ali"
        );
        assert_eq!(label_of("odd"), "odd");
    }

    #[test]
    fn thin_layers_keep_their_strands() {
        assert_eq!(most_strands(&[10, 20], 100.0), f32::MAX);
        // 10 stay whole, the other two share the 90 left.
        assert_eq!(most_strands(&[500, 10, 60], 100.0), 45.0);
        assert_eq!(most_strands(&[], 100.0), f32::MAX);
    }

    #[test]
    fn thinner_coats_are_drawn_wider() {
        let (whole, width) = density(1000, f32::MAX, 16, 0.0004, 1.0);
        assert_eq!(whole, 1.0);
        assert!((width - 0.0004).abs() < 1e-7);
        let (some, wider) = density(400_000, 45_000.0, 16, 0.0004, 1.0);
        assert!(some < 0.2 && wider > 0.0008);
        // Nothing stored: no division by zero, a width all the same.
        let (_, width) = density(0, 1.0, 0, 0.0, 1.0);
        assert!(width > 0.0);
    }

    #[test]
    fn colours_are_linear_in_a_glb() {
        assert_eq!([0, 255].map(|value| linear(value, 1.0)), [0, 255]);
        assert!(linear(128, 1.0) < 60);
        assert_eq!(hex([1, 160, 255]), "#01a0ff");
    }
}
