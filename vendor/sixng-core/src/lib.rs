//! sixng-core: GTA VI (RPF9, Xbox Series) asset extraction core.
pub mod alembic;
pub mod anim;
pub mod animscenes;
pub mod atomic;
pub mod audio;
pub mod audiodata;
pub mod audiometa;
pub mod batches;
pub mod bc1pack;
pub mod bc3pack;
pub mod bc45pack;
pub mod bc6h;
pub mod bc6pack;
pub mod bc7pack;
pub mod bink;
pub mod bodyshape;
pub mod bounds;
pub mod carparks;
pub mod classify;
pub mod cloth;
pub mod clothsim;
pub mod clothskin;
pub mod coverpoints;
pub mod cutscene;
pub mod cutscene_events;
pub mod daylight;
pub mod dialogue;
pub mod dispatch;
pub mod drawable;
pub mod elevators;
pub mod export;
pub mod fabric;
pub mod facecontrols;
pub mod facegraph;
pub mod fontmetrics;
pub mod fragphys;
pub mod furlink;
pub mod game;
pub mod gamenames;
pub mod gameshapes;
pub mod gaps;
pub mod gfx;
pub mod gfx10;
pub mod gfxfont;
pub mod gltf;
pub mod groom;
pub mod hairexport;
pub mod hairgen;
pub mod hairlight;
pub mod hairlink;
pub mod hairsets;
pub mod hairsim;
pub mod hairtables;
pub mod hairtone;
pub mod headdelta;
pub mod headskin;
pub mod heightmap;
pub mod interior_export;
pub mod interiorents;
pub mod jawkeys;
pub mod lights;
pub mod lodlinks;
pub mod material;
pub mod matlib;
pub mod meta7a;
pub mod movenet;
pub mod names;
pub mod navmesh;
pub mod obj;
pub mod occluders;
pub mod outfit;
pub mod packparts;
pub mod partskin;
pub mod paths;
pub mod pavement;
pub mod peddeco;
pub mod pedlook;
pub mod pedpose;
pub mod pedschedules;
pub mod pedset;
pub mod pedskel;
pub mod pedtint;
pub mod popzones;
pub mod probes;
pub mod pso;
pub mod ptfx;
pub mod radio;
pub mod rawtex;
pub mod rbf;
pub mod recordings;
pub mod resource;
pub mod rpf9;
pub mod scan;
pub mod scenarios;
pub mod scriptdoc;
pub mod sectorgrid;
pub mod shaderfx;
pub mod shops;
pub mod skinoverlay;
pub mod skinspec;
pub mod speechmeta;
pub mod sps;
pub mod storyflow;
pub mod storylayouts;
pub mod surface;
pub mod tattooproj;
pub mod text;
pub mod texture;
pub mod texusers;
pub mod timecycle;
pub mod ttpf;
pub mod uiflow;
pub mod vehcolour;
pub mod vehexport;
pub mod vehicles;
pub mod vehlights;
pub mod vehlivery;
pub mod vehplates;
pub mod vehstickers;
pub mod wardrobe;
pub mod water;
pub mod waterdata;
pub mod weapon;
pub mod weaponexport;
pub mod world;
pub mod world_env;

pub const INDEX_VERSION: &str = "8";

/// Per-user settings folder for SixNG: `%APPDATA%\SixNG` on Windows,
/// `~/Library/Application Support/SixNG` on macOS, `$XDG_CONFIG_HOME/SixNG`
/// (or `~/.config/SixNG`) elsewhere.
pub fn user_settings_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let env = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    Some(base.join("SixNG"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_settings_dir_ends_in_sixng() {
        let d = super::user_settings_dir().expect("settings dir");
        assert!(d.ends_with("SixNG"), "{}", d.display());
        #[cfg(target_os = "macos")]
        assert!(d.ends_with("Library/Application Support/SixNG"), "{}", d.display());
    }
}
