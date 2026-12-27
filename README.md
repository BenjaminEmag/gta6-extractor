# gta6-extract

A command line tool, with a simple menu, that extracts clothes, hair, tattoos and makeup, bodies and some models
from **your own copy of GTA VI** on your PC, as 3D models (.glb, optionally .obj) and pictures (.png).

It only reads the game folder and never changes it. It does not decrypt anything: the parts of the game that are
encrypted (the archives' tables of contents and some files) are skipped, and the tool works from what can be read
without them. No game files come with this tool.

It is built on [OpenVI](https://github.com/TheoBIET/OpenVI) and [SixNG](https://github.com/holdmysocks/SixNG),
which did the work of understanding the game's file formats. See [Credits](#credits).

## What you need

- Your own installed copy of GTA VI (the folder that holds `packs.rpf`).
- Windows 10 or 11, 64-bit. (It may build on Linux and macOS; only Windows is tested.)
- Free disk space: the index of the game takes about 100 MB to 1 GB in the output folder, and the exports take
  from a few hundred MB (clothes of one person) to tens of GB (everything at full picture size).
- Time: the first run reads the game's archives into an index. That takes a few minutes for clothes and up to
  half an hour or more when `levels.rpf` (vehicles and most models, about 76 GB) is needed. Later runs reuse
  the index.

## Download

You do not need to know how to program, and there is nothing to install.

1. Open the [Releases page](https://github.com/BenjaminEmag/gta6-extractor/releases) and download the file that
   ends in `windows-x64.zip`. (If the page is empty, there is no download yet: see [Build](#build).)
2. Right-click the zip, choose "Extract All", and open the folder it makes.
3. Double-click `gta6-extract.exe`.
4. Press Enter if it found your game, or paste the game folder (the one that holds `packs.rpf`). Then answer the
   other questions; [Using the menu](#using-the-menu) explains them.

**Windows may warn you** that it protected your PC, because the program is not signed and Windows does not know who
made it. Before you decide, check that your download is the file from the Releases page:

1. Download the `.sha256` file from the same page and open it with Notepad. It holds a long code.
2. In the folder with the zip, click the address bar, type `powershell` and press Enter. Then type this, with the name
   of your zip:

   ```
   Get-FileHash .\gta6-extract-v0.2.0-windows-x64.zip
   ```

3. The two codes must be the same (capital letters do not matter). If they differ, delete the zip and download it
   again.

The same code means that the file is complete and unchanged, not that a program is safe. If you do not want to run
it, close the warning and build the program from the source instead. Leave SmartScreen and your antivirus on: the
program does not need them off.

## Build

1. Install Rust from <https://rustup.rs> (stable, 1.90 or newer) and Git.
2. In a terminal:

   ```
   git clone https://github.com/BenjaminEmag/gta6-extractor
   cd gta6-extractor
   cargo build --release
   ```

3. The program is `target\release\gta6-extract.exe`. Building takes about ten minutes the first time.

## Using the menu

Double-click `gta6-extract.exe` (or run it without anything after it). It:

1. looks for the game and asks you to confirm it, or to paste its folder;
2. asks what to extract (type one or more numbers), whose clothes or hair, the picture size, an optional part
   of a name to look for, and where to save;
3. reads the game, shows how many items there are and roughly how much space and time they take, and asks
   before it starts.

The window stays open at the end so you can read what happened. You can stop at any time by closing the window;
start it again with the same output folder and it goes on where it stopped.

## Using the command line

```
gta6-extract <what...> [--game <folder>] [--out <folder>] [options]
gta6-extract list [<what...>] [--game <folder>]
```

Examples:

```
gta6-extract clothes --game "E:\Games\GTA VI" --out E:\gta6-export
gta6-extract clothes hair --only lucia --match jacket --limit 5
gta6-extract designs --textures 0
gta6-extract weapons --match pistol --format obj
gta6-extract list vehicles
gta6-extract all --dry-run
```

| Option | Meaning |
|---|---|
| `--game <folder>` | the game folder; looked for in the usual places when left out |
| `--out <folder>` | where to save (default `gta6-export` in the current folder); never inside the game folder |
| `--match <text>` | only items whose name contains the text |
| `--limit <n>` | at most n items of each kind (and of each person) |
| `--only jason\|lucia` | clothes, hair and bodies of one person |
| `--textures <pixels>` | largest side of a picture; 0 keeps full size (default 1024) |
| `--format glb\|obj` | `obj` also writes a .obj and .mtl beside each .glb |
| `--threads <n>` | how many threads to use |
| `--dry-run` | count what would be extracted, and how much, without writing it |
| `--quiet` | print only problems and the summary |

Exit codes: 0 done, 1 stopped by an error, 2 wrong command line, 3 done but some items failed (they are listed in
`<out>/failed.txt`). The index lives in `<out>/work`; you can delete that folder when you are done, at the cost
of a slower next run.

## What works

| What | State | What you get |
|---|---|---|
| `clothes` | working | every garment Jason and Lucia can wear, one .glb each, in each finish the game gives it, sharing one `textures` folder per person, plus `clothes.csv` |
| `hair` | working | their hairstyles, beards, brows and lashes as .glb (strand hair as cards), in the colour of their first outfit |
| `designs` | working | tattoos, makeup and clothing prints drawn as the game layers them (.png, with `designs.csv`), plus the raw pictures |
| `bodies` | working | each of the two in their first outfit with the whole body under it (`00_default_look.glb`) |
| `weapons` | experimental | each weapon with its default parts mounted, one .glb |
| `vehicles` | experimental | each vehicle in its first configuration, wheels on, one .glb |
| `models` | experimental | any other drawable by name (props, buildings, characters) as .glb; use `--match` |

The raw pictures under `designs` are found by name, so a few unrelated interface pictures (such as map icons)
can be among them.

`clothes.csv` is written only by a full run, without `--match` or `--limit`, so that a partial run never replaces
the whole list.

`clothes` also writes `00_default_look.glb` (the body the clothes were fitted on), and `hair` writes it when it
is missing, because the short hair on the scalp is painted on its head.

Experimental means it gives valid files for the items that were tried, but not every item was checked. Weapons
come with a plain gunmetal finish instead of their own, some models come with grey stand-in pictures where a
picture could not be decoded, and the information that would link more of them is in the encrypted tables of
contents.

Not offered, on purpose: story, scripts, dialogue text, music and radio, and content the game does not use.

Also not offered:

- Textures on their own: without the encrypted tables of contents only about 90 texture dictionaries carry a
  name, nearly all of them interface pictures. The textures of models come with the models.
- Animations: they can be decoded, but there is no writer yet that turns them into a file useful without a model.
- Sound effects: the sound banks hold effects, music and speech together, and telling them apart needs bank
  names that are only partly known without the encrypted tables of contents. It was not tried.

## What it does not do

- It does not decrypt anything, and there is no option to. What the game keeps encrypted is skipped.
- It does not read the archives' encrypted tables of contents. Since 0.1.0 it reads only the 64-byte header in front
  of them, and then the plain data after them. The earlier source version (before the 0.1.0 release) also read part
  of the encrypted table, up to 1 MB per archive, to measure how random it looks. It did not decrypt it.
- It contains no game files, and nothing extracted from the game.
- It is not for online play, cheating or modding the game: it only writes files to look at.
- Do not share what you extract. The models, pictures and names belong to their owners. Use them only for
  yourself, for example to look at them in a 3D viewer.
- Extracting files may be against the game's terms of service. Whether you use this tool, and how, is your own
  responsibility.

## Credits

- [OpenVI](https://github.com/TheoBIET/OpenVI) by Théo BIET and contributors: `crates/openvi-engine` and
  `crates/openvi-formats` (the clothes, hair and designs exporters) come from it.
- [SixNG](https://github.com/holdmysocks/SixNG) by its contributors: `vendor/sixng-core`, the format decoders.
- [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs) by Ahmet Dedeler, and the other libraries listed in
  `THIRD_PARTY_NOTICES.md`.

This project changed those works in December 2026: the code that read the game's encrypted tables of contents and
the game's program file was removed, and a new command line tool was added. The details are in `NOTICE`.

## License

GPL-3.0-only, the license of OpenVI and SixNG. See `LICENSE`, `NOTICE` and `THIRD_PARTY_NOTICES.md`.

This project is not affiliated with, endorsed or sponsored by Rockstar Games or Take-Two Interactive. Grand Theft
Auto and GTA are their trademarks.

Problems or questions: open an issue on GitHub. See `SECURITY.md` and `CONTRIBUTING.md`.
