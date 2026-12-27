//! The outfit editor: what a person can wear, in which colours, on which body, and the result as one rigged GLB.
//!
//! An outfit of the game's list is a set of items; each finds a drawable and says how it is finished there: a row of a
//! tint palette, the colours of a garment preset, the face of a head, textures swapped for others. The same drawable
//! comes back with other finishes in other outfits: those are its variants. A person's drawables carry the tag of
//! their fit (`fr1`): whatever else carries it hangs on the same skeleton, and can replace a piece.
//!
//! Hair, brows and beards are strands ([`crate::hair`]). Not drawn: the second and third tints (how the game mixes
//! them is not known), and the hiding of skin under clothes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sixng_core::export::{ExportOptions, Workspace};
use sixng_core::game::ArchiveInfo;
use sixng_core::scan::{ArchiveIndex, Entry};
use sixng_core::shops::CatalogItemState;
use sixng_core::{bodyshape, hairlink, outfit, pedlook, pedtint};

use crate::characters::{CHARACTER_PARTS, label_of_word, parts_index, prepare_outfits};
use crate::hair;
use crate::model::{options, stores_version, version};

/// The archive holding the tint palettes.
pub const PALETTE_ARCHIVE: &str = "textures.rpf";

/// A row of a palette for each of the three tints (255: none). Only the first is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tint {
    /// Hash of the palette's name, 8 hex digits.
    pub palette: String,
    pub rows: [u8; 3],
}

/// How a piece is finished, over its drawable's own materials.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Finish {
    pub tint: Option<Tint>,
    /// Colours of its garment preset, per sub-material; they win over the tint.
    pub colours: Vec<Option<[u8; 3]>>,
    /// Faces a head may take (colour and normal textures, hex), best first.
    pub skins: Vec<(String, String)>,
    /// Textures swapped for others (hex).
    pub remap: Vec<(String, String)>,
    /// Its garment preset (hex): the fabric, and the layers of prints and trims its colours are for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// One colour for all of it, in place of a preset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flat: Option<[u8; 3]>,
    /// Prints put on it (hex names of designs).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prints: Vec<String>,
    /// The tint is the item's own, so it also colours a ready-painted picture of its cloth.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tints_paint: bool,
}

/// One piece of an outfit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Piece {
    /// Where it is worn: `top`, `feet`, `hat`… One piece a slot (a second one gets a number).
    pub slot: String,
    /// Offset of its drawable in `packs.rpf`.
    pub offset: u64,
    pub name: String,
    pub label: String,
    pub finish: Finish,
    /// The word of its colour, when its item has one (`black`, `khaki`).
    pub colour: Option<String>,
}

/// One outfit of the game's list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dressed {
    pub id: String,
    pub label: String,
    /// The body-shape preset the game gives it, by name.
    pub body_shape: Option<String>,
    pub pieces: Vec<Piece>,
    /// Its hair, brows, lashes and beard, those whose strands are known.
    pub hair: Vec<HairPiece>,
    /// Strand pieces whose strands are not known, and items no drawable was found for.
    pub strands: usize,
    pub unresolved: usize,
}

/// Hair an outfit comes with.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HairPiece {
    /// `hair`, `brows`, `lashes`, `beard`…
    pub slot: String,
    /// The style ([`crate::hair::Style`]).
    pub name: String,
    /// The game's colour for it, when it names one.
    pub preset: Option<String>,
    pub confidence: f32,
}

/// An outfit as a model.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutfitModel {
    /// What the 3D view loads: the GLB, or a manifest of it and its hair.
    pub model: PathBuf,
    /// The rigged GLB, and the hair's.
    pub glb: PathBuf,
    pub hair: Vec<PathBuf>,
    /// Styles that could not be grown, and why.
    pub missing: Vec<String>,
}

/// What a person is dressed in by the game.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Wardrobe {
    /// Tag of the body its drawables fit (`fr1`).
    pub fit: Option<String>,
    pub outfits: Vec<Dressed>,
    /// How the outfits were found when the list does not name this person.
    pub note: Option<String>,
}

/// A drawable that fits the same body.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub slot: String,
    pub offset: u64,
    pub name: String,
    pub label: String,
    /// The character it is named after; none for what anyone wears.
    pub owner: Option<String>,
}

/// A tint palette, and the colour each of its rows gives at mid shade (`#rrggbb`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub hash: String,
    pub name: String,
    pub rows: Vec<String>,
}

/// A piece as it is to be worn.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Choice {
    pub offset: u64,
    #[serde(default)]
    pub finish: Finish,
}

/// The finest copy of every named drawable that hangs on a body, by lower-case name (of the others, the biggest). A
/// drawable is stored once per level of detail, and the copy with the two middle levels is often bigger than the finest.
fn drawables<'a>(archive: &ArchiveInfo, index: &'a ArchiveIndex) -> BTreeMap<String, &'a Entry> {
    let mut copies: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for entry in index
        .entries
        .iter()
        .filter(|entry| entry.rtype.as_deref() == Some("dr"))
    {
        let Some(name) = entry.name.as_ref() else { continue };
        copies.entry(name.to_ascii_lowercase()).or_default().push(entry);
    }
    // Telling the levels apart means reading every copy, so it is done once a run.
    static FINEST: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, u64>>>> = OnceLock::new();
    let mut known = FINEST
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let finest = known.entry(archive.path.clone()).or_insert_with(|| {
        let worn: Vec<_> = copies
            .iter()
            .filter(|(name, copies)| copies.len() > 1 && fit_of(name).is_some())
            .collect();
        let finest = worn.into_par_iter().filter_map(|(name, copies)| {
            let copies = copies.iter().map(|&entry| (name.clone(), entry));
            Some((name.clone(), outfit::dedupe_lod0(archive, copies).get(name)?.off))
        });
        finest.collect()
    });
    let mut best = outfit::dedupe(
        copies
            .iter()
            .flat_map(|(name, all)| all.iter().map(|&entry| (name.clone(), entry))),
    );
    for (name, entry) in &mut best {
        let Some(offset) = finest.get(name) else { continue };
        if let Some(fine) = copies[name].iter().find(|copy| copy.off == *offset) {
            *entry = fine;
        }
    }
    best
}

