//! Compile WGL files in a Cargo build script.

mod fusion;
pub mod messages;
mod notes;

pub use fusion::{
    FusedSpan, FusionPlan, Kernel, Placement, compile_region, fuse, fuse_span, plan_region,
};
pub use notes::{instrument_bindings, module_bindings, note_bindings};

use crate::{CompiledPatch, NodeSpec};
use alloc::{format, string::String, vec::Vec};
use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};

/// Compile one or more signal patch files in order, using the caller's native
/// processor catalog. Cargo tracks each input, relative to the package root.
///
/// Fragments can refer to each other's nodes and subpatches. Errors identify
/// the file and line. The returned [`crate::Node::line`] numbers count from the
/// start of the combined source, with each fragment starting on a fresh line.
/// Inspect the native bindings and stereo output buses on the returned patch.
/// Use [`CompiledPatch::write_bytecode`] to embed its signal program.
///
/// # Errors
/// Returns an error for an empty input list, unreadable files, or invalid WGL.
pub fn compile<P: AsRef<Path>>(
    inputs: impl IntoIterator<Item = P>,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> io::Result<CompiledPatch> {
    rack(inputs, catalog).map(|schedule| schedule.into_compiled())
}

/// Schedule the same input fragments as [`compile`] before encoding.
///
/// Use [`crate::ir::Schedule::resources`] to size a fixed interpreter or
/// reject a rack that exceeds the board's storage budget at build time.
///
/// # Errors
/// Returns the same file and WGL errors as [`compile`].
pub fn rack<P: AsRef<Path>>(
    inputs: impl IntoIterator<Item = P>,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> io::Result<crate::ir::Schedule> {
    let mut source = String::new();
    let mut files = Vec::new();
    let mut lines = 0usize;
    for path in inputs {
        let fragment = read_source(path.as_ref())?;
        files.push((path, lines));
        lines = lines.saturating_add(fragment.lines().count().max(1));
        source.push_str(&fragment);
        if !fragment.ends_with('\n') {
            source.push('\n');
        }
    }
    let (first, rest) = files
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a WGL source file"))?;
    crate::ir::rack(&source, catalog).map_err(|mut error| {
        let (path, start) = rest
            .iter()
            .rfind(|(_, start)| *start < error.line)
            .unwrap_or(first);
        error.line = error.line.saturating_sub(*start);
        at_path(
            path.as_ref(),
            io::Error::new(io::ErrorKind::InvalidData, error),
        )
    })
}

impl<Outputs> CompiledPatch<Outputs> {
    /// Write the signal bytecode to a file relative to Cargo's `OUT_DIR`.
    /// Subdirectories are created as needed. The host binds [`Self::nodes`]
    /// in declaration order and uses [`Self::outputs`] to select buses.
    ///
    /// # Errors
    /// Returns an error if `OUT_DIR` is missing, the path is absolute or
    /// contains a parent component, or the output cannot be written.
    pub fn write_bytecode(&self, output: impl AsRef<Path>) -> io::Result<()> {
        write_output(output.as_ref(), &self.bytecode)
    }
}

fn read_source(path: &Path) -> io::Result<String> {
    std::println!("cargo:rerun-if-changed={}", path.display());
    fs::read_to_string(path).map_err(|e| at_path(path, e))
}

fn write_output(output: &Path, bytes: &[u8]) -> io::Result<()> {
    if output.file_name().is_none()
        || !output
            .components()
            .all(|part| matches!(part, Component::CurDir | Component::Normal(_)))
    {
        return Err(at_path(
            output,
            io::Error::new(io::ErrorKind::InvalidInput, "expected a file under OUT_DIR"),
        ));
    }
    let out =
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Cargo did not set OUT_DIR"))?;
    let path = PathBuf::from(out).join(output);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| at_path(parent, e))?;
    }
    fs::write(&path, bytes).map_err(|e| at_path(&path, e))
}

fn at_path(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}
