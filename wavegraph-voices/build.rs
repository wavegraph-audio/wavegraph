//! Compile the signal path once in the crate that owns the voice.

#[path = "src/build/signal.rs"]
mod signal;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=subtractive.wg");
    let body = signal::bind(include_str!("subtractive.wg"))
        .map_err(|error| io::Error::other(format!("subtractive.wg: {error}")))?;
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?;
    fs::write(PathBuf::from(out).join("sample.rs"), body)
}