/// The same watch with its face: the ones the shops sell (`s01_`) are cases without dial and hands, though the dial is
/// painted in their pictures. The plain model is laid out alike, and items of the wardrobe also put it under the
/// pictures of the `s01_` one.
fn with_face(name: &str) -> Option<&str> {
    // Lucia's own watch goes by another name: every vertex of the case sold lies on it, with the same layout.
    if name == "s01_watchdress_fr1_030_regular_ws00_full" {
        return Some("player_story000_00_watchdress_fr1_000_regular_ws00_full");
    }
    name.strip_prefix("s01_")
        .filter(|plain| pedlook::slot_of(plain) == "watch")
}

/// Colour and bump textures a drawable binds.
type Bound = (Option<u64>, Option<u64>);

/// Lets `finish`, meant for a drawable that binds the textures `asked`, give the same pictures to one that binds
/// `drawn`.
fn wear_pictures_of(finish: &mut Finish, drawn: Bound, asked: Bound) {
    for (from, to) in [(drawn.0, asked.0), (drawn.1, asked.1)] {
        let (Some(from), Some(to)) = (from, to) else { continue };
        let worn = finish.remap.iter().find(|(old, _)| parse_hex(old) == Some(to));
        let to = worn.and_then(|(_, new)| parse_hex(new)).unwrap_or(to);
        if from != to && !finish.remap.iter().any(|(old, _)| parse_hex(old) == Some(from)) {
            finish.remap.push((format!("{from:016x}"), format!("{to:016x}")));
        }
    }
}

/// The JSON of a GLB of `drawn` with its parts named as those of `asked`, which it stands in for.
fn named_as(json: &mut serde_json::Value, drawn: &str, asked: &str) {
    for list in ["meshes", "nodes", "materials"] {
        for thing in json
            .get_mut(list)
            .and_then(|list| list.as_array_mut())
            .into_iter()
            .flatten()
        {
            let Some(rest) = thing["name"].as_str().and_then(|name| name.strip_prefix(drawn)) else {
                continue;
            };
            if rest.is_empty() || rest.starts_with('/') {
                thing["name"] = format!("{asked}{rest}").into();
            }
        }
    }
}

/// Colour textures that stand for "none" in the wardrobe, and pictures left from another look of the garment, which
/// contradict the fabric recipe of every item that names them.
const NO_SKIN: [&str; 8] = [
    "2e67967223889f9d",
    "d2288f458ac8c7e2",
    "4a7fbf78bf9ea400",
    // A red cap, on a black and a black and scarlet one.
    "9e8759e06d4c7524",
    // Plain dark joggers, on a navy and a charcoal pair with striped sides.
    "742d240e5e19e66a",
    // A black cap, on one of fuchsia lace.
    "718a481461a060b0",
    // Plain dark shorts, on ones in white camouflage.
    "4b1e1d156a52f79b",
    // A brown hat with pale green parts, on a dark brown one.
    "5043a196905b554f",
];

/// How an item is worn in `state`, when it has several models. States that share a model (they only hide other parts of
/// it) are one way, so a number that tells such states apart goes.
fn way(states: &[CatalogItemState], state: &CatalogItemState) -> Option<String> {
    let plain = |label: &str| label.rsplit_once(" (#").map_or(label, |(name, _)| name).to_owned();
    let mut others = states
        .iter()
        .filter(|other| !other.drawable.eq_ignore_ascii_case(&state.drawable))
        .peekable();
    others.peek()?;
    let name = plain(&state.label);
    Some(if others.any(|other| plain(&other.label) == name) {
        state.label.clone()
    } else {
        name
    })
}

pub(crate) fn finish_of(part: &pedlook::LookPart) -> Finish {
    let head = part.slot == "head";
    let garment = !head && !matches!(part.slot.as_str(), "body upper" | "body lower");
    let has_colours = part.preset_colours.iter().any(Option::is_some);
    // With a preset only the item's own texture counts, not those of the item it is a variant of.
    let own = if part.preset.is_some() { 1 } else { usize::MAX };
    Finish {
        tint: part.tint.as_ref().map(|tint| Tint {
            palette: tint.palette.clone(),
            rows: tint.rows,
        }),
        colours: part.preset_colours.clone(),
        skins: if head {
            part.skins.clone()
        } else if garment {
            let real = |skin: &&(String, String)| !NO_SKIN.contains(&skin.0.as_str());
            part.skins.iter().take(own).filter(real).cloned().collect()
        } else {
            // The skin of a body part.
            part.skins.clone()
        },
        remap: if head || garment {
            part.tex_remap.clone()
        } else {
            Vec::new()
        },
        preset: part.preset.clone().filter(|_| has_colours),
        flat: part.colour.filter(|_| !has_colours).map(|[_, r, g, b]| [r, g, b]),
        prints: if garment { part.decorations.clone() } else { Vec::new() },
        tints_paint: false,
    }
}

/// A slot's name, numbered when the outfit already fills it.
fn numbered(seen: &mut HashMap<String, usize>, slot: &str) -> String {
    let count = seen.entry(slot.to_owned()).or_default();
    *count += 1;
    if *count == 1 {
        slot.to_owned()
    } else {
        format!("{slot} {count}")
    }
}

fn dressed(
    look: &pedlook::Look,
    by_name: &BTreeMap<String, &Entry>,
    links: Option<&hairlink::HairLinks>,
) -> Vec<Dressed> {
    look.outfits
        .iter()
        .map(|outfit| {
            let mut seen = HashMap::new();
            let pieces: Vec<Piece> = outfit
                .parts
                .iter()
                .filter(|part| !part.strands)
                .filter_map(|part| {
                    let entry = by_name.get(&part.drawable)?;
                    Some(Piece {
                        slot: numbered(&mut seen, &part.slot),
                        offset: entry.off,
                        name: part.drawable.clone(),
                        label: label_of_word(pedlook::item_word(&part.drawable)),
                        finish: finish_of(part),
                        colour: part.colour_tag.map(str::to_owned),
                    })
                })
                .collect();
            let strands = outfit.parts.iter().filter(|part| part.strands).count();
            let mut seen = HashMap::new();
            let hair: Vec<HairPiece> = outfit
                .parts
                .iter()
                // Body hair is fine fuzz in the game: at the width of hair it reads as fur.
                .filter(|part| part.strands && part.slot != "body hair")
                .filter_map(|part| {
                    let (name, confidence) = hair::marker_of(links?, part, look.fit.as_deref())?;
                    (confidence >= hair::SURE).then(|| HairPiece {
                        slot: numbered(&mut seen, &part.slot),
                        name,
                        preset: part.hair_preset.clone(),
                        confidence,
                    })
                })
                .collect();
            Dressed {
                id: outfit.id.clone(),
                label: if outfit.label.is_empty() {
                    format!("outfit {}", outfit.id)
                } else {
                    outfit.label.clone()
                },
                // Some presets only say that there is one.
                body_shape: outfit
                    .body_shape
                    .clone()
                    .filter(|name| !matches!(name.as_str(), "true" | "false")),
                strands: strands - hair.len(),
                hair,
                unresolved: outfit.unresolved.len(),
                pieces,
            }
        })
        .filter(|outfit| !outfit.pieces.is_empty())
        .collect()
}

