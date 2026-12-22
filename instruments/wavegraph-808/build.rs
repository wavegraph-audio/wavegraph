//! Bind the 808's WGL message and signal outlets to the same Rust voices.

mod patch;

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    const SOURCE: &str = "tr808.wg";
    wavegraph_compiler::build::note_bindings(SOURCE)?;

    let graph = patch::compile(&fs::read_to_string(SOURCE)?)
        .map_err(|e| io::Error::other(format!("{SOURCE}: {e}")))?;
    let bindings = patch::bind(&graph).map_err(|e| io::Error::other(format!("{SOURCE}: {e}")))?;
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing OUT_DIR"))?;
    fs::write(PathBuf::from(out).join("signals.rs"), bindings)
}
