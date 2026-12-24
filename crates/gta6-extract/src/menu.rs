//! The numbered menu for people who do not use a command line.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::options::{Options, What};

fn ask(question: &str) -> Result<String> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("no answer (the input was closed)");
    }
    Ok(line.trim().trim_matches('"').to_owned())
}

/// Numbers from `answer` between 1 and `most`; empty when the answer holds anything else.
fn numbers(answer: &str, most: usize) -> Vec<usize> {
    let picked: Vec<Option<usize>> = answer
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| word.parse().ok().filter(|n| (1..=most).contains(n)))
        .collect();
    if picked.iter().any(Option::is_none) {
        Vec::new()
    } else {
        picked.into_iter().flatten().collect()
    }
}

fn choose(question: &str, choices: &[&str], default: usize) -> Result<usize> {
    println!("\n{question}");
    for (at, choice) in choices.iter().enumerate() {
        println!("  {}  {choice}", at + 1);
    }
    loop {
        let answer = ask(&format!("Number (Enter for {}): ", default + 1))?;
        if answer.is_empty() {
            return Ok(default);
        }
        if let [one] = numbers(&answer, choices.len())[..] {
            return Ok(one - 1);
        }
        println!("Type one number from 1 to {}.", choices.len());
    }
}

pub fn run() -> Result<i32> {
    println!("gta6-extract {}", env!("CARGO_PKG_VERSION"));
    println!("Extracts things from your own copy of GTA VI. The game folder is only read; nothing encrypted is read.");
    println!("What you extract is for you to look at: please do not share it.\n");

    // The game.
    println!("Looking for the game...");
    let mut game = crate::game::search();
    loop {
        match &game {
            Some(found) => {
                let answer = ask(&format!(
                    "Found the game in {}\nPress Enter to use it, or paste another folder: ",
                    found.display()
                ))?;
                if answer.is_empty() {
                    break;
                }
                game = Some(PathBuf::from(answer));
            }
            None => {
                let answer = ask(
                    "The game was not found. Paste the folder of the game (the one with packs.rpf) and press Enter: ",
                )?;
                if !answer.is_empty() {
                    game = Some(PathBuf::from(answer));
                }
            }
        }
        if let Some(given) = &game {
            match crate::game::resolve(given) {
                Ok(found) => {
                    game = Some(found);
                    break;
                }
                Err(error) => {
                    println!("{error:#}");
                    game = None;
                }
            }
        }
    }
    let game = game.expect("the loop ends with a game folder");

    // What.
    println!("\nWhat do you want to extract? Type one or more numbers, for example: 1 2");
    for (at, what) in What::ALL.iter().enumerate() {
        let state = if what.working() { "" } else { " (experimental)" };
        println!("  {}  {}{state}: {}", at + 1, what.name(), what.about());
    }
    let what: Vec<What> = loop {
        let picked = numbers(&ask("Numbers: ")?, What::ALL.len());
        if !picked.is_empty() {
            break picked.into_iter().map(|n| What::ALL[n - 1]).collect();
        }
        println!("Type numbers from 1 to {}, with spaces between them.", What::ALL.len());
    };
    let mut options = Options {
        what,
        game: Some(game.clone()),
        ..Options::default()
    };
    options.what.sort();
    options.what.dedup();

    if options.what.iter().any(|what| what.per_person()) {
        options.only = match choose("Whose?", &["Both Jason and Lucia", "Jason", "Lucia"], 0)? {
            1 => Some("jason".into()),
            2 => Some("lucia".into()),
            _ => None,
        };
    }
    options.textures = [512, 1024, 2048, 0][choose(
        "Picture size? Larger is sharper but takes more space.",
        &[
            "Small (512 pixels)",
            "Normal (1024 pixels)",
            "Large (2048 pixels)",
            "Full size, as in the game",
        ],
        1,
    )?];
    if options.what.contains(&What::Models) {
        println!("\nThere are over 200,000 models: give part of a name to take only those, for example: chair");
    }
    let name = ask("\nOnly items whose name contains (Enter for all): ")?;
    if !name.is_empty() {
        options.name = Some(name.to_lowercase());
    }

    // Where.
    let default_out = crate::beside_program("gta6-export");
    loop {
        let answer = ask(&format!(
            "\nWhere to save? Press Enter for {}\nor paste another folder: ",
            default_out.display()
        ))?;
        let out = if answer.is_empty() {
            default_out.clone()
        } else {
            PathBuf::from(answer)
        };
        match crate::game::check_out(&game, &out) {
            Ok(()) => {
                options.out = Some(out);
                break;
            }
            Err(error) => println!("{error:#}"),
        }
    }

    // How much, then go.
    println!("\nReading the game to count what is there. The first time this takes several minutes.");
    let counting = Options {
        dry_run: true,
        ..options.clone()
    };
    crate::execute(&counting, true)?;
    let answer = ask("\nStart? Press Enter to start, or type n to stop: ")?;
    if answer.eq_ignore_ascii_case("n") || answer.eq_ignore_ascii_case("no") {
        println!("Stopped. Nothing was extracted.");
        return Ok(0);
    }
    println!("You can stop at any time with Ctrl+C, or by closing this window; run it again to go on.\n");
    crate::execute(&options, true)
}

#[cfg(test)]
mod tests {
    use super::numbers;

    #[test]
    fn reads_numbers_from_an_answer() {
        assert_eq!(numbers("1 3,4", 8), vec![1, 3, 4]);
        assert!(numbers("1 9", 8).is_empty());
        assert!(numbers("two", 8).is_empty());
        assert!(numbers("", 8).is_empty());
    }
}