/// What the game dresses `name` in. The very first call reads the whole wardrobe (minutes).
pub fn wardrobe(game_root: &Path, work_dir: &Path, name: &str) -> Result<Wardrobe> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let name = name.to_ascii_lowercase();
    ensure!(
        !outfit::is_animal(&name),
        "animals have no outfits: their parts make them"
    );
    prepare_outfits(game_root, work_dir, |_, _| {})?;
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    let look = pedlook::look(game_root, &archive, &index, &name).map_err(|error| anyhow!(error))?;
    // Hair is a help: without it one still dresses.
    let links = hair::links(game_root, work_dir).ok();
    let outfits = dressed(&look, &drawables(&archive, &index), links);
    ensure!(
        !outfits.is_empty(),
        "none of the parts of {name}'s outfits were found in {CHARACTER_PARTS}"
    );
    // The list may not say the fit: the pieces do.
    let fit = look.fit.clone().or_else(|| {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for fit in outfits
            .iter()
            .flat_map(|outfit| &outfit.pieces)
            .filter_map(|piece| fit_of(&piece.name))
        {
            *counts.entry(fit.to_owned()).or_default() += 1;
        }
        counts.into_iter().max_by_key(|(_, count)| *count).map(|(fit, _)| fit)
    });
    Ok(Wardrobe {
        fit,
        outfits,
        note: look.note,
    })
}

/// The designs (tattoos, makeup, prints) on `name` in any of their outfits, by their hash.
pub(crate) fn designs_worn(game_root: &Path, work_dir: &Path, name: &str) -> Result<HashSet<String>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    let look = pedlook::look(game_root, &archive, &index, name).map_err(|error| anyhow!(error))?;
    let parts = look.outfits.iter().flat_map(|outfit| &outfit.parts);
    Ok(parts.flat_map(|part| part.decorations.iter().cloned()).collect())
}

/// The fit tag of a drawable's name.
fn fit_of(name: &str) -> Option<&str> {
    name.split('_').find(|token| outfit::is_fit(token))
}

/// Whether a drawable is a piece one wears whole: not the cut copy worn under another, not the first-person one, and
/// not the marker of strand hair, nor a part of a shop's mannequin or a hidden helper shape, which the game lists too.
fn is_whole(name: &str) -> bool {
    !name.starts_with("mannequin")
        && !name.starts_with("scextrahidden")
        && !name.contains("_cull")
        && !name.ends_with("_fp")
        && !name.contains("_fp_")
        && (is_hair_accessory(name) || !pedlook::is_strand_word(pedlook::item_word(name)))
}

/// The hairstyles, beards, brows and lashes of the barbershop: their markers, lower case.
pub fn barber_styles(game_root: &Path, work_dir: &Path) -> Result<std::collections::HashSet<String>> {
    let workspace = sixng_core::export::Workspace::new(game_root, work_dir);
    let list = sixng_core::shops::ShopCatalog::load_or_build(game_root, &workspace.work)?;
    let items = list.items.iter().filter(|item| {
        // The parts of a set of facial hair (mustache, chin, side whiskers) are only sold as part of the set.
        let strands = |name: &String| pedlook::is_strand_word(pedlook::item_word(&name.trim().to_ascii_lowercase()));
        item.kind == sixng_core::shops::CatalogKind::Barbershop || item.drawable.as_ref().is_some_and(strands)
    });
    Ok(items
        .flat_map(|item| {
            item.drawable
                .iter()
                .chain(item.states.iter().map(|state| &state.drawable))
        })
        .map(|name| name.trim().to_ascii_lowercase())
        .collect())
}

/// A look of the game's wardrobe: an item in one of its colours, worn in one of its ways.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Its id in the wardrobe, 8 hex digits.
    pub id: String,
    pub slot: String,
    pub name: String,
    pub label: String,
    pub colour: Option<String>,
    /// The way it is worn (`Backwards`, `Untucked`), when there are several.
    pub state: Option<String>,
    pub owner: Option<String>,
    pub choice: Choice,
}

/// The drawables (lower case) with a ready-painted picture that several items share while each asks for tints of its own,
/// with that picture: silver, gold and rose gold chains cannot all look like it. `looks` has each item's drawable,
/// tint and first two pictures.
fn shared_paint<'a>(
    looks: impl Iterator<Item = (&'a str, (&'a str, [u8; 3]), &'a str)>,
) -> std::collections::HashSet<(String, String)> {
    let mut tints: HashMap<(String, String), std::collections::HashSet<(String, [u8; 3])>> = HashMap::new();
    for (drawable, (palette, rows), paint) in looks {
        tints
            .entry((drawable.trim().to_ascii_lowercase(), paint.to_owned()))
            .or_default()
            .insert((palette.to_owned(), rows));
    }
    tints
        .into_iter()
        .filter(|(_, tints)| tints.len() > 1)
        .map(|(key, _)| key)
        .collect()
}

/// Whether the item `id` names a tint of its own, palette and rows, over a picture. A tint it takes over from the item
/// it is a variant of, or one without a palette, says nothing about its picture; a palette the game does not have leaves
/// it as painted.
fn tints_paint(id: &str, look: &sixng_core::shops::ItemStyling) -> bool {
    look.preset.is_none()
        && !look.tint_default_palette
        && look.tint_rows.is_some_and(|rows| rows[0] != 255)
        && look
            .tint_from_item
            .as_deref()
            .is_some_and(|from| from.eq_ignore_ascii_case(id))
}

