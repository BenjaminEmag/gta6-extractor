sixng-core of https://github.com/holdmysocks/SixNG, commit a9c0515a64ecf4c3183194d58ca195c2253faf68 (0.56.0), GPL-3.0.
Changed: the reading of the encrypted table of contents is removed (OpenVI). Cargo.toml no longer needs SixNG's workspace.
Removed (gta6-extract, December 2026): src/gamecipher.rs, src/rpf9toc.rs, src/gameexe.rs and src/scriptcode.rs, the examples, and the code
that only served them (shop prices and labels, story flow, hair strand tables, cloth pairings, face network ids, movie names,
material defaults read through the table of contents); those functions now take the path they had for when the table is not
available. Comments that named addresses in the game's program are removed.
Changed: src/hairlink.rs, the inferred hair table: an asset is matched to its placeholder by the name id of the placeholder; the walk The barbershop's lashes are one file each, without LODs, and the unrelated pieces stored before them are left out.
also uses how the files of a style's pieces lie between each other (they are stored in name order) and what the pieces of a word look like.
More words of piece names (stubble, scalp, stache, dreads, parting, tubes ...) and the pieces named after an older name of their style;
a woman's brows and lashes no longer pass for a man's beard, nor a head of hair for brows.
Lashes are told from brows by where they lie, and brows stored right before their owner's lashes are found there.
Changed: src/texture.rs, `PASSING`: pictures that are read once and thrown away are compressed lightly and stay in memory (src/atomic.rs, `write_passing`).
Changed: src/export.rs, `HIGH_RES_BAKES`: several 4K bakes may run at once (one by default, as before); `part_albedo`: a body part's own
skin texture and bump map, as upper body and legs can bind the same stand-in.
Changed (gta6-extract, December 2026): src/rpf9.rs reads the 64 byte header only. It used to read up to 1 MB of the encrypted table of contents
as well, to measure how random it looked; it never decrypted it, and nothing used the answer.
Changed: src/fabric.rs, the normal map of a garment whose texture is unfolded both ways fills the whole canvas; `move_stitches`: stitches
follow their own fabric triangle, as the lists here are sorted; lenses, sheer cloth, stretched slivers and zipper strips.
