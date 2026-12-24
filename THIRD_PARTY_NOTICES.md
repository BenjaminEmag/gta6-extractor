# Third-party notices

gta6-extract is licensed under the GNU General Public License v3.0 only (see `LICENSE` and `NOTICE`).

## OpenVI

`crates/openvi-engine` and `crates/openvi-formats` come from OpenVI by Théo BIET and contributors,
<https://github.com/TheoBIET/OpenVI>, licensed under GPL-3.0-only, and were changed as `NOTICE` says.
`crates/openvi-engine` follows what SixNG established of the formats (layouts, field hashes, how the levels of
detail are linked); its authors are credited for that knowledge.

## SixNG (`sixng-core`)

Format decoders for GTA VI files, in `vendor/sixng-core`. <https://github.com/holdmysocks/SixNG>, commit
`cee1b17a89024c4874d4928d74c968c008bb197d` (0.53.2), built without its `opus-decode` feature. Licensed under
GPL-3.0-only, and changed as `NOTICE` and `vendor/sixng-core/CHANGES.md` say. Its own notices (AMD addrlib,
rage9-re, bcpack-rs, Microsoft silicon-rans, all MIT) are in `vendor/sixng-core/THIRD_PARTY_NOTICES.md`.

## bcpack-rs

Texture block decompression, a dependency of `sixng-core`, fetched by Cargo from
<https://github.com/Ahmet-Dedeler/bcpack-rs>, commit `02a8c4e802800d55b55797a32dbfe8b16d7fc23f`. Licensed under
`MIT OR Apache-2.0`, used here under MIT; its notices are in its own repository.

## Other crates

The other Rust dependencies are listed in `Cargo.lock`, each under its own licence (MIT, Apache-2.0, BSD, Zlib,
Unicode-3.0 and similar permissive licences, all compatible with GPL-3.0).