/// Every look the wardrobe of the game has for the body `fit`: the usual way of wearing each item first. With `wanted`,
/// all the looks of those items (by id) and no others.
pub fn items(
    game_root: &Path,
    work_dir: &Path,
    fit: &str,
    wanted: Option<&std::collections::HashSet<String>>,
) -> Result<Vec<Item>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let by_name = drawables(&workspace.resolve(CHARACTER_PARTS)?, &index);
    let list = sixng_core::shops::ShopCatalog::load_or_build(game_root, &workspace.work)?;
    let shared = shared_paint(list.items.iter().filter_map(|item| {
        let look = item.styling.as_ref()?;
        let tint = (
            look.tint_palette.as_deref()?,
            look.tint_rows.filter(|rows| rows[0] != 255)?,
        );
        (look.preset.is_none() && look.skins.len() > 1).then_some(())?;
        Some((item.drawable.as_deref()?, tint, look.skins[0].0.as_str()))
    }));
    // A map of where each tint goes, not a picture.
    let mask = |skin: &(String, String)| {
        parse_hex(&skin.0)
            .filter(|&colour| !sixng_core::clothskin::is_placeholder_albedo(colour))
            .and_then(|colour| sixng_core::ttpf::global(game_root).get(colour))
            .is_some_and(|(_, texture)| {
                !sixng_core::clothskin::is_srgb_format(texture.dxgi_format) && texture.width > 8 && texture.height > 8
            })
    };
    let known_palette = |finish: &Finish| {
        let hash = finish
            .tint
            .as_ref()
            .and_then(|tint| u32::from_str_radix(&tint.palette, 16).ok());
        hash.is_some_and(|hash| pedtint::palettes(game_root).is_ok_and(|known| known.contains_key(&hash)))
    };
    let mut found = Vec::new();
    for item in list
        .items
        .iter()
        .filter(|item| {
            // The headbands and clips of hairstyles are sold by the barbers, but they are worn like clothes.
            let accessory = |name: &String| is_hair_accessory(&name.trim().to_ascii_lowercase());
            item.kind == sixng_core::shops::CatalogKind::Clothing || item.drawable.as_ref().is_some_and(accessory)
        })
        .filter(|item| wanted.is_none_or(|ids| ids.contains(&item.id)))
    {
        let usual = item.drawable.iter().map(|name| (name.as_str(), true));
        let others = item.states.iter().map(|state| (state.drawable.as_str(), false));
        let mut seen = std::collections::HashSet::new();
        for (name, usual) in usual.chain(others) {
            let name = name.trim().to_ascii_lowercase();
            if fit_of(&name) != Some(fit) || !is_whole(&name) || !seen.insert(name.clone()) {
                continue;
            }
            let Some(entry) = by_name.get(&name) else { continue };
            let state = item
                .states
                .iter()
                .find(|state| state.drawable.eq_ignore_ascii_case(&name));
            let picked = if usual { None } else { Some(name.as_str()) };
            let Some(part) = item.to_look_part_for_state(&workspace.work, picked) else {
                continue;
            };
            let mut finish = finish_of(&part);
            finish.tints_paint = item.styling.as_ref().is_some_and(|look| tints_paint(&item.id, look));
            // The stored colour is the average of the item (black with white spikes: grey); its own tints say where.
            if finish.tints_paint && finish.skins.first().is_some_and(mask) && known_palette(&finish) {
                finish.flat = None;
            }
            if finish.tint.is_some()
                && finish.skins.len() > 1
                && shared.contains(&(name.clone(), finish.skins[0].0.clone()))
                && mask(&finish.skins[1])
            {
                let (paint, _) = finish.skins.remove(0);
                for (_, to) in finish.remap.iter_mut().filter(|(_, to)| *to == paint) {
                    to.clone_from(&finish.skins[0].0);
                }
            }
            found.push((
                !usual,
                Item {
                    id: item.id.clone(),
                    slot: if is_hair_accessory(&name) {
                        "hair accessory".into()
                    } else {
                        part.slot.clone()
                    },
                    label: label_of_word(pedlook::item_word(&name)),
                    colour: part.colour_tag.map(str::to_owned),
                    state: state.and_then(|state| way(&item.states, state)),
                    owner: outfit::outfit_prefix(&name),
                    choice: Choice {
                        offset: entry.off,
                        finish,
                    },
                    name,
                },
            ));
        }
    }
    // An item without a look of its own is the blank the others are made from, unless it is all there is.
    let has_look = |finish: &Finish| {
        let painted = |skin: &(String, String)| {
            parse_hex(&skin.0)
                .and_then(|colour| sixng_core::ttpf::global(game_root).get(colour))
                .is_some_and(|(_, texture)| sixng_core::clothskin::is_srgb_format(texture.dxgi_format))
        };
        finish.tint.is_some()
            || finish.flat.is_some()
            || finish.colours.iter().any(Option::is_some)
            || finish.skins.iter().any(painted)
            || !finish.remap.is_empty()
    };
    let looks: std::collections::HashSet<u64> = found
        .iter()
        .filter(|(_, item)| has_look(&item.choice.finish))
        .map(|(_, item)| item.choice.offset)
        .collect();
    found.retain(|(_, item)| wanted.is_some() || !looks.contains(&item.choice.offset) || has_look(&item.choice.finish));
    found.sort_by(|a, b| {
        (a.0, &a.1.slot, &a.1.name, &a.1.colour, &a.1.id).cmp(&(b.0, &b.1.slot, &b.1.name, &b.1.colour, &b.1.id))
    });
    Ok(found.into_iter().map(|(_, item)| item).collect())
}

/// A garment only passers-by wear, as their outfits describe it: the wardrobe does not list it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Found {
    /// Its id, 8 hex digits.
    pub id: String,
    pub drawable: String,
    #[serde(default)]
    pub colour: Option<String>,
    #[serde(default)]
    pub finish: Finish,
}

/// Those of `list` that fit the body `fit`, as items of the wardrobe.
pub fn found_items(game_root: &Path, work_dir: &Path, fit: &str, list: &[Found]) -> Result<Vec<Item>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    let by_name = drawables(&workspace.resolve(CHARACTER_PARTS)?, &index);
    Ok(list
        .iter()
        .filter_map(|found| {
            let name = found.drawable.trim().to_ascii_lowercase();
            if fit_of(&name) != Some(fit) || !is_whole(&name) {
                return None;
            }
            Some(Item {
                id: found.id.clone(),
                slot: pedlook::slot_of(&name),
                label: label_of_word(pedlook::item_word(&name)),
                colour: found.colour.clone(),
                state: None,
                owner: None,
                choice: Choice {
                    offset: by_name.get(&name)?.off,
                    finish: found.finish.clone(),
                },
                name,
            })
        })
        .collect())
}

