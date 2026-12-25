//! Lower validated routes to straight-line Rust. Only the build script
//! supplies Rust syntax. WGL selects catalog entries and value indices.

use super::{Inlet, Instrument, Native, Step, resolve};
use crate::{CompileError, Module, ir};
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

/// Capture both a type-checked Rust declaration and its target-side spelling.
///
/// Use the same imports in the build script and the module containing the
/// generated functions. Rust checks the actual calls again on the target.
///
/// ```
/// use wavegraph_compiler::bind_message;
/// fn tune(state: &mut u16, hz: u16) { *state = hz; }
/// let control = bind_message!(control cutoff: u16);
/// let receiver = bind_message!(receiver "filter.hz" => tune);
/// let widen = bind_message!(map u16::from_le_bytes);
/// ```
#[macro_export]
macro_rules! bind_message {
    (control $name:ident: $ty:ty) => {
        $crate::build::messages::Control::new::<$ty>(stringify!($name), stringify!($ty))
    };
    (receiver $port:literal => $path:path) => {
        $crate::build::messages::Inlet::receiver($port, $path).bind(stringify!($path))
    };
    (map $path:path) => {
        $crate::build::messages::Native::map($path).bind_map(stringify!($path))
    };
}

/// A public control and its spelling in generated Rust.
///
/// Capture the type with [`crate::bind_message!`] at the declaration site. The compiler
/// checks identity with Rust's `TypeId`. Diagnostic type names need not be
/// legal paths or refer to the same imports in the target crate.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    inlet: Inlet,
    ty: &'static str,
}

impl Control {
    /// Bind a public inlet named `name` to the Rust function `route_name`.
    ///
    /// ```
    /// use wavegraph_compiler::build::messages::Control;
    /// let cutoff = Control::new::<u16>("cutoff", stringify!(u16));
    /// ```
    #[must_use]
    pub fn new<T: Copy + 'static>(name: &'static str, ty: &'static str) -> Self {
        Self {
            inlet: Inlet::of::<T>(name),
            ty,
        }
    }
}

/// Generate [`scheduled_bindings`] and encode the signals for the block interpreter.
///
/// # Errors
/// Returns the same errors as [`scheduled_bindings`].
pub fn rust_bindings(
    source: &str,
    name: &str,
    controls: &[Control],
    catalog: &[(&'static str, Native)],
    state: &str,
    targets: &[&str],
) -> Result<(Instrument, String), CompileError> {
    let (patch, rust) = scheduled_bindings(source, name, controls, catalog, state, targets)?;
    Ok((patch.into_compiled(), rust))
}

/// Return the signal schedule and emit a `pub(super)` function per control.
///
/// Prefix the inlet with `route_` so Rust keywords remain valid WGL names.
/// Each function receives `synth: &mut State` (using the supplied `state`
/// type) and the control value. Supply one mutable reference expression per
/// native signal node, in declaration order. For example, use `&mut synth.a`
/// and `&mut synth.b` for two oscillators, or `synth` for a single voice.
/// A map consumes no state slot. Bind receivers with [`Inlet::bind`] and
/// conversions with [`Native::bind_map`].
///
/// The build script owns these Rust fragments and the signal specialization.
/// Check the returned signal program before embedding the generated code.
///
/// # Errors
/// Returns a [`crate::build::messages::schedule`] error for invalid wiring. Rejects a missing Rust
/// binding or a mismatch between the state table and the signal nodes.
pub fn scheduled_bindings(
    source: &str,
    name: &str,
    controls: &[Control],
    catalog: &[(&'static str, Native)],
    state: &str,
    targets: &[&str],
) -> Result<(Instrument<ir::Source>, String), CompileError> {
    Module::parse(source)?.scheduled_bindings(name, controls, catalog, state, targets)
}

impl Module<'_> {
    /// Emit Rust control routes for a named source in this parsed module.
    /// The returned schedule uses the same state slots as the generated calls.
    ///
    /// # Errors
    /// Reports the same binding and routing errors as [scheduled_bindings].
    pub fn scheduled_bindings(
        &self,
        name: &str,
        controls: &[Control],
        catalog: &[(&'static str, Native)],
        state: &str,
        targets: &[&str],
    ) -> Result<(Instrument<ir::Source>, String), CompileError> {
        let inlets: Vec<_> = controls.iter().map(|control| control.inlet).collect();
        let patch = resolve(self, name, &inlets, catalog, |node| {
            Err(CompileError::new(
                node.line,
                format!(
                    "missing Rust binding for map '{}' at '{}'",
                    node.kind, node.alias
                ),
            ))
        })?;
        let end = self.last_line();
        let nodes = patch.signals.nodes();
        if nodes.len() != targets.len() {
            return Err(CompileError::new(
                end,
                format!(
                    "expected {} Rust targets, found {}",
                    nodes.len(),
                    targets.len()
                ),
            ));
        }

        // Compilation has already matched every public inlet and native kind
        // exactly once. Resolve the remaining symbols from this same catalog.
        let native = |kind: &str| catalog.iter().find(|(key, _)| *key == kind).map(|(_, n)| n);
        let mut rust = String::from("// Generated by wavegraph-compiler.\n");
        for route in &patch.routes {
            let control = controls
                .iter()
                .find(|c| c.inlet.name == route.inlet)
                .ok_or_else(|| {
                    CompileError::new(end, format!("missing Rust control '{}'", route.inlet))
                })?;
            writeln!(
                rust,
                "\npub(super) fn route_{}(synth: &mut {state}, v0: {}) {{",
                control.inlet.name, control.ty
            )
            .map_err(|_| CompileError::new(end, "cannot format Rust control"))?;

            // Value zero is the event payload. Each conversion binds a fresh
            // local once. All branches then read that local in cable order.
            for step in &route.steps {
                match *step {
                    Step::Map {
                        kind,
                        input,
                        output,
                    } => {
                        let path = native(kind).and_then(|n| n.conversion).ok_or_else(|| {
                            CompileError::new(end, format!("missing Rust binding for map '{kind}'"))
                        })?;
                        writeln!(rust, "    let v{output} = {path}(v{input});")
                    }
                    Step::Deliver { node, inlet, input } => {
                        let object = &nodes[node];
                        let path = native(&object.kind)
                            .and_then(|n| n.inputs.iter().find(|port| port.name == inlet))
                            .and_then(|port| port.receiver)
                            .ok_or_else(|| {
                                CompileError::new(
                                    object.line,
                                    format!(
                                        "missing Rust binding for '{}.{inlet}' at '{}'",
                                        object.kind, object.alias
                                    ),
                                )
                            })?;
                        writeln!(rust, "    {path}({}, v{input});", targets[node])
                    }
                }
                .map_err(|_| CompileError::new(end, "cannot format Rust route"))?;
            }
            rust.push_str("}\n");
        }
        Ok((patch, rust))
    }
}
