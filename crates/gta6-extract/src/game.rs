//! Finding the game folder, and keeping the output out of it.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use openvi_formats::characters::CHARACTER_PARTS;

/// The folder holding `packs.rpf`, at most `depth` folders under `folder`.
pub fn find_in(folder: &Path, depth: usize) -> Option<PathBuf> {
    if folder.join(CHARACTER_PARTS).is_file() {
        return Some(folder.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    inside.sort();
    inside.iter().find_map(|folder| find_in(folder, depth - 1))
}

/// The usual places a copy of the game is in, most likely first, and how deep to look in each.
fn usual_places() -> Vec<(PathBuf, usize)> {
    let mut places = Vec::new();
    if let Ok(here) = std::env::current_dir() {
        places.push((here, 2));
    }
    if let Some(beside) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        places.push((beside, 2));
    }
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        for documents in [home.join("Documents"), home.join("OneDrive").join("Documents")] {
            places.extend([
                (documents.join("My Games"), 4),
                (documents.join("Games"), 4),
                (documents, 2),
            ]);
        }
        places.extend([(home.join("Games"), 4), (home.join("Downloads"), 2)]);
    }
    if cfg!(windows) {
        for drive in 'C'..='H' {
            for folder in [
                "XboxGames",
                "Games",
                "Program Files\\Rockstar Games",
                "Program Files (x86)\\Steam\\steamapps\\common",
            ] {
                places.push((PathBuf::from(format!("{drive}:\\{folder}")), 2));
            }
        }
    }
    places
}

/// Looks for the game in the usual places.
pub fn search() -> Option<PathBuf> {
    usual_places()
        .iter()
        .filter(|(place, _)| place.is_dir())
        .find_map(|(place, depth)| find_in(place, *depth))
}

/// The game folder in or under `given`.
pub fn resolve(given: &Path) -> Result<PathBuf> {
    if !given.is_dir() {
        bail!("the folder {} does not exist", given.display());
    }
    match find_in(given, 4) {
        Some(found) => Ok(std::path::absolute(found)?),
        None => bail!(
            "no {CHARACTER_PARTS} in {} or the folders under it. Give the folder of the game, the one that holds {CHARACTER_PARTS}",
            given.display()
        ),
    }
}

/// Refuses an output folder inside the game folder, or one the game folder is inside.
pub fn check_out(game: &Path, out: &Path) -> Result<()> {
    // Both paths are spelled the same way: the part that exists is resolved, the rest is added back.
    let full = |path: &Path| {
        let path = std::path::absolute(path).unwrap_or(path.to_path_buf());
        let mut base = path.as_path();
        let mut rest = Vec::new();
        loop {
            if let Ok(real) = std::fs::canonicalize(base) {
                return rest.iter().rev().fold(real, |all, part| all.join(part));
            }
            match (base.parent(), base.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    base = parent;
                }
                _ => return path,
            }
        }
    };
    let (game, out) = (full(game), full(out));
    if out.starts_with(&game) {
        bail!("the output cannot go inside the game folder: choose another folder with --out");
    }
    if game.starts_with(&out) {
        bail!("the game folder is inside the output folder: choose another folder with --out");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gta6-extract-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_the_game_under_a_folder() {
        let root = temp("find");
        let game = root.join("a").join("Game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(CHARACTER_PARTS), b"RPF9").unwrap();
        assert_eq!(find_in(&root, 4).as_deref(), Some(game.as_path()));
        assert_eq!(find_in(&root, 1), None);
        assert!(resolve(&root.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn output_never_goes_in_the_game_folder() {
        let root = temp("out");
        let game = root.join("Game");
        std::fs::create_dir_all(&game).unwrap();
        assert!(check_out(&game, &game.join("export")).is_err());
        assert!(check_out(&game, &root).is_err());
        assert!(check_out(&game, &root.join("export")).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }
}