/// Whether a drawable is the cut copy of a garment the game draws where another garment hides part of it.
pub(crate) fn is_cut(name: &str) -> bool {
    name.contains("_cull_") && !name.starts_with("hand_") && !name.starts_with("feet_") && !name.contains("_fp")
}

/// Every drawable that hangs on the body `fit`, by slot and name; with `cuts` the cut copies ([`is_cut`]) instead.
pub fn candidates(game_root: &Path, work_dir: &Path, fit: &str, cuts: bool) -> Result<Vec<Candidate>> {
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    ensure!(outfit::is_fit(fit), "{fit} is not the tag of a body");
    let mut found: Vec<Candidate> = drawables(&workspace.resolve(CHARACTER_PARTS)?, &index)
        .into_iter()
        .filter(|(name, _)| fit_of(name) == Some(fit) && if cuts { is_cut(name) } else { is_whole(name) })
        .map(|(name, entry)| Candidate {
            slot: pedlook::slot_of(&name),
            offset: entry.off,
            label: label_of_word(pedlook::item_word(&name)),
            owner: outfit::outfit_prefix(&name),
            name,
        })
        .collect();
    found.sort_by(|a, b| (&a.slot, &a.name).cmp(&(&b.slot, &b.name)));
    Ok(found)
}

/// The tint palettes of `textures.rpf` (which must have been scanned), by name.
pub fn palettes(game_root: &Path, work_dir: &Path) -> Result<Vec<Palette>> {
    let _ = Workspace::new(game_root, work_dir);
    let loaded = pedtint::palettes(game_root).map_err(|error| anyhow!(error))?;
    let mut list: Vec<Palette> = loaded
        .iter()
        .map(|(hash, palette)| Palette {
            hash: format!("{hash:08x}"),
            name: pedtint::palette_name(*hash).map_or_else(|| format!("{hash:08x}"), str::to_owned),
            // Row 255 is "no tint".
            rows: (0..=254u8)
                .take(palette.h)
                .map(|row| {
                    let [r, g, b] = palette.sample(row, 128);
                    format!("#{r:02x}{g:02x}{b:02x}")
                })
                .collect(),
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(list)
}

/// The sliders of the body: their names, and whether each goes below zero.
pub fn body_controls() -> Vec<(String, bool)> {
    // The spec's two words for all of them are how their names are known.
    let named = |spec: &str| bodyshape::parse_spec(spec).unwrap_or_default();
    let mut controls: Vec<(String, bool)> = named("allweight=1").into_iter().map(|(name, _)| (name, true)).collect();
    controls.extend(named("allmuscle=1").into_iter().map(|(name, _)| (name, false)));
    controls
}

fn parse_hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text, 16).ok()
}

/// The bump map of a woman's upper body. Some cuts of the model (`hand_fr1_000_full`) bind the one of a man's legs
/// and the wardrobe names none; the others (`hand_fr1_000_nude_cull`) bind this one.
fn upper_body_bumps(name: &str) -> Option<u64> {
    name.starts_with("hand_fr1_").then_some(0x9d33_7dab_ca63_6906)
}

/// Puts the finishes of `pieces` (by lower-case drawable name) and the body into what an export is told.
fn finish_options(
    game_root: &Path,
    base: &mut ExportOptions,
    pieces: &[(String, &Finish)],
    body: &[(String, f32)],
) -> Result<()> {
    for (name, finish) in pieces {
        if let Some(tint) = &finish.tint
            && let Ok(palette) = u32::from_str_radix(&tint.palette, 16)
        {
            base.ped_tints.insert(name.clone(), (palette, tint.rows));
            if finish.tints_paint {
                base.paint_tints.insert(name.clone());
            }
        }
        if finish.colours.iter().any(Option::is_some) {
            base.part_colours.insert(name.clone(), finish.colours.clone());
        }
        if let Some(preset) = finish
            .preset
            .as_deref()
            .and_then(|text| u32::from_str_radix(text, 16).ok())
        {
            base.part_presets.insert(name.clone(), preset);
        }
        if let Some(colour) = finish.flat {
            base.part_flat_colours.insert(name.clone(), colour);
        }
        let prints: Vec<u32> = finish
            .prints
            .iter()
            .filter_map(|text| u32::from_str_radix(text, 16).ok())
            .collect();
        if !prints.is_empty() {
            base.part_decorations.insert(name.clone(), prints);
        }
        // Over a preset only a ready-painted texture goes; the others are its shades.
        let painted = |colour: u64| {
            finish.preset.is_none()
                || sixng_core::ttpf::global(game_root)
                    .get(colour)
                    .is_some_and(|(_, texture)| {
                        sixng_core::clothskin::is_srgb_format(texture.dxgi_format)
                            && texture.width > 8
                            && texture.height > 8
                    })
        };
        if matches!(pedlook::slot_of(name).as_str(), "body upper" | "body lower") {
            // Its own bump map too: the one bound can be a stand-in, such as one of legs on an upper body.
            let stored = |texture: u64| sixng_core::ttpf::global(game_root).get(texture).is_some();
            let skin = finish.skins.iter().find_map(|(colour, normal)| {
                let colour = parse_hex(colour).filter(|&colour| stored(colour))?;
                let normal = parse_hex(normal)
                    .filter(|&normal| normal != 0)
                    .or_else(|| upper_body_bumps(name));
                Some((colour, normal.filter(|&normal| stored(normal)).unwrap_or(0)))
            });
            if let Some(skin) = skin {
                base.part_albedo.insert(name.clone(), skin);
            }
            continue;
        }
        let skins: Vec<(u64, u64)> = finish
            .skins
            .iter()
            .filter_map(|(colour, normal)| Some((parse_hex(colour)?, parse_hex(normal).unwrap_or(0))))
            .filter(|(colour, _)| painted(*colour))
            .collect();
        if !skins.is_empty() {
            base.part_skins.insert(name.clone(), skins);
        }
        for (from, to) in &finish.remap {
            if let (Some(from), Some(to)) = (parse_hex(from), parse_hex(to)) {
                base.tex_remap.insert(from, to);
            }
        }
    }
    let spec: Vec<String> = body
        .iter()
        .filter(|(_, value)| value.is_finite() && value.abs() > 0.001)
        .map(|(name, value)| format!("{name}={value:.3}"))
        .collect();
    base.body_shape = bodyshape::parse_spec(&spec.join(",")).map_err(|error| anyhow!(error))?;
    Ok(())
}

