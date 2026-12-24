//! Bind a kit's MIDI destinations and signal outputs from one WGL file.

use super::{at_path, read_source, write_output};
use crate::{CompileError, NoteOutlet, compile_note_patch};
use alloc::{format, string::String, vec::Vec};
use std::{
    io::{self, Write},
    path::Path,
};

/// Bind the outlets of a WGL note patch to the calling crate's `Voice` enum.
///
/// Pass a path relative to the package root. Cargo watches that file for
/// edits. Include `OUT_DIR/midi.rs` in the module that defines `Voice`.
/// The generated `const` methods accept every receive alias and transmit the
/// first key of each outlet. Rust checks that every variant has a binding
/// and that each receive key selects exactly one voice.
///
/// ```no_run
/// fn main() -> std::io::Result<()> {
///     wavegraph_compiler::build::note_bindings("tr808.wg")
/// }
/// ```
///
/// # Errors
/// Returns an error if the patch cannot be read or compiled, an outlet has
/// no trigger keys, or the generated file cannot be written to Cargo's output
/// directory.
pub fn note_bindings(patch: impl AsRef<Path>) -> io::Result<()> {
    let path = patch.as_ref();
    let source = read_source(path)?;
    let bindings = voice_wiring(&source).map_err(|e| at_path(path, e))?;
    write_output(Path::new("midi.rs"), &bindings)
}

/// Generate MIDI and signal bindings from the same instrument file.
///
/// The top-level note patch produces `midi.rs` as in [`note_bindings`].
/// Use [`crate::ir::source`] in `compile` to schedule a named signal patch
/// against the instrument's native catalog. The instrument's `bind` function
/// reads the schedule directly and generates Rust for `signals.rs`. Existing
/// binders that consume bytecode can still pass [`crate::compile_source`]
/// with their patch name and catalog. Both files land in `OUT_DIR`.
///
/// # Errors
/// Returns an error if either patch fails to compile, the instrument rejects
/// the signal schedule, or reading the source or writing a binding fails.
pub fn instrument_bindings<S>(
    patch: impl AsRef<Path>,
    compile: impl FnOnce(&str) -> Result<S, CompileError>,
    bind: impl FnOnce(&S) -> Result<String, String>,
) -> io::Result<()> {
    let path = patch.as_ref();
    let source = read_source(path)?;
    let midi = voice_wiring(&source).map_err(|e| at_path(path, e))?;
    let graph = compile(&source).map_err(|e| at_path(path, io::Error::other(e)))?;
    let signals = bind(&graph).map_err(|e| at_path(path, io::Error::other(e)))?;
    write_output(Path::new("midi.rs"), &midi)?;
    write_output(Path::new("signals.rs"), signals.as_bytes())
}

fn voice_wiring(source: &str) -> io::Result<Vec<u8>> {
    let outlets =
        compile_note_patch(source).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut bindings = include_bytes!("midi_wiring.rs").to_vec();
    writeln!(bindings, "\nmidi_wiring! {{")?;
    for NoteOutlet { name, keys } in outlets {
        if keys.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("outlet '{name}' has no trigger keys"),
            ));
        }
        writeln!(bindings, "    {name} => {keys:?},")?;
    }
    writeln!(bindings, "}}")?;
    Ok(bindings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn a_voice_binding_requires_a_transmit_key() {
        let source = "
            patch Hats
                inlet n
                outlet closed n.out keys=42
            end
            inlet midi
            node hats Hats
            connect midi.out hats.n
            outlet Hat hats.closed keys=46";
        let outlets = compile_note_patch(source).expect("valid filtered cable");
        assert!(outlets[0].keys.is_empty());
        let error = voice_wiring(source).expect_err("a voice needs a primary key");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("outlet 'Hat'"));
    }
}
