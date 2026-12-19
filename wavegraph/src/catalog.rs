//! Desktop instrument registration and project sound data.
//!
//! An application enables the instrument crate's `catalog` feature and puts its
//! exported definition in the picker list. The same entry supplies the compiler's
//! port names, the processor for each instance, its folded and expanded panels,
//! and the native controls those panels edit.
//!
//! ```rust
//! use wavegraph::{InstrumentCatalog, catalog::instrument::InstrumentDefinition};
//!
//! const INVENTORY: &[&InstrumentDefinition] = &[
//!     &wavegraph_303::INSTRUMENT,
//!     &wavegraph_wavetable::INSTRUMENT,
//! ];
//! let catalog = InstrumentCatalog::new(INVENTORY)?;
//! let patch = catalog.compile(
//!     "node keys wavetable instance=wavetable.1 ch=1 steps=62
//!      output left wavetable.1.out
//!      output right wavetable.1.out",
//! )?;
//! assert_eq!(patch.nodes[0].kind, "wavetable");
//! # Ok::<_, std::io::Error>(())
//! ```
//!
//! [`Host::start_with_catalog`](crate::Host::start_with_catalog) binds project sounds
//! to the WGL `instance` IDs before it starts the output worker. Use
//! [`Editor::save_instruments`](crate::Editor::save_instruments) to collect a
//! consistent set of sounds after queued gestures have reached the output.
use crate::{CompiledPatch, InstrumentId, nodes};
use instrument::InstrumentDefinition;
use std::io;
pub use wavegraph_instrument as instrument;

/// Built-in inventory used by the default host entry points.
pub const BUILTINS: InstrumentCatalog = InstrumentCatalog(&[
    &wavegraph_303::INSTRUMENT,
    &wavegraph_808::INSTRUMENT,
    &wavegraph_909::INSTRUMENT,
]);

/// Static definitions shared by the compiler, renderer, and editor.
#[derive(Clone, Copy, Debug)]
pub struct InstrumentCatalog(&'static [&'static InstrumentDefinition]);

impl InstrumentCatalog {
    /// Register linked crates in picker order.
    ///
    /// # Errors
    /// Each kind must be a unique WGL identifier distinct from the host's
    /// other nodes. Control descriptors must be valid for native discovery.
    pub fn new(entries: &'static [&'static InstrumentDefinition]) -> io::Result<Self> {
        for (i, entry) in entries.iter().enumerate() {
            if !InstrumentId::valid_kind(entry.kind)
                || entries[..i].iter().any(|other| other.kind == entry.kind)
                || entry.kind == "media"
                || (cfg!(feature = "hardware") && entry.kind == "external")
                || crate::effects::spec(entry.kind).is_some()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid or duplicate instrument kind '{}'", entry.kind),
                ));
            }
            entry
                .validate_descriptors()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        }
        Ok(Self(entries))
    }

    /// Instrument picker entries in declaration order.
    #[must_use]
    pub fn definitions(self) -> &'static [&'static InstrumentDefinition] {
        self.0
    }

    /// Resolve the stable kind used in a patch or saved project.
    #[must_use]
    pub fn find(self, kind: &str) -> Option<&'static InstrumentDefinition> {
        self.0.iter().copied().find(|entry| entry.kind == kind)
    }

    /// Compile WGL using the ports declared by the registered instruments.
    ///
    /// # Errors
    /// Reports invalid WGL and connections to unknown instruments or signal ports.
    pub fn compile(self, source: &str) -> io::Result<CompiledPatch> {
        wavegraph_compiler::compile(source, |kind| nodes::spec(self, kind))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
    }
}

/// Versioned device data keyed by the project's canonical instance ID (e.g. `tb303.2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedInstrument {
    /// Canonical kind and serial. This survives catalog and graph reordering.
    /// Opening a project also accepts the legacy `tb303_2` spelling here.
    pub instance: String,
    /// Opaque payload encoded and restored by the instrument crate.
    pub sound: Vec<u8>,
}