/// A number for a look: the same pieces, finishes and body give the same one.
fn look_key(pieces: &[Choice], body: &[(String, f32)]) -> Result<u64> {
    let mut pieces = pieces.to_vec();
    pieces.sort_by_key(|piece| piece.offset);
    let mut body: Vec<(String, f32)> = body.iter().filter(|(_, value)| value.abs() > 0.001).cloned().collect();
    body.sort_by(|a, b| a.0.cmp(&b.0));
    let text = serde_json::to_string(&(pieces, body))?;
    Ok(text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    }))
}

/// Assemblies under way: one at a time, so a burst of edits does not export the same textures in parallel.
fn one_at_a_time() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Mutex::default)
}

/// `name` wearing `pieces` on the body `body` (controls and values), as one rigged GLB. Kept in `<work>/characters`
/// with the textures its looks share, until the archives it comes from change.
pub fn outfit_glb(
    game_root: &Path,
    work_dir: &Path,
    name: &str,
    pieces: &[Choice],
    body: &[(String, f32)],
) -> Result<PathBuf> {
    let _one = one_at_a_time().lock().unwrap_or_else(PoisonError::into_inner);
    outfit_glb_in(game_root, work_dir, name, "", pieces, body)
}

/// [`outfit_glb`] in the folder `<name><desk>` of its own, so that several can work side by side, each at its desk.
pub(crate) fn outfit_glb_in(
    game_root: &Path,
    work_dir: &Path,
    name: &str,
    desk: &str,
    pieces: &[Choice],
    body: &[(String, f32)],
) -> Result<PathBuf> {
    ensure!(!pieces.is_empty(), "nothing is worn");
    crate::model::prune_stale_exports(game_root, work_dir);
    let name = crate::export::file_name(&name.to_ascii_lowercase());
    let (workspace, index) = parts_index(game_root, work_dir, |_, _, _| {})?;
    // Watches without a face give way to the same ones with it, under their own names.
    let part_at = |offset: u64| {
        let mut parts = index
            .entries
            .iter()
            .filter(|entry| entry.rtype.as_deref() == Some("dr"));
        parts.find(|entry| entry.off == offset)
    };
    let mut pieces = pieces.to_vec();
    let mut stand_ins = Vec::new();
    for piece in &mut pieces {
        let Some(asked) = part_at(piece.offset)
            .and_then(|entry| entry.name.as_deref())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        let Some(plain) = with_face(&asked) else { continue };
        let copies = index.entries.iter().filter(|entry| {
            let named = |name: &String| name.eq_ignore_ascii_case(plain);
            entry.rtype.as_deref() == Some("dr") && entry.name.as_ref().is_some_and(named)
        });
        // Each level of detail is a part of its own, and the largest is not always the finest.
        let copies = copies.map(|entry| (plain.to_owned(), entry));
        if let Some(faced) = outfit::dedupe_lod0(&workspace.resolve(CHARACTER_PARTS)?, copies).get(plain) {
            piece.offset = faced.off;
            let bound = |name: &str| sixng_core::shops::bound_drawable_slots(&workspace.work, name);
            wear_pictures_of(&mut piece.finish, bound(plain), bound(&asked));
            stand_ins.push((plain.to_owned(), asked));
        }
    }
    let pieces = &pieces[..];
    let out = work_dir
        .join("characters")
        .join(format!(
            "{}_{}_still",
            version(&game_root.join(CHARACTER_PARTS)),
            stores_version(game_root)
        ))
        .join(format!("{name}{desk}"))
        .join(format!("outfit_{:016x}.glb", look_key(pieces, body)?));
    if out.is_file() {
        return Ok(out);
    }
    let mut seen = std::collections::HashSet::new();
    let worn: Vec<(&Entry, &Finish)> = pieces
        .iter()
        .filter(|piece| seen.insert(piece.offset))
        .map(|piece| {
            part_at(piece.offset)
                .map(|entry| (entry, &piece.finish))
                .with_context(|| format!("no part at {:#x} in {CHARACTER_PARTS}", piece.offset))
        })
        .collect::<Result<_>>()?;
    let finishes: Vec<(String, &Finish)> = worn
        .iter()
        .map(|(entry, finish)| (entry.name.clone().unwrap_or_default().to_ascii_lowercase(), *finish))
        .collect();
    let selection: Vec<&Entry> = worn.iter().map(|(entry, _)| *entry).collect();
    let archive = workspace.resolve(CHARACTER_PARTS)?;
    let folder = out.parent().context("the outfit's path has no folder")?;
    for force in [false, true] {
        let mut told = options(folder, force)?;
        finish_options(game_root, &mut told, &finishes, body)?;
        outfit::export_outfit(&archive, &selection, &name, &out, &told, &[], false, true)?;
        if out.is_file() {
            if !stand_ins.is_empty() {
                let glb = std::fs::read(&out)?;
                let (mut json, end) = crate::clothes_export::glb_json(&glb)?;
                for (drawn, asked) in &stand_ins {
                    named_as(&mut json, drawn, asked);
                }
                std::fs::write(&out, crate::clothes_export::with_json(&glb, &json, end)?)?;
            }
            return Ok(out);
        }
    }
    Err(anyhow!("SixNG exported no mesh for this outfit"))
}

/// `name` dressed ([`outfit_glb`]) with its hair: `fit` is the body's tag.
pub fn outfit_model(
    game_root: &Path,
    work_dir: &Path,
    name: &str,
    pieces: &[Choice],
    body: &[(String, f32)],
    fit: Option<&str>,
    worn: &[hair::Worn],
) -> Result<OutfitModel> {
    let glb = outfit_glb(game_root, work_dir, name, pieces, body)?;
    let mut grown = Vec::new();
    let mut missing = Vec::new();
    for style in worn {
        match hair::style_glbs(game_root, work_dir, fit, style) {
            Ok(files) => grown.extend(files),
            Err(error) => missing.push(format!("{}: {error:#}", style.name)),
        }
    }
    if grown.is_empty() {
        return Ok(OutfitModel {
            model: glb.clone(),
            glb,
            hair: grown,
            missing,
        });
    }
    // Both stand in the same space: a manifest places them as they are.
    let key = grown.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, file| {
        file.to_string_lossy().bytes().fold(hash, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    });
    let stem = glb.file_stem().unwrap_or_default().to_string_lossy();
    let model = glb.with_file_name(format!("{stem}_{key:016x}.outfit.json"));
    let identity: [f32; 16] = std::array::from_fn(|index| if index % 5 == 0 { 1.0 } else { 0.0 });
    let models: Vec<serde_json::Value> = std::iter::once(&glb)
        .chain(&grown)
        .map(|file| serde_json::json!({ "name": file.file_stem().unwrap_or_default().to_string_lossy(), "glb": file, "matrix": identity }))
        .collect();
    std::fs::write(
        &model,
        serde_json::to_vec(&serde_json::json!({ "kind": "openvi.assembly", "name": name, "models": models }))?,
    )?;
    Ok(OutfitModel {
        model,
        glb,
        hair: grown,
        missing,
    })
}

