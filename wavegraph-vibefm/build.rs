//! Bake the title and the FM-1 cue for the VIBE host. Only the final
//! artwork and signed PCM live in the module.
#[path = "../wavegraph-fm1/assets/cue.rs"]
mod cue;

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../wavegraph-fm1/assets/cue.rs");
    println!("cargo:rerun-if-changed=../wavegraph-fm1/assets/boot_timing.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    wavegraph_ui::splash::build::write_vibefm(&out, env!("CARGO_PKG_VERSION"))
        .expect("VIBEFM splash");
    let samples = cue::render();
    fs::write(out.join("cue.s16le"), samples.as_flattened()).expect("boot cue");
    println!("cargo:rustc-env=VIBEFM_CUE_RATE={}", cue::RATE);
}
