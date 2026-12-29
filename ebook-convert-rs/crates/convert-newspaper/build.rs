//! Embeds the publication profiles of `newspaper/profiles` in the library.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let profiles = manifest.join("../../../newspaper/profiles");
    println!("cargo:rerun-if-changed={}", profiles.display());

    let mut found: Vec<PathBuf> = fs::read_dir(&profiles)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", profiles.display()))
        .map(|entry| entry.expect("cannot list the profiles").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    found.sort();

    let mut table = String::from("&[\n");
    for path in found {
        println!("cargo:rerun-if-changed={}", path.display());
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("a profile name is UTF-8");
        let full = path.to_str().expect("a profile path is UTF-8");
        table.push_str(&format!("    ({name:?}, include_str!({full:?})),\n"));
    }
    table.push(']');

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    fs::write(out.join("profiles.rs"), table).expect("cannot write the profile table");
}