/// Copies the GLB `glb` and the textures it names into `dest`, as `<dest>/<name>.glb` and `<dest>/textures`; returns
/// the GLB. Its folder holds every look of the character: only what this one uses goes.
pub fn copy_glb(glb: &Path, dest: &Path, name: &str) -> Result<PathBuf> {
    let bytes = std::fs::read(glb)?;
    let folder = glb.parent().context("the export has no folder")?;
    for uri in image_uris(&bytes)? {
        let relative: PathBuf = uri
            .split('/')
            .filter(|part| !part.is_empty() && *part != "..")
            .collect();
        let source = folder.join(&relative);
        if !source.is_file() {
            continue;
        }
        let target = dest.join(&relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, target)?;
    }
    std::fs::create_dir_all(dest)?;
    let target = dest.join(format!("{}.glb", crate::export::file_name(name)));
    std::fs::write(&target, bytes)?;
    Ok(target)
}

/// The image files a GLB names.
fn image_uris(glb: &[u8]) -> Result<Vec<String>> {
    ensure!(glb.get(..4) == Some(b"glTF"), "this is not a GLB");
    let length = glb
        .get(12..16)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_le_bytes)
        .context("this GLB is cut short")?;
    let json = glb.get(20..20 + length as usize).context("this GLB is cut short")?;
    let json: serde_json::Value = serde_json::from_slice(json)?;
    Ok(json["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| image["uri"].as_str())
        .filter(|uri| !uri.starts_with("data:"))
        .map(|uri| uri.replace('\\', "/").replace("%20", " "))
        .collect())
}

