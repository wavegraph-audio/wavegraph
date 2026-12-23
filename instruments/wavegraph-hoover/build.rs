//! Bind Hoover's block schedule and the two specializations of its voice.

#[path = "build/graph.rs"]
mod graph;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=hoover.wg");
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let source = include_str!("hoover.wg");
    let files =
        graph::compile(source).map_err(|error| io::Error::other(format!("hoover.wg: {error}")))?;
    for (name, body) in files {
        fs::write(out.join(name), body)?;
    }
    Ok(())
}
