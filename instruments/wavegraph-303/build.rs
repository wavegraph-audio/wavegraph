//! Compile the voice, its resting contours, and the two output taps.

#[path = "build/graph.rs"]
mod graph;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=tb303.wg");
    println!("cargo:rerun-if-changed=build/graph.rs");
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let files = graph::compile(include_str!("tb303.wg"))
        .map_err(|error| io::Error::other(format!("tb303.wg: {error}")))?;
    for (name, body) in files {
        fs::write(out.join(name), body)?;
    }
    Ok(())
}
