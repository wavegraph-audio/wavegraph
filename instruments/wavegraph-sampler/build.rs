//! Compile the two regions of a pitched voice on the build host.

#[path = "build/graph.rs"]
mod graph;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=sampler.wg");
    println!("cargo:rerun-if-changed=build/graph.rs");
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let files = graph::compile(include_str!("sampler.wg"))
        .map_err(|error| io::Error::other(format!("sampler.wg: {error}")))?;
    for (name, body) in files {
        fs::write(out.join(name), body)?;
    }
    Ok(())
}
