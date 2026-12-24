# Contributing

Thank you for helping. Two rules come before everything else:

1. **No decryption.** Do not add code that decrypts anything, holds or derives keys, reads the game's encrypted
   table of contents or its encrypted blocks, or reads the game's program file for addresses or keys. Do not add
   a way to plug such code in. What the game keeps encrypted is skipped. Pull requests that do otherwise will be
   closed.
2. **No game files.** Do not commit anything from the game or extracted from it: models, textures, pictures,
   sounds, text, catalogs, lists of items with their names or prices, screenshots or renders. Tests build their
   own small synthetic data in code. Plain lists of names that are needed to turn hashes back into names are the
   only exception, and each needs a header that says where it came from.

Also:

- Do not add categories for story, scripts, dialogue, music or radio, or for content the game does not use.
- Keep changes small and readable, and keep `vendor/sixng-core` as close to SixNG as the rules above allow.
- Before a pull request: `cargo fmt --all`, `cargo clippy -p gta6-extract`, `cargo test`.
- Say in the help and README honestly whether a category works or is experimental.

By contributing you agree that your contribution is licensed under GPL-3.0-only, like the rest of the project.
