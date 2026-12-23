//! Compile the voice on the host. Both ramp backends use the same graph.

#[path = "build/graph.rs"]
mod graph;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rustc-check-cfg=cfg(pi32v2_simd)");
    if env::var_os("CARGO_FEATURE_PI32V2_SIMD").is_some()
        && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("pi32v2")
    {
        println!("cargo:rustc-cfg=pi32v2_simd");
    }

    println!("cargo:rerun-if-changed=supersaw.wg");
    println!("cargo:rerun-if-changed=build/graph.rs");
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let files = graph::compile(include_str!("supersaw.wg"))
        .map_err(|error| io::Error::other(format!("supersaw.wg: {error}")))?;
    for (name, body) in files {
        fs::write(out.join(name), body)?;
    }
    Ok(())
}