/// Whether `name` is a headband or clip of a hairstyle: called after hair, but a model like clothes.
fn is_hair_accessory(name: &str) -> bool {
    pedlook::item_word(name).starts_with("hairaccs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_that_share_a_model_are_one_way_to_wear_it() {
        let state = |label: &str, drawable: &str| CatalogItemState {
            state_id: "00000000".into(),
            label: label.into(),
            drawable: drawable.into(),
            asset_guid: None,
            layer: None,
            hides: vec![],
            hides_sub: vec![],
            self_hide_mask: None,
            rig_presets: vec![],
            rig_asset_guids: vec![],
        };
        let way = |states: &[CatalogItemState]| way(states, &states[0]);
        let first = state("Default (#1)", "vest_a");
        assert_eq!(way(&[first.clone(), state("Default (#2)", "vest_a")]), None);
        let open = [first.clone(), state("Default (#2)", "vest_a"), state("Open", "vest_b")];
        assert_eq!(way(&open).as_deref(), Some("Default"));
        assert_eq!(
            way(&[first, state("Default (#2)", "vest_b")]).as_deref(),
            Some("Default (#1)")
        );
    }

    fn tint(row: u8) -> Finish {
        Finish {
            tint: Some(Tint {
                palette: "0000abcd".into(),
                rows: [row, 255, 255],
            }),
            ..Finish::default()
        }
    }

    #[test]
    fn headbands_of_hairstyles_are_not_hair() {
        assert!(is_hair_accessory("hairaccsband_fr1_001_regular_ws00_full"));
        assert!(!is_hair_accessory("hairlob_fr1_042_straight_l07_non_sb_n_full"));
    }

    #[test]
    fn a_look_is_told_apart_by_its_pieces_finishes_and_body() {
        let one = Choice {
            offset: 1,
            finish: tint(3),
        };
        let two = Choice {
            offset: 2,
            finish: Finish::default(),
        };
        let key = |pieces: &[Choice], body: &[(String, f32)]| look_key(pieces, body).unwrap();
        let base = key(&[one.clone(), two.clone()], &[]);
        assert_eq!(base, key(&[two.clone(), one.clone()], &[("gcbutt".into(), 0.0)]));
        let other = Choice {
            offset: 1,
            finish: tint(4),
        };
        assert_ne!(base, key(&[other, two.clone()], &[]));
        assert_ne!(base, key(&[one, two], &[("gcweightbelly".into(), 0.5)]));
    }

    #[test]
    fn only_a_tint_of_its_own_colours_a_painted_picture() {
        let look = |from: &str| sixng_core::shops::ItemStyling {
            tint_palette: Some("2451ecaf".into()),
            tint_rows: Some([170, 6, 59]),
            tint_from_item: Some(from.into()),
            ..Default::default()
        };
        // The black and teal choker; the watch whose tint is that of the plain model.
        assert!(tints_paint("44721ef4", &look("44721ef4")));
        assert!(!tints_paint("a01e4c13", &look("3ca00518")));
        let guessed = sixng_core::shops::ItemStyling {
            tint_default_palette: true,
            ..look("1")
        };
        let off = sixng_core::shops::ItemStyling {
            tint_rows: Some([255; 3]),
            ..look("1")
        };
        let fabric = sixng_core::shops::ItemStyling {
            preset: Some("b57e0fcf".into()),
            ..look("1")
        };
        assert!(![guessed, off, fabric].iter().any(|look| tints_paint("1", look)));

        let mut told = options(Path::new("out"), false).unwrap();
        let own = Finish {
            tints_paint: true,
            ..tint(9)
        };
        finish_options(
            Path::new(""),
            &mut told,
            &[("a_fr1".into(), &own), ("b_fr1".into(), &tint(9))],
            &[],
        )
        .unwrap();
        assert_eq!(told.paint_tints.into_iter().collect::<Vec<_>>(), ["a_fr1"]);
    }

    #[test]
    fn a_watch_is_drawn_with_its_face_under_its_own_name() {
        let (sold, plain) = (
            "s01_watchnovak_mr1_000_regular_ws00_full",
            "watchnovak_mr1_000_regular_ws00_full",
        );
        assert_eq!(with_face(sold), Some(plain));
        assert_eq!(with_face(plain), None);
        assert_eq!(with_face("s01_hatbucket_fr1_007_full"), None);
        let own = with_face("s01_watchdress_fr1_030_regular_ws00_full").unwrap();
        assert!(own.starts_with("player_story000_00_watchdress_fr1_000") && with_face(own).is_none());
        let mut json = serde_json::json!({
            "meshes": [{ "name": format!("{plain}/geom00_0") }, { "name": format!("{plain}_alt_00/geom00_0") }],
            "nodes": [{ "name": plain }, { "name": "Watch_Root" }, {}],
            "materials": [{ "name": format!("{plain}/shader00") }],
        });
        named_as(&mut json, plain, sold);
        assert_eq!(json["meshes"][0]["name"], format!("{sold}/geom00_0"));
        assert_eq!(json["meshes"][1]["name"], format!("{plain}_alt_00/geom00_0"));
        assert_eq!(
            (&json["nodes"][0]["name"], &json["nodes"][1]["name"]),
            (&sold.into(), &"Watch_Root".into())
        );
        assert_eq!(json["materials"][0]["name"], format!("{sold}/shader00"));

        // The picture its item puts on the one sold, else the one it binds itself.
        let hex = |number: u64| format!("{number:016x}");
        let mut finish = Finish {
            remap: vec![(hex(1), hex(5))],
            ..Finish::default()
        };
        wear_pictures_of(&mut finish, (Some(3), Some(4)), (Some(1), Some(2)));
        assert_eq!(finish.remap[1..], [(hex(3), hex(5)), (hex(4), hex(2))]);
        let mut alike = Finish::default();
        wear_pictures_of(&mut alike, (Some(3), None), (Some(3), Some(2)));
        assert!(alike.remap.is_empty());
    }

    #[test]
    fn finishes_reach_the_export_by_drawable() {
        let mut finish = tint(9);
        finish.colours = vec![None, Some([1, 2, 3])];
        finish.remap = vec![
            ("00000000000000aa".into(), "00000000000000bb".into()),
            ("zz".into(), "1".into()),
        ];
        finish.skins = vec![("10".into(), "none".into())];
        let mut told = options(Path::new("out"), false).unwrap();
        finish_options(
            Path::new(""),
            &mut told,
            &[("top_fr1_001".into(), &finish)],
            &[("gcweightbelly".into(), 2.0)],
        )
        .unwrap();
        assert_eq!(told.ped_tints["top_fr1_001"], (0xabcd, [9, 255, 255]));
        assert_eq!(told.part_colours["top_fr1_001"], [None, Some([1, 2, 3])]);
        assert_eq!(told.tex_remap, HashMap::from([(0xaa, 0xbb)]));
        assert_eq!(told.part_skins["top_fr1_001"], [(0x10, 0)]);
        // Out of range: held to the slider's end.
        assert_eq!(told.body_shape, [("gcweightbelly".to_owned(), 1.0)]);
        assert!(finish_options(Path::new(""), &mut told, &[], &[("nothing".into(), 1.0)]).is_err());
    }

    #[test]
    fn pieces_are_whole_and_know_their_fit() {
        assert_eq!(fit_of("shoessneakers_fr1_054_low"), Some("fr1"));
        assert_eq!(fit_of("prop_bench"), None);
        assert!(is_whole("tshirtcrewneck_mr1_004_full"));
        // Three metals share one picture of a chain; two leopard hats with the same tint may.
        let (chain, hat) = ("Bodychains_fr1_000_full", "hatbucket_fr1_007_full");
        let shared = shared_paint(
            [
                (chain, [5, 4, 0], "gold"),
                (chain, [65, 66, 2], "gold"),
                (hat, [1, 1, 1], "cat"),
                (hat, [1, 1, 1], "cat"),
                (hat, [2, 2, 2], "dog"),
            ]
            .into_iter()
            .map(|(drawable, rows, paint)| (drawable, ("2451ecaf", rows), paint)),
        );
        assert_eq!(
            shared.into_iter().collect::<Vec<_>>(),
            [(chain.to_ascii_lowercase(), "gold".to_owned())]
        );
        assert!(!is_whole("mannequinheadfigure_mr1_000_regular_ws00_full"));
        assert!(!is_whole("hand_fr1_000_nude_cull") && !is_whole("hairbob_fr1_001_full"));
        assert!(is_cut("tshirtcrewneck_mr1_012_regular_cc_un_short_cull_00"));
        assert!(!is_cut("hand_fr1_000_nude_cull") && !is_cut("tshirtcrewneck_mr1_004_full"));
        let mut seen = HashMap::new();
        assert_eq!(numbered(&mut seen, "hat"), "hat");
        assert_eq!(numbered(&mut seen, "hat"), "hat 2");
        assert!(
            body_controls()
                .iter()
                .any(|(name, below)| name == "gcweightbelly" && *below)
        );
    }

    #[test]
    fn copies_a_look_with_only_its_textures() {
        let dir = std::env::temp_dir().join(format!("openvi-outfit-copy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("textures")).unwrap();
        let json = br#"{"images":[{"uri":"textures/a.png"},{"uri":"textures/gone.png"},{"uri":"data:x"}]}"#;
        let mut glb = b"glTF".to_vec();
        glb.extend([0u8; 8]);
        glb.extend(u32::try_from(json.len()).unwrap().to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        std::fs::write(dir.join("outfit_1.glb"), &glb).unwrap();
        std::fs::write(dir.join("textures").join("a.png"), b"a").unwrap();
        std::fs::write(dir.join("textures").join("other.png"), b"b").unwrap();
        let out = dir.join("out");
        let copied = copy_glb(&dir.join("outfit_1.glb"), &out, "my look").unwrap();
        let (has, other) = (
            out.join("textures").join("a.png").is_file(),
            out.join("textures").join("other.png").is_file(),
        );
        let refused = copy_glb(&dir.join("textures").join("a.png"), &out, "x").is_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(copied.ends_with("my look.glb") && has && !other && refused);
    }

    #[test]
    fn needs_the_parts_archive() {
        let root = std::env::temp_dir().join(format!("openvi-outfits-none-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let result = candidates(&root, &root.join("work"), "fr1", false);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.is_err());
    }
}
