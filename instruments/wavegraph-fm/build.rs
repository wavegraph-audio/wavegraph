//! Compile the FM voice once on the build host.

#[path = "build/graph.rs"]
mod graph;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=fm.wg");
    let out =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?);
    let body = graph::compile(include_str!("fm.wg"))
        .map_err(|error| io::Error::other(format!("fm.wg: {error}")))?;
    fs::write(out.join("voice.rs"), body)
}
