//! Compile a single MIDI note inlet into the keys delivered to each named outlet.

use crate::{
    CompileError, Module,
    subpatch::{Binding, Domain},
};
use alloc::{format, string::String, vec::Vec};

/// One destination of a compiled MIDI note patch, in outlet declaration order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteOutlet {
    /// Public name used by the instrument to bind this outlet to a voice.
    pub name: String,
    /// Accepted MIDI keys. The first surviving key of the outermost filter is
    /// the preferred key when sending a note back to hardware.
    pub keys: Vec<u8>,
}

/// Resolve a WGL patch with one MIDI note inlet and named message outlets.
/// A cable forwards the original note, including its velocity and frame offset.
/// The returned lists let a host bind those cables once or emit static dispatch
/// in a build script. Multiple outlets can select the same key for layering.
///
/// # Errors
/// Rejects invalid wiring, signal processors, and patches without exactly one
/// top-level inlet and at least one outlet.
pub fn compile_note_patch(source: &str) -> Result<Vec<NoteOutlet>, CompileError> {
    Module::parse(source)?.notes()
}

impl Module<'_> {
    /// Resolve the top-level note wiring with the file's named subpatches.
    ///
    /// # Errors
    /// Returns the same routing errors as [compile_note_patch].
    pub fn notes(&self) -> Result<Vec<NoteOutlet>, CompileError> {
        let graph = self.expand(Domain::Notes)?;
        if let Some((line, name, _)) = graph.leaves.first() {
            return Err(CompileError::new(
                *line,
                format!("unexpected native or signal object '{name}' in note patch"),
            ));
        }
        if let Some(wire) = graph.wires.first() {
            return Err(CompileError::new(
                wire.line,
                format!("unknown message inlet '{}.{}'", wire.to.alias, wire.to.port),
            ));
        }
        let &[(_, input)] = graph.inlets.as_slice() else {
            return Err(CompileError::new(
                graph.last_line,
                "a note patch requires one MIDI inlet",
            ));
        };
        if graph.outlets.is_empty() {
            return Err(CompileError::new(
                graph.last_line,
                "a note patch requires a message outlet",
            ));
        }

        let accepted = |binding: &Binding<'_>| {
            let mut accepted = binding.keys.clone();
            let (pin, origin) = graph.source(&binding.from, binding.line, |link| {
                let Some(filter) = link.keys.as_deref() else {
                    return;
                };
                if let Some(keys) = &mut accepted {
                    keys.retain(|key| filter.contains(key));
                } else {
                    accepted = Some(filter.into());
                }
            })?;
            if pin.alias != input || pin.port != "out" {
                return Err(CompileError::new(
                    origin,
                    format!("unknown message outlet '{}.{}'", pin.alias, pin.port),
                ));
            }
            Ok(accepted.unwrap_or_else(|| (0..128).collect()))
        };
        for binding in graph.links.values() {
            accepted(binding)?;
        }
        graph
            .outlets
            .iter()
            .map(|(name, binding)| {
                Ok(NoteOutlet {
                    name: (*name).into(),
                    keys: accepted(binding)?,
                })
            })
            .collect()
    }
}
